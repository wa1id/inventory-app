//! `Idempotency-Key` on item and photo creates (`POST /items`, `POST
//! /items/{id}/photos`; docs/contracts/inventory.md, "Idempotency-Key"), so
//! the app can send an offline draft again after a lost response without
//! making it twice. The rules are printing's:
//!
//! * The header is optional; without it a create is as before.
//! * Per person and key (`request_keys_per_person`): another person's key is
//!   unrelated, and a key means one request of one person, whatever it made.
//! * The same request again answers with the first answer: the same status,
//!   body (byte for byte) and `ETag`, plus `Idempotent-Replayed: true`, and
//!   makes nothing (no row, audit entry or event). It does so even when the
//!   item or photo was changed or deleted since (a deleted row is still
//!   visible for 30 days): the answer says what the request made, `GET`
//!   says what it is now.
//! * The same key with another request (other fields, another item, other
//!   bytes, or the other operation) is 422 `inventory.key_reused`.
//! * A key whose item or photo the person can no longer see (it moved to a
//!   space they cannot see) is 409 `inventory.key_reused`, as printing's.
//!   When the person lost the space the key was used in, the key is out of
//!   their sight too: the request is checked as new and refused there (403
//!   or 404), and one for somewhere they can still write meets the taken
//!   key and is 409 `inventory.key_reused`. A key never tells anything
//!   about a space the person cannot see.
//! * The key is claimed in the transaction that makes the row, after the
//!   checks and (for a photo) after every byte arrived. A request that
//!   fails before (a refusal, an upload cut off) leaves nothing behind, so
//!   the same key may be sent again. A second request with the key while
//!   the first is still running waits for it and answers from it.
//! * Keys count for [`KEEP_DAYS`] days; after that the same key makes a new
//!   row. The [`PRUNE_JOB`] deletes them.
//!
//! The answer is kept as the exact response body (`inventory.request_keys`,
//! migration 3003), in the space of what was made.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use thuis_api::ApiError;
use thuis_api::extract::etag;
use thuis_kernel::db::{ScopedDb, ScopedTx};
use thuis_kernel::jobs::JobContext;
use thuis_kernel::{Actor, Error, Result};
use uuid::Uuid;

/// The request header.
pub const HEADER: &str = "Idempotency-Key";
/// Longest key (printing's limit).
pub const MAX_LEN: usize = 200;
/// How many days a key counts.
pub const KEEP_DAYS: i32 = 30;
/// `Idempotent-Replayed: true` on an answer that came from the first
/// request.
pub const REPLAYED: HeaderName = HeaderName::from_static("idempotent-replayed");
/// The daily job that deletes keys older than [`KEEP_DAYS`].
pub const PRUNE_JOB: &str = "inventory.prune_request_keys";
/// When it runs (Europe/Brussels): after `inventory.prune_departures`.
pub const PRUNE_SCHEDULE: &str = "20 4 * * *";

/// Reason of a key used for another request (422) or for something the
/// person can no longer see (409).
const KEY_REUSED: &str = "inventory.key_reused";
/// Reason of a malformed key (422).
const KEY_INVALID: &str = "inventory.key_invalid";

/// What a key was used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    /// `POST /items` (`inventory_item_create`).
    ItemCreate,
    /// `POST /items/{id}/photos` (`inventory_photo_create`).
    PhotoCreate,
}

impl Operation {
    /// The value stored in `inventory.request_keys.operation`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ItemCreate => "item_create",
            Self::PhotoCreate => "photo_create",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Self::ItemCreate => "an item",
            Self::PhotoCreate => "a photo",
        }
    }
}

/// The optional `Idempotency-Key` header: `None` without one; 422
/// `inventory.key_invalid` unless it is 1 to 200 visible ASCII characters
/// (a UUID per draft is typical).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdempotencyKey(pub Option<String>);

impl<S: Send + Sync> FromRequestParts<S> for IdempotencyKey {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, ApiError> {
        let Some(value) = parts.headers.get(HEADER) else {
            return Ok(Self(None));
        };
        let key = value
            .to_str()
            .ok()
            .map(str::trim)
            .filter(|key| valid_key(key))
            .ok_or_else(invalid_key)?;
        Ok(Self(Some(key.to_owned())))
    }
}

