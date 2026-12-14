//! Reading rows as the API shows them (row-level security decides what the
//! person sees). One query per shape, with optional filters, so lists and
//! single rows read the same way.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Result, SpaceScope};
use uuid::Uuid;

use crate::codes;
use crate::model::{
    InventoryContainerDetail, InventoryContainerKind, InventoryContainerRef, InventoryItemDetail,
    InventoryPhoto, InventoryPlaceDetail, InventoryPlaceKind, InventoryPlaceRef,
    InventoryQrBinding, InventoryTagRef, InventoryVisualType,
};

/// Filters of the place query. `id` set: that row, live or deleted.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlaceFilter {
    pub id: Option<Uuid>,
    pub space_id: Option<Uuid>,
    pub scope: Option<SpaceScope>,
    pub after: Option<Uuid>,
    pub limit: i64,
}

/// Places with their counts.
pub async fn places(conn: &mut ScopedTx, f: PlaceFilter) -> Result<Vec<InventoryPlaceDetail>> {
    let rows = sqlx::query_as!(
        InventoryPlaceDetail,
        r#"SELECT p.id, p.space_id, p.name, p.icon, p.color, p.kind AS "kind: InventoryPlaceKind",
                  p.created_by, p.created_at, p.updated_at, p.deleted_at, p.version,
                  (SELECT count(*) FROM inventory.containers c
                    WHERE c.space_id = p.space_id AND c.place_id = p.id
                      AND c.deleted_at IS NULL) AS "container_count!",
                  (SELECT count(*) FROM inventory.items i
                     JOIN inventory.containers c ON c.space_id = i.space_id AND c.id = i.container_id
                    WHERE c.space_id = p.space_id AND c.place_id = p.id
                      AND c.deleted_at IS NULL AND i.deleted_at IS NULL) AS "item_count!"
             FROM inventory.places p
            WHERE CASE WHEN $1::uuid IS NOT NULL THEN p.id = $1
                       ELSE p.deleted_at IS NULL
                            AND CASE WHEN $2::uuid IS NOT NULL THEN p.space_id = $2
                                     ELSE core.space_in_scope(p.space_id, $3) END
                            AND ($4::uuid IS NULL OR p.id > $4)
                  END
            ORDER BY p.id
            LIMIT $5"#,
        f.id,
        f.space_id,
        SpaceScope::as_sql(f.scope),
        f.after,
        f.limit.max(1),
    )
    .fetch_all(&mut **conn)
    .await?;
    Ok(rows)
}

/// One place, live or deleted.
pub async fn place(conn: &mut ScopedTx, id: Uuid) -> Result<Option<InventoryPlaceDetail>> {
    let mut rows = places(
        conn,
        PlaceFilter {
            id: Some(id),
            limit: 1,
            ..PlaceFilter::default()
        },
    )
    .await?;
    Ok(rows.pop())
}

/// Filters of the container query. `id` set: that row, live or deleted.
#[derive(Debug, Clone, Copy, Default)]
pub struct ContainerFilter {
    pub id: Option<Uuid>,
    pub place_id: Option<Uuid>,
    pub space_id: Option<Uuid>,
    pub scope: Option<SpaceScope>,
    pub after: Option<Uuid>,
    pub limit: i64,
}

struct ContainerRow {
    id: Uuid,
    space_id: Uuid,
    place_id: Uuid,
    name: Option<String>,
    visual_type: InventoryVisualType,
    short_code: String,
    kind: InventoryContainerKind,
    created_by: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
    version: i32,
    place_name: String,
    place_icon: String,
    place_color: String,
    place_kind: InventoryPlaceKind,
    item_count: i64,
    qr_id: Option<Uuid>,
    qr_token: Option<String>,
    qr_created_at: Option<DateTime<Utc>>,
    qr_updated_at: Option<DateTime<Utc>>,
    qr_version: Option<i32>,
}

impl From<ContainerRow> for InventoryContainerDetail {
    fn from(r: ContainerRow) -> Self {
        let qr = match (
            r.qr_id,
            r.qr_token,
            r.qr_created_at,
            r.qr_updated_at,
            r.qr_version,
        ) {
            (Some(id), Some(token), Some(created_at), Some(updated_at), Some(version)) => {
                Some(InventoryQrBinding {
                    id,
                    space_id: r.space_id,
                    payload: codes::qr_payload(&token),
                    token,
                    container_id: r.id,
                    created_at,
                    updated_at,
                    deleted_at: None,
                    version,
                })
            }
            _ => None,
        };
        Self {
            id: r.id,
            space_id: r.space_id,
            place_id: r.place_id,
            name: r.name,
            visual_type: r.visual_type,
            short_code: r.short_code,
            kind: r.kind,
            created_by: r.created_by,
            created_at: r.created_at,
            updated_at: r.updated_at,
            deleted_at: r.deleted_at,
            version: r.version,
            place: InventoryPlaceRef {
                id: r.place_id,
                name: r.place_name,
                icon: r.place_icon,
                color: r.place_color,
                kind: r.place_kind,
            },
            item_count: r.item_count,
            qr,
        }
    }
}

