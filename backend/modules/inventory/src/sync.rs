//! The app's read cache: `GET /sync` pages through every row the person may
//! see, then only what changed, by transaction id (`sync_xid`), not by
//! clock. See docs/contracts/inventory.md, "Sync".
//!
//! Correctness rests on the first page's snapshot: every transaction with
//! an id below its `xmin` had finished when it was taken, so whatever
//! commits later carries `sync_xid >= xmin` and comes with the next sync.

use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use thuis_api::extract::{Json, Query};
use thuis_api::{ApiResult, Auth, Db, Problem};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::db::{Isolation, ScopedDb, TxOptions};
use thuis_kernel::{Actor, Error, Result, SpaceScope};
use uuid::Uuid;

use crate::codes;
use crate::model::{
    InventoryContainer, InventoryContainerKind, InventoryDeparture, InventoryEntity, InventoryItem,
    InventoryItemTag, InventoryPhoto, InventoryPlace, InventoryPlaceKind, InventoryQrBinding,
    InventorySyncPage, InventoryTag, InventoryVisualType, SyncQuery,
};
use crate::support::require_read;

/// Default rows per page.
pub const DEFAULT_LIMIT: u32 = 500;
/// Largest page.
pub const MAX_LIMIT: u32 = 1000;
/// A cursor older than this gets a reset: the purge (30 days) may have
/// removed tombstones it never saw.
pub const CURSOR_MAX_AGE_DAYS: i64 = 29;
/// A page token older than this is refused.
pub const PAGE_MAX_AGE_MINUTES: i64 = 60;
/// A page token dated later than this after now is refused (clock skew
/// between server processes is far smaller).
const PAGE_FUTURE_SECONDS: i64 = 60;

const VERSION: u32 = 1;

/// The tables, in the order pages go through them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    Places,
    Containers,
    Tags,
    Items,
    ItemTags,
    Photos,
    QrBindings,
    Departures,
}

impl Table {
    const ALL: [Self; 8] = [
        Self::Places,
        Self::Containers,
        Self::Tags,
        Self::Items,
        Self::ItemTags,
        Self::Photos,
        Self::QrBindings,
        Self::Departures,
    ];
}

/// What a client stores after the last page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Cursor {
    /// Format version.
    pub v: u32,
    /// `pg_snapshot_xmin` of the first page, decimal.
    pub x: String,
    /// The spaces it covers, sorted.
    pub s: Vec<Uuid>,
    /// The scope: default, mine, shared, all.
    pub q: String,
    /// The database's oid.
    pub d: i64,
    /// When it was issued.
    pub t: DateTime<Utc>,
}

/// `next_page`: where the next page starts. Not signed: the client can
/// change it, so every page checks it again ([`checked`]): the page size is
/// clamped, the age is bounded both ways, and row-level security still
/// decides which rows come.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct PageToken {
    v: u32,
    /// Changes from this transaction id on, in `kept` spaces.
    since: Option<String>,
    /// The final cursor's `x`.
    x: String,
    kept: Vec<Uuid>,
    gained: Vec<Uuid>,
    q: String,
    d: i64,
    table: usize,
    after: Option<Uuid>,
    limit: u32,
    t: DateTime<Utc>,
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    let json = serde_json::to_vec(value).map_err(|e| Error::internal(e.to_string()))?;
    Ok(URL_SAFE_NO_PAD.encode(json))
}