/// 1 to [`MAX_LEN`] visible ASCII characters.
pub fn valid_key(key: &str) -> bool {
    (1..=MAX_LEN).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

fn invalid_key() -> Error {
    Error::invalid("the Idempotency-Key must be 1 to 200 visible ASCII characters")
        .reason(KEY_INVALID)
        .param("field", HEADER)
        .param("max", MAX_LEN)
}

/// 422 `inventory.key_reused`: the key was used for another request.
pub fn reused_for_another_request() -> Error {
    Error::invalid("this Idempotency-Key was already used for a different request; send a new key")
        .reason(KEY_REUSED)
        .param("field", HEADER)
}

fn no_longer_visible(operation: Operation) -> Error {
    Error::conflict(format!(
        "this Idempotency-Key was already used for {} you can no longer see",
        operation.what()
    ))
    .reason(KEY_REUSED)
}

/// SHA-256 of what was asked for: the operation and the request's parts,
/// each with its length, so a reused key with another request is refused
/// rather than answered with the wrong row.
pub fn fingerprint(operation: Operation, parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"thuis.inventory.");
    hasher.update(operation.as_str().as_bytes());
    hasher.update(b".v1\n");
    for part in parts {
        hasher.update(u64::try_from(part.len()).unwrap_or(u64::MAX).to_be_bytes());
        hasher.update(part);
    }
    hasher.finalize().into()
}

/// An earlier request under the same key.
#[derive(Debug, Clone)]
pub struct Earlier {
    operation: String,
    request_sha256: Vec<u8>,
    entity_id: Option<Uuid>,
    response_status: Option<i16>,
    response_version: Option<i32>,
    response_body: Option<String>,
}

impl Earlier {
    /// Whether it was the same operation (a photo create checks this
    /// before reading the body).
    pub fn is(&self, operation: Operation) -> bool {
        self.operation == operation.as_str()
    }
}