/// Containers with their place, item count and QR label.
pub async fn containers(
    conn: &mut ScopedTx,
    f: ContainerFilter,
) -> Result<Vec<InventoryContainerDetail>> {
    let rows = sqlx::query_as!(
        ContainerRow,
        r#"SELECT c.id, c.space_id, c.place_id, c.name,
                  c.visual_type AS "visual_type: InventoryVisualType", c.short_code,
                  c.kind AS "kind: InventoryContainerKind",
                  c.created_by, c.created_at, c.updated_at, c.deleted_at, c.version,
                  p.name AS place_name, p.icon AS place_icon, p.color AS place_color,
                  p.kind AS "place_kind: InventoryPlaceKind",
                  (SELECT count(*) FROM inventory.items i
                    WHERE i.space_id = c.space_id AND i.container_id = c.id
                      AND i.deleted_at IS NULL) AS "item_count!",
                  q.id AS "qr_id?", q.token AS "qr_token?", q.created_at AS "qr_created_at?",
                  q.updated_at AS "qr_updated_at?", q.version AS "qr_version?"
             FROM inventory.containers c
             JOIN inventory.places p ON p.space_id = c.space_id AND p.id = c.place_id
             LEFT JOIN inventory.qr_bindings q
                    ON q.space_id = c.space_id AND q.container_id = c.id AND q.deleted_at IS NULL
            WHERE CASE WHEN $1::uuid IS NOT NULL THEN c.id = $1
                       ELSE c.deleted_at IS NULL
                            AND ($2::uuid IS NULL OR c.place_id = $2)
                            AND CASE WHEN $3::uuid IS NOT NULL THEN c.space_id = $3
                                     ELSE core.space_in_scope(c.space_id, $4) END
                            AND ($5::uuid IS NULL OR c.id > $5)
                  END
            ORDER BY c.id
            LIMIT $6"#,
        f.id,
        f.place_id,
        f.space_id,
        SpaceScope::as_sql(f.scope),
        f.after,
        f.limit.max(1),
    )
    .fetch_all(&mut **conn)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

/// One container, live or deleted.
pub async fn container(conn: &mut ScopedTx, id: Uuid) -> Result<Option<InventoryContainerDetail>> {
    let mut rows = containers(
        conn,
        ContainerFilter {
            id: Some(id),
            limit: 1,
            ..ContainerFilter::default()
        },
    )
    .await?;
    Ok(rows.pop())
}

/// Filters of the item query. `id` set: that row, live or deleted.
#[derive(Debug, Clone, Copy, Default)]
pub struct ItemFilter {
    pub id: Option<Uuid>,
    pub container_id: Option<Uuid>,
    pub unsorted: bool,
    pub space_id: Option<Uuid>,
    pub scope: Option<SpaceScope>,
    pub after: Option<Uuid>,
    /// Newest `created_at` first instead of by id.
    pub recent: bool,
    pub limit: i64,
}

struct ItemRow {
    id: Uuid,
    space_id: Uuid,
    container_id: Uuid,
    name: String,
    category: Option<String>,
    quantity: i32,
    notes: Option<String>,
    created_by: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
    version: i32,
    place_id: Uuid,
    place_name: String,
    place_icon: String,
    place_color: String,
    place_kind: InventoryPlaceKind,
    container_name: Option<String>,
    short_code: String,
    visual_type: InventoryVisualType,
    container_kind: InventoryContainerKind,
}

/// Items with where they are, their tags and photos.
pub async fn items(conn: &mut ScopedTx, f: ItemFilter) -> Result<Vec<InventoryItemDetail>> {
    let rows = sqlx::query_as!(
        ItemRow,
        r#"SELECT i.id, i.space_id, i.container_id, i.name, i.category, i.quantity, i.notes,
                  i.created_by, i.created_at, i.updated_at, i.deleted_at, i.version,
                  p.id AS place_id, p.name AS place_name, p.icon AS place_icon,
                  p.color AS place_color, p.kind AS "place_kind: InventoryPlaceKind",
                  c.name AS container_name, c.short_code,
                  c.visual_type AS "visual_type: InventoryVisualType",
                  c.kind AS "container_kind: InventoryContainerKind"
             FROM inventory.items i
             JOIN inventory.containers c ON c.space_id = i.space_id AND c.id = i.container_id
             JOIN inventory.places p ON p.space_id = c.space_id AND p.id = c.place_id
            WHERE CASE WHEN $1::uuid IS NOT NULL THEN i.id = $1
                       ELSE i.deleted_at IS NULL
                            AND ($2::uuid IS NULL OR i.container_id = $2)
                            AND (NOT $3::bool OR c.kind = 'drop_zone')
                            AND CASE WHEN $4::uuid IS NOT NULL THEN i.space_id = $4
                                     ELSE core.space_in_scope(i.space_id, $5) END
                            AND ($6::uuid IS NULL OR i.id > $6)
                  END
            ORDER BY CASE WHEN $7::bool THEN i.created_at END DESC NULLS LAST, i.id
            LIMIT $8"#,
        f.id,
        f.container_id,
        f.unsorted,
        f.space_id,
        SpaceScope::as_sql(f.scope),
        f.after,
        f.recent,
        f.limit.max(1),
    )
    .fetch_all(&mut **conn)
    .await?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let mut tags = item_tags(&mut *conn, &ids).await?;
    let mut photos = live_photos(&mut *conn, &ids).await?;
    Ok(rows
        .into_iter()
        .map(|r| InventoryItemDetail {
            tags: tags.remove(&r.id).unwrap_or_default(),
            photos: photos.remove(&r.id).unwrap_or_default(),
            id: r.id,
            space_id: r.space_id,
            container_id: r.container_id,
            name: r.name,
            category: r.category,
            quantity: r.quantity,
            notes: r.notes,
            created_by: r.created_by,
            created_at: r.created_at,
            updated_at: r.updated_at,
            deleted_at: r.deleted_at,
            version: r.version,
            place: InventoryPlaceRef {
                id: r.place_id,
                name: r.place_name,
                icon: r.place_icon,
                color: r.place_color,
                kind: r.place_kind,
            },
            container: InventoryContainerRef {
                id: r.container_id,
                name: r.container_name,
                short_code: r.short_code,
                visual_type: r.visual_type,
                kind: r.container_kind,
            },
        })
        .collect())
}

/// One item, live or deleted.
pub async fn item(conn: &mut ScopedTx, id: Uuid) -> Result<Option<InventoryItemDetail>> {
    let mut rows = items(
        conn,
        ItemFilter {
            id: Some(id),
            limit: 1,
            ..ItemFilter::default()
        },
    )
    .await?;
    Ok(rows.pop())
}

/// The live tags of these items, by item, ordered by name.
pub async fn item_tags(
    conn: &mut ScopedTx,
    item_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<InventoryTagRef>>> {
    if item_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query!(
        "SELECT it.item_id, t.id, t.name \
           FROM inventory.item_tags it \
           JOIN inventory.tags t ON t.space_id = it.space_id AND t.id = it.tag_id \
          WHERE it.item_id = ANY($1) AND it.deleted_at IS NULL AND t.deleted_at IS NULL \
          ORDER BY t.normalized_name, t.id",
        item_ids,
    )
    .fetch_all(&mut **conn)
    .await?;
    let mut out: HashMap<Uuid, Vec<InventoryTagRef>> = HashMap::new();
    for r in rows {
        out.entry(r.item_id).or_default().push(InventoryTagRef {
            id: r.id,
            name: r.name,
        });
    }
    Ok(out)
}

/// Filters of the photo query.
#[derive(Debug, Clone, Default)]
pub struct PhotoFilter<'a> {
    /// These photos, live or deleted.
    pub ids: Option<&'a [Uuid]>,
    /// The live photos of these items.
    pub item_ids: Option<&'a [Uuid]>,
}

/// Photos with their files' type and hashes, cover first per item.
pub async fn photos(conn: &mut ScopedTx, f: PhotoFilter<'_>) -> Result<Vec<InventoryPhoto>> {
    let rows = sqlx::query_as!(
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
            WHERE CASE WHEN $1::uuid[] IS NOT NULL THEN p.id = ANY($1)
                       ELSE p.item_id = ANY($2) AND p.deleted_at IS NULL END
            ORDER BY p.item_id, p.position, p.created_at, p.id"#,
        f.ids,
        f.item_ids,
    )
    .fetch_all(&mut **conn)
    .await?;
    Ok(rows)
}

/// One photo, live or deleted.
pub async fn photo(conn: &mut ScopedTx, id: Uuid) -> Result<Option<InventoryPhoto>> {
    let ids = [id];
    let mut rows = photos(
        conn,
        PhotoFilter {
            ids: Some(&ids),
            item_ids: None,
        },
    )
    .await?;
    Ok(rows.pop())
}

/// The live photos of these items, by item, cover first.
pub async fn live_photos(
    conn: &mut ScopedTx,
    item_ids: &[Uuid],
) -> Result<HashMap<Uuid, Vec<InventoryPhoto>>> {
    if item_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = photos(
        conn,
        PhotoFilter {
            ids: None,
            item_ids: Some(item_ids),
        },
    )
    .await?;
    let mut out: HashMap<Uuid, Vec<InventoryPhoto>> = HashMap::new();
    for p in rows {
        out.entry(p.item_id).or_default().push(p);
    }
    Ok(out)
}