fn decode<T: for<'de> Deserialize<'de>>(text: &str) -> Option<T> {
    let bytes = URL_SAFE_NO_PAD.decode(text.trim()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Encodes a cursor (tests make old or foreign ones with it).
pub fn encode_cursor(cursor: &Cursor) -> Result<String> {
    encode(cursor)
}

/// Decodes a cursor; `None` when unreadable.
pub fn decode_cursor(text: &str) -> Option<Cursor> {
    decode(text)
}

fn scope_name(scope: Option<SpaceScope>) -> String {
    scope.map_or("default", SpaceScope::as_str).to_owned()
}

struct Snapshot {
    xmin: String,
    xmax: String,
    db: i64,
    now: DateTime<Utc>,
}

async fn snapshot(conn: &mut ScopedTx) -> Result<Snapshot> {
    let row = sqlx::query!(
        r#"SELECT pg_snapshot_xmin(pg_current_snapshot())::text AS "xmin!",
                  pg_snapshot_xmax(pg_current_snapshot())::text AS "xmax!",
                  (SELECT oid::int8 FROM pg_database WHERE datname = current_database()) AS "db!",
                  now() AS "now!""#
    )
    .fetch_one(&mut **conn)
    .await?;
    Ok(Snapshot {
        xmin: row.xmin,
        xmax: row.xmax,
        db: row.db,
        now: row.now,
    })
}

/// Whether a stored cursor can be continued; `None` means reset.
fn usable(cursor: &Cursor, snap: &Snapshot) -> Option<()> {
    if cursor.v != VERSION || cursor.d != snap.db {
        return None;
    }
    if snap.now - cursor.t > Duration::days(CURSOR_MAX_AGE_DAYS) {
        return None;
    }
    let x: u64 = cursor.x.parse().ok()?;
    let xmax: u64 = snap.xmax.parse().ok()?;
    (x <= xmax).then_some(())
}

const RR_READ_ONLY: TxOptions = TxOptions {
    isolation: Isolation::RepeatableRead,
    read_only: true,
};

/// A page token as the client sent it, checked: this database, a known
/// table, issued within the last hour (and not in the future), the page
/// size back within 1..=[`MAX_LIMIT`].
fn checked(raw: &str, db: i64, now: DateTime<Utc>) -> Result<PageToken> {
    let mut token: PageToken = decode(raw)
        .filter(|t: &PageToken| t.v == VERSION && t.d == db && t.table < Table::ALL.len())
        .ok_or_else(|| {
            Error::invalid("Start the sync again: this page token is not valid.")
                .reason("inventory.sync_restart")
        })?;
    if token.t - now > Duration::seconds(PAGE_FUTURE_SECONDS) {
        return Err(
            Error::invalid("Start the sync again: this page token is not valid.")
                .reason("inventory.sync_restart"),
        );
    }
    if now - token.t > Duration::minutes(PAGE_MAX_AGE_MINUTES) {
        return Err(
            Error::invalid("Start the sync again: this page token expired.")
                .reason("inventory.sync_restart"),
        );
    }
    token.limit = token.limit.clamp(1, MAX_LIMIT);
    Ok(token)
}

/// One page of `GET /sync`.
pub async fn pull(db: &ScopedDb, actor: &Actor, query: &SyncQuery) -> Result<InventorySyncPage> {
    require_read(actor)?;
    let mut tx = db.begin_with(RR_READ_ONLY).await?;
    let snap = snapshot(&mut tx).await?;
    let mut page = InventorySyncPage::default();
    let token = if let Some(raw) = query.page.as_deref() {
        let mut token = checked(raw, snap.db, snap.now)?;
        // A space lost since the first page: its rows go now, and it leaves
        // the pass, so the final cursor does not claim it. Regained before
        // the last page, it comes back whole with the next sync (as gained)
        // instead of missing the rows skipped while it was out of reach.
        let covered: Vec<Uuid> = token.kept.iter().chain(&token.gained).copied().collect();
        let still: BTreeSet<Uuid> = sqlx::query_scalar!(
            "SELECT id FROM core.spaces \
              WHERE id = ANY($1) AND deleted_at IS NULL AND core.can_access(id, false)",
            &covered
        )
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
        let lost: Vec<Uuid> = covered
            .iter()
            .filter(|s| !still.contains(s))
            .copied()
            .collect();
        if !lost.is_empty() {
            token.kept.retain(|s| still.contains(s));
            token.gained.retain(|s| still.contains(s));
            page.dropped_space_ids = lost;
        }
        token
    } else {
        let scope = query.scope;
        let previous = match query.cursor.as_deref() {
            None => None,
            Some(raw) => match decode_cursor(raw) {
                Some(c) if usable(&c, &snap).is_some() => Some(c),
                _ => {
                    page.reset = true;
                    None
                }
            },
        };
        let visible: BTreeSet<Uuid> = sqlx::query_scalar!(
            "SELECT id FROM core.spaces \
              WHERE deleted_at IS NULL AND core.can_access(id, false) \
                AND core.space_in_scope(id, $1) ORDER BY id",
            SpaceScope::as_sql(scope)
        )
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();
        let (since, prev): (Option<String>, BTreeSet<Uuid>) = match previous {
            Some(c) => (Some(c.x), c.s.into_iter().collect()),
            None => (None, BTreeSet::new()),
        };
        let kept: Vec<Uuid> = visible.intersection(&prev).copied().collect();
        let gained: Vec<Uuid> = visible.difference(&prev).copied().collect();
        page.dropped_space_ids = prev.difference(&visible).copied().collect();
        PageToken {
            v: VERSION,
            since,
            x: snap.xmin.clone(),
            kept,
            gained,
            q: scope_name(scope),
            d: snap.db,
            table: 0,
            after: None,
            limit: query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT),
            t: snap.now,
        }
    };

    let mut remaining = i64::from(token.limit);
    let mut table = token.table;
    let mut after = token.after;
    let mut next: Option<(usize, Option<Uuid>)> = None;
    while table < Table::ALL.len() {
        let (count, last) = fetch(
            &mut tx,
            Table::ALL[table],
            &token,
            after,
            remaining + 1,
            &mut page,
        )
        .await?;
        if count > remaining {
            // More in this table: continue after the last row sent.
            next = Some((table, last));
            break;
        }
        remaining -= count;
        table += 1;
        after = None;
        if remaining == 0 {
            if table < Table::ALL.len() {
                next = Some((table, None));
            }
            break;
        }
    }
    tx.commit().await?;

    match next {
        Some((table, after)) => {
            page.next_page = Some(encode(&PageToken {
                table,
                after,
                t: snap.now,
                ..token
            })?);
        }
        None => {
            let mut spaces: Vec<Uuid> = token.kept.iter().chain(&token.gained).copied().collect();
            spaces.sort();
            spaces.dedup();
            page.cursor = Some(encode(&Cursor {
                v: VERSION,
                x: token.x,
                s: spaces,
                q: token.q,
                d: token.d,
                t: snap.now,
            })?);
        }
    }
    Ok(page)
}

/// Fetches up to `fetch` rows of `table` into `page`; returns how many it
/// fetched and the id of the last one it kept (it keeps at most
/// `fetch - 1`).
async fn fetch(
    conn: &mut ScopedTx,
    table: Table,
    token: &PageToken,
    after: Option<Uuid>,
    fetch: i64,
    page: &mut InventorySyncPage,
) -> Result<(i64, Option<Uuid>)> {
    let keep = usize::try_from(fetch - 1).unwrap_or(0);
    let gained = &token.gained;
    let kept = &token.kept;
    let since = token.since.as_deref();
    macro_rules! take {
        ($rows:expr, $into:expr) => {{
            let mut rows = $rows;
            let count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
            rows.truncate(keep);
            let last = rows.last().map(|r| r.id);
            $into.extend(rows);
            Ok((count, last))
        }};
    }
    match table {
        Table::Places => take!(
            sqlx::query_as!(
                InventoryPlace,
                r#"SELECT id, space_id, name, icon, color, kind AS "kind: InventoryPlaceKind",
                          created_by, created_at, updated_at, deleted_at, version
                     FROM inventory.places
                    WHERE (space_id = ANY($1) OR (space_id = ANY($2) AND sync_xid >= $3::text::xid8))
                      AND ($4::uuid IS NULL OR id > $4)
                    ORDER BY id LIMIT $5"#,
                gained,
                kept,
                since,
                after,
                fetch
            )
            .fetch_all(&mut **conn)
            .await?,
            page.places
        ),
        Table::Containers => take!(
            sqlx::query_as!(
                InventoryContainer,
                r#"SELECT id, space_id, place_id, name,
                          visual_type AS "visual_type: InventoryVisualType", short_code,
                          kind AS "kind: InventoryContainerKind",
                          created_by, created_at, updated_at, deleted_at, version
                     FROM inventory.containers
                    WHERE (space_id = ANY($1) OR (space_id = ANY($2) AND sync_xid >= $3::text::xid8))
                      AND ($4::uuid IS NULL OR id > $4)
                    ORDER BY id LIMIT $5"#,
                gained,
                kept,
                since,
                after,
                fetch
            )
            .fetch_all(&mut **conn)
            .await?,
            page.containers
        ),
        Table::Tags => take!(
            sqlx::query_as!(
                InventoryTag,
                r#"SELECT id, space_id, name, normalized_name, created_by, created_at,
                          updated_at, deleted_at, version
                     FROM inventory.tags
                    WHERE (space_id = ANY($1) OR (space_id = ANY($2) AND sync_xid >= $3::text::xid8))
                      AND ($4::uuid IS NULL OR id > $4)
                    ORDER BY id LIMIT $5"#,
                gained,
                kept,
                since,
                after,
                fetch
            )
            .fetch_all(&mut **conn)
            .await?,
            page.tags
        ),
        Table::Items => take!(
            sqlx::query_as!(
                InventoryItem,
                r#"SELECT id, space_id, container_id, name, category, quantity, notes,
                          created_by, created_at, updated_at, deleted_at, version
                     FROM inventory.items
                    WHERE (space_id = ANY($1) OR (space_id = ANY($2) AND sync_xid >= $3::text::xid8))
                      AND ($4::uuid IS NULL OR id > $4)
                    ORDER BY id LIMIT $5"#,
                gained,
                kept,
                since,
                after,
                fetch
            )
            .fetch_all(&mut **conn)
            .await?,
            page.items
        ),
        Table::ItemTags => take!(
            sqlx::query_as!(
                InventoryItemTag,
                r#"SELECT id, space_id, item_id, tag_id, created_at, updated_at, deleted_at, version
                     FROM inventory.item_tags
                    WHERE (space_id = ANY($1) OR (space_id = ANY($2) AND sync_xid >= $3::text::xid8))
                      AND ($4::uuid IS NULL OR id > $4)
                    ORDER BY id LIMIT $5"#,
                gained,
                kept,
                since,
                after,
                fetch
            )
            .fetch_all(&mut **conn)
            .await?,
            page.item_tags
        ),
        Table::Photos => take!(
            sqlx::query_as!(
                InventoryPhoto,
                r#"SELECT p.id, p.space_id, p.item_id, p.position, p.file_id, p.thumb_file_id,
                          (p.file_id IS NOT NULL) AS "has_content!",
                          f.mime AS "mime?", encode(f.sha256, 'hex') AS "sha256?",
                          encode(tf.sha256, 'hex') AS "thumb_sha256?",
                          coalesce(f.width, p.width) AS width, coalesce(f.height, p.height) AS height,
                          coalesce(f.bytes, p.byte_size) AS byte_size,
                          p.created_by, p.created_at, p.updated_at, p.deleted_at, p.version
                     FROM inventory.item_photos p
                     LEFT JOIN core.files f ON f.id = p.file_id
                     LEFT JOIN core.files tf ON tf.id = p.thumb_file_id
                    WHERE (p.space_id = ANY($1)
                           OR (p.space_id = ANY($2) AND p.sync_xid >= $3::text::xid8))
                      AND ($4::uuid IS NULL OR p.id > $4)
                    ORDER BY p.id LIMIT $5"#,
                gained,
                kept,
                since,
                after,
                fetch
            )
            .fetch_all(&mut **conn)
            .await?,
            page.photos
        ),
        Table::QrBindings => {
            let rows = sqlx::query!(
                r#"SELECT id, space_id, token, container_id, created_at, updated_at,
                          deleted_at, version
                     FROM inventory.qr_bindings
                    WHERE (space_id = ANY($1) OR (space_id = ANY($2) AND sync_xid >= $3::text::xid8))
                      AND ($4::uuid IS NULL OR id > $4)
                    ORDER BY id LIMIT $5"#,
                gained,
                kept,
                since,
                after,
                fetch
            )
            .fetch_all(&mut **conn)
            .await?;
            take!(
                rows.into_iter()
                    .map(|r| InventoryQrBinding {
                        id: r.id,
                        space_id: r.space_id,
                        payload: codes::qr_payload(&r.token),
                        token: r.token,
                        container_id: r.container_id,
                        created_at: r.created_at,
                        updated_at: r.updated_at,
                        deleted_at: r.deleted_at,
                        version: r.version,
                    })
                    .collect::<Vec<_>>(),
                page.qr_bindings
            )
        }
        Table::Departures => take!(
            sqlx::query_as!(
                InventoryDeparture,
                r#"SELECT id, space_id, entity AS "entity: InventoryEntity", entity_id,
                          entity_version, created_at
                     FROM inventory.departures
                    WHERE space_id = ANY($1) AND sync_xid >= $2::text::xid8
                      AND ($3::uuid IS NULL OR id > $3)
                    ORDER BY id LIMIT $4"#,
                kept,
                since,
                after,
                fetch
            )
            .fetch_all(&mut **conn)
            .await?,
            page.departures
        ),
    }
}

/// Pulls the rows the app caches: everything on the first sync, then what
/// changed since the stored cursor, in pages.
#[utoipa::path(get, path = "/sync", tag = "inventory", operation_id = "sync_pull",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SyncQuery),
    responses(
        (status = 200, description = "One page", body = InventorySyncPage),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read: clear the inventory cache", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A page token that expired or is not valid: start again from the stored cursor", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn sync(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<SyncQuery>,
) -> ApiResult<Json<InventorySyncPage>> {
    Ok(Json(pull(&db, &actor, &query).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(limit: u32, t: DateTime<Utc>) -> String {
        encode(&PageToken {
            v: VERSION,
            since: None,
            x: "100".to_owned(),
            kept: Vec::new(),
            gained: Vec::new(),
            q: "default".to_owned(),
            d: 7,
            table: 0,
            after: None,
            limit,
            t,
        })
        .unwrap()
    }

    /// The token is the client's to change: a bigger page or a later date
    /// must not get past the limits.
    #[test]
    fn page_tokens_are_checked_on_every_page() {
        let now = Utc::now();
        assert_eq!(
            checked(&token(100_000, now), 7, now).unwrap().limit,
            MAX_LIMIT
        );
        assert_eq!(checked(&token(0, now), 7, now).unwrap().limit, 1);
        assert_eq!(checked(&token(250, now), 7, now).unwrap().limit, 250);
        // Dated a day ahead: it would never expire.
        assert!(checked(&token(10, now + Duration::days(1)), 7, now).is_err());
        assert!(checked(&token(10, now + Duration::seconds(30)), 7, now).is_ok());
        assert!(checked(&token(10, now - Duration::minutes(61)), 7, now).is_err());
        // Another database.
        assert!(checked(&token(10, now), 8, now).is_err());
        assert!(checked("garbage", 7, now).is_err());
    }
}
