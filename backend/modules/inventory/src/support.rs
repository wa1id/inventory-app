//! What every handler shares: the permission checks, version checks, the
//! audit row and the event of a change.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::Value;
use thuis_api::extract::{Json, etag};
use thuis_kernel::access::Decision;
use thuis_kernel::audit::{self, AuditEntry};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::events::{self, NewEvent};
use thuis_kernel::{Access, Actor, Error, Result, authz};
use uuid::Uuid;

/// See the inventory.
pub const READ: &str = "inventory.read";
/// Change the inventory.
pub const WRITE: &str = "inventory.write";

/// Entity names in audit rows and events.
pub mod entity {
    /// A place.
    pub const PLACE: &str = "inventory.place";
    /// A container.
    pub const CONTAINER: &str = "inventory.container";
    /// An item.
    pub const ITEM: &str = "inventory.item";
    /// A photo.
    pub const PHOTO: &str = "inventory.photo";
    /// A tag.
    pub const TAG: &str = "inventory.tag";
    /// A QR binding.
    pub const QR: &str = "inventory.qr_binding";
}

/// 403 unless the person may see the inventory.
pub fn require_read(actor: &Actor) -> Result<()> {
    actor.require_permission(READ)
}

/// 403 unless the person may change the inventory in `space` (editor or
/// owner there, or the admin).
pub async fn require_write(tx: &mut ScopedTx, actor: &Actor, space: Uuid) -> Result<Decision> {
    authz::require(tx, actor, Some(WRITE), space, Access::Write).await
}

/// The 412 of a write based on an old version.
pub fn changed(what: &str) -> Error {
    Error::PreconditionFailed(format!(
        "Someone else changed this {what}. Reload it and try again."
    ))
}

/// 412 unless the row is still at the version the write is based on.
pub fn check_version(what: &str, current: i32, expected: i32) -> Result<()> {
    if current == expected {
        Ok(())
    } else {
        Err(changed(what))
    }
}

/// A row that must be live for this write: 404 when it is deleted.
pub fn require_live<T>(what: &str, deleted_at: Option<T>) -> Result<()> {
    if deleted_at.is_some() {
        Err(Error::not_found(what))
    } else {
        Ok(())
    }
}

/// One audit row: `action` on `kind` `id` in `space`.
pub async fn audit(
    tx: &mut ScopedTx,
    action: &str,
    (kind, id): (&str, Uuid),
    space: Uuid,
    details: Value,
    decision: &Decision,
) -> Result<()> {
    audit::record(
        tx,
        AuditEntry::new(action)
            .entity(kind, id)
            .space(space)
            .details(details)
            .via(decision),
    )
    .await
}

/// One event, in `space`, about `kind` `id`.
pub async fn event(
    tx: &mut ScopedTx,
    event_type: &str,
    (kind, id): (&str, Uuid),
    space: Uuid,
    payload: Value,
) -> Result<()> {
    events::emit(
        tx,
        &NewEvent::new(event_type)
            .in_space(space)
            .about(kind, id)
            .payload(payload),
    )
    .await?;
    Ok(())
}

/// A JSON body with `ETag: "<version>"`.
pub fn with_etag<T: Serialize>(status: StatusCode, version: i32, body: T) -> Response {
    let tag: HeaderValue = etag(version);
    (status, [(header::ETAG, tag)], Json(body)).into_response()
}

/// Turns `Option` from a lookup into 404.
pub fn found<T>(row: Option<T>, what: &str) -> Result<T> {
    row.ok_or_else(|| Error::not_found(what))
}

/// `Content-Length`, when the client sent one.
pub fn declared_length(headers: &http::HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok())
}

/// Items per page of `Page` lists: `PageQuery::fetch_limit`'s `i64`.
pub fn to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}