/// The person's earlier request under `key`, if it counts still (younger
/// than [`KEEP_DAYS`]) and its space is one they can see.
pub async fn find(db: &ScopedDb, actor: &Actor, key: &str) -> Result<Option<Earlier>> {
    let mut tx = db.begin().await?;
    let earlier = sqlx::query_as!(
        Earlier,
        "SELECT operation, request_sha256, entity_id, response_status, response_version, \
                response_body \
         FROM inventory.request_keys \
         WHERE created_by = $1 AND idempotency_key = $2 \
           AND created_at > now() - make_interval(days => $3)",
        actor.user_id(),
        key,
        KEEP_DAYS,
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(earlier)
}

/// The answer to a request whose key was used before: the first answer
/// when it is the same request and the person can still see what it made;
/// 422 for another request, 409 for something they can no longer see.
pub async fn replay(
    db: &ScopedDb,
    earlier: Earlier,
    operation: Operation,
    fingerprint: &[u8; 32],
) -> Result<Response> {
    if !earlier.is(operation) || earlier.request_sha256 != fingerprint {
        return Err(reused_for_another_request());
    }
    let (Some(entity_id), Some(status), Some(version), Some(body)) = (
        earlier.entity_id,
        earlier.response_status,
        earlier.response_version,
        earlier.response_body,
    ) else {
        return Err(Error::internal(
            "an Idempotency-Key row was committed without its answer",
        ));
    };
    let mut tx = db.begin().await?;
    let visible = visible(&mut tx, operation, entity_id).await?;
    tx.commit().await?;
    if !visible {
        return Err(no_longer_visible(operation));
    }
    let status = u16::try_from(status)
        .ok()
        .and_then(|s| StatusCode::from_u16(s).ok())
        .ok_or_else(|| Error::internal(format!("stored status {status} is not a status")))?;
    Ok(answer(status, version, body, true))
}

/// Whether the person still sees the row (live or soft-deleted).
async fn visible(tx: &mut ScopedTx, operation: Operation, id: Uuid) -> Result<bool> {
    let found =
        match operation {
            Operation::ItemCreate => {
                sqlx::query_scalar!(
                    r#"SELECT EXISTS (SELECT 1 FROM inventory.items WHERE id = $1) AS "found!""#,
                    id
                )
                .fetch_one(&mut **tx)
                .await?
            }
            Operation::PhotoCreate => sqlx::query_scalar!(
                r#"SELECT EXISTS (SELECT 1 FROM inventory.item_photos WHERE id = $1) AS "found!""#,
                id
            )
            .fetch_one(&mut **tx)
            .await?,
        };
    Ok(found)
}

/// Claims `key` for this request, in the transaction that makes the row,
/// in `space_id` (where the row goes). `Some(claim)` when it is this
/// request's; `None` when another request with the key came first: the
/// caller rolls back and answers with [`after_lost_claim`]. A row of the
/// key older than [`KEEP_DAYS`] is deleted first: it counts no more.
pub async fn claim(
    tx: &mut ScopedTx,
    actor: &Actor,
    space_id: Uuid,
    key: &str,
    operation: Operation,
    fingerprint: &[u8; 32],
) -> Result<Option<Uuid>> {
    sqlx::query!(
        "DELETE FROM inventory.request_keys \
         WHERE created_by = $1 AND idempotency_key = $2 \
           AND created_at <= now() - make_interval(days => $3)",
        actor.user_id(),
        key,
        KEEP_DAYS,
    )
    .execute(&mut **tx)
    .await?;
    // Waits for a running request with the same key; DO NOTHING once it
    // committed.
    let claimed = sqlx::query_scalar!(
        "INSERT INTO inventory.request_keys \
                (space_id, idempotency_key, operation, request_sha256) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT ON CONSTRAINT request_keys_per_person DO NOTHING \
         RETURNING id",
        space_id,
        key,
        operation.as_str(),
        &fingerprint[..],
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(claimed)
}

/// Stores the answer with the claim (same transaction) and returns it:
/// `status`, `ETag` of `version`, the JSON `body` exactly as stored.
pub async fn complete(
    tx: &mut ScopedTx,
    claim: Uuid,
    entity_id: Uuid,
    status: StatusCode,
    version: i32,
    body: String,
) -> Result<Response> {
    let stored_status = i16::try_from(status.as_u16())
        .map_err(|_| Error::internal(format!("status {status} does not fit")))?;
    sqlx::query!(
        "UPDATE inventory.request_keys \
            SET entity_id = $2, response_status = $3, response_version = $4, response_body = $5 \
          WHERE id = $1",
        claim,
        entity_id,
        stored_status,
        version,
        body,
    )
    .execute(&mut **tx)
    .await?;
    Ok(answer(status, version, body, false))
}

/// After [`claim`] found the key taken by a request that committed first
/// (the caller's transaction is rolled back): that request's answer, or
/// 409 when the person cannot see it.
pub async fn after_lost_claim(
    db: &ScopedDb,
    actor: &Actor,
    key: &str,
    operation: Operation,
    fingerprint: &[u8; 32],
) -> Result<Response> {
    match find(db, actor, key).await? {
        Some(earlier) => replay(db, earlier, operation, fingerprint).await,
        None => Err(no_longer_visible(operation)),
    }
}

/// A JSON answer from its stored parts.
fn answer(status: StatusCode, version: i32, body: String, replayed: bool) -> Response {
    let mut response = (
        status,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (header::ETAG, etag(version)),
        ],
        body,
    )
        .into_response();
    if replayed {
        response
            .headers_mut()
            .insert(REPLAYED, HeaderValue::from_static("true"));
    }
    response
}

/// [`PRUNE_JOB`]: runs [`prune_expired`] as the system identity.
pub async fn prune(cx: JobContext) -> Result<()> {
    let removed = prune_expired(cx.db()).await?;
    tracing::info!(removed, "pruned inventory Idempotency-Keys");
    Ok(())
}

/// Deletes the keys older than [`KEEP_DAYS`] that `db` can write (all of
/// them for the system identity); returns how many.
pub async fn prune_expired(db: &ScopedDb) -> Result<u64> {
    let mut tx = db.begin().await?;
    let removed = sqlx::query!(
        "DELETE FROM inventory.request_keys \
         WHERE created_at <= now() - make_interval(days => $1)",
        KEEP_DAYS,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(removed)
}
