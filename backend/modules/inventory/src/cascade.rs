//! Soft delete and restore with their cascades. A delete stamps the row
//! and everything below it with the transaction's `now()`, so they share one
//! `deleted_at`; a restore brings back exactly the rows with that stamp.

use chrono::{DateTime, Utc};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Error, Result};
use uuid::Uuid;

use crate::model::{InventoryDeletionImpact, InventoryShortCodeChange, InventoryVisualType};
use crate::support;
use crate::{codes, tags, text};

/// Live rows inside a place.
pub async fn place_impact(
    conn: &mut ScopedTx,
    space_id: Uuid,
    place_id: Uuid,
) -> Result<InventoryDeletionImpact> {
    let row = sqlx::query!(
        r#"WITH c AS (SELECT id FROM inventory.containers
                       WHERE space_id = $1 AND place_id = $2 AND deleted_at IS NULL),
                i AS (SELECT id FROM inventory.items
                       WHERE space_id = $1 AND container_id IN (SELECT id FROM c)
                         AND deleted_at IS NULL)
           SELECT (SELECT count(*) FROM c) AS "containers!",
                  (SELECT count(*) FROM i) AS "items!",
                  (SELECT count(*) FROM inventory.item_photos p
                    WHERE p.space_id = $1 AND p.item_id IN (SELECT id FROM i)
                      AND p.deleted_at IS NULL) AS "photos!""#,
        space_id,
        place_id,
    )
    .fetch_one(&mut **conn)
    .await?;
    Ok(InventoryDeletionImpact {
        containers: row.containers,
        items: row.items,
        photos: row.photos,
    })
}

/// Live rows inside a container.
pub async fn container_impact(
    conn: &mut ScopedTx,
    space_id: Uuid,
    container_id: Uuid,
) -> Result<InventoryDeletionImpact> {
    let row = sqlx::query!(
        r#"WITH i AS (SELECT id FROM inventory.items
                       WHERE space_id = $1 AND container_id = $2 AND deleted_at IS NULL)
           SELECT (SELECT count(*) FROM i) AS "items!",
                  (SELECT count(*) FROM inventory.item_photos p
                    WHERE p.space_id = $1 AND p.item_id IN (SELECT id FROM i)
                      AND p.deleted_at IS NULL) AS "photos!""#,
        space_id,
        container_id,
    )
    .fetch_one(&mut **conn)
    .await?;
    Ok(InventoryDeletionImpact {
        containers: 0,
        items: row.items,
        photos: row.photos,
    })
}

/// Soft-deletes the place at `version` and everything live in it; returns
/// its new version (412 when it changed meanwhile).
pub async fn delete_place(conn: &mut ScopedTx, id: Uuid, version: i32) -> Result<i32> {
    let row = sqlx::query!(
        "UPDATE inventory.places SET deleted_at = now() \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING space_id, version",
        id,
        version
    )
    .fetch_optional(&mut **conn)
    .await?
    .ok_or_else(|| support::changed("place"))?;
    let containers = sqlx::query_scalar!(
        "UPDATE inventory.containers SET deleted_at = now() \
          WHERE space_id = $1 AND place_id = $2 AND deleted_at IS NULL RETURNING id",
        row.space_id,
        id
    )
    .fetch_all(&mut **conn)
    .await?;
    delete_below_containers(conn, row.space_id, &containers).await?;
    Ok(row.version)
}

/// Soft-deletes the container at `version` and everything live in it.
pub async fn delete_container(conn: &mut ScopedTx, id: Uuid, version: i32) -> Result<i32> {
    let row = sqlx::query!(
        "UPDATE inventory.containers SET deleted_at = now() \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING space_id, version",
        id,
        version
    )
    .fetch_optional(&mut **conn)
    .await?
    .ok_or_else(|| support::changed("container"))?;
    delete_below_containers(conn, row.space_id, &[id]).await?;
    Ok(row.version)
}

async fn delete_below_containers(
    conn: &mut ScopedTx,
    space_id: Uuid,
    containers: &[Uuid],
) -> Result<()> {
    if containers.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        "UPDATE inventory.qr_bindings SET deleted_at = now() \
          WHERE space_id = $1 AND container_id = ANY($2) AND deleted_at IS NULL",
        space_id,
        containers
    )
    .execute(&mut **conn)
    .await?;
    let items = sqlx::query_scalar!(
        "UPDATE inventory.items SET deleted_at = now() \
          WHERE space_id = $1 AND container_id = ANY($2) AND deleted_at IS NULL RETURNING id",
        space_id,
        containers
    )
    .fetch_all(&mut **conn)
    .await?;
    delete_below_items(conn, space_id, &items).await
}

/// Soft-deletes the item at `version` with its tags and photos.
pub async fn delete_item(conn: &mut ScopedTx, id: Uuid, version: i32) -> Result<i32> {
    let row = sqlx::query!(
        "UPDATE inventory.items SET deleted_at = now() \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING space_id, version",
        id,
        version
    )
    .fetch_optional(&mut **conn)
    .await?
    .ok_or_else(|| support::changed("item"))?;
    delete_below_items(conn, row.space_id, &[id]).await?;
    Ok(row.version)
}

async fn delete_below_items(conn: &mut ScopedTx, space_id: Uuid, items: &[Uuid]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        "UPDATE inventory.item_tags SET deleted_at = now() \
          WHERE space_id = $1 AND item_id = ANY($2) AND deleted_at IS NULL",
        space_id,
        items
    )
    .execute(&mut **conn)
    .await?;
    sqlx::query!(
        "UPDATE inventory.item_photos SET deleted_at = now() \
          WHERE space_id = $1 AND item_id = ANY($2) AND deleted_at IS NULL",
        space_id,
        items
    )
    .execute(&mut **conn)
    .await?;
    Ok(())
}

/// Restores the place at `version` (deleted at `deleted_at`) and what was
/// deleted with it. Containers whose short code was taken meanwhile get a
/// new one.
pub async fn restore_place(
    conn: &mut ScopedTx,
    id: Uuid,
    version: i32,
    deleted_at: DateTime<Utc>,
) -> Result<Vec<InventoryShortCodeChange>> {
    let space_id = sqlx::query_scalar!(
        "UPDATE inventory.places SET deleted_at = NULL \
          WHERE id = $1 AND version = $2 AND deleted_at IS NOT NULL RETURNING space_id",
        id,
        version
    )
    .fetch_optional(&mut **conn)
    .await?
    .ok_or_else(|| support::changed("place"))?;
    let containers = sqlx::query!(
        r#"SELECT id, name, short_code, visual_type AS "visual_type: InventoryVisualType"
             FROM inventory.containers
            WHERE space_id = $1 AND place_id = $2 AND deleted_at = $3
            ORDER BY id"#,
        space_id,
        id,
        deleted_at
    )
    .fetch_all(&mut **conn)
    .await?;
    let mut changes = Vec::new();
    let mut restored = Vec::with_capacity(containers.len());
    for c in containers {
        if let Some(change) = revive_container(
            conn,
            space_id,
            c.id,
            c.name.as_deref(),
            &c.short_code,
            c.visual_type,
        )
        .await?
        {
            changes.push(change);
        }
        restored.push(c.id);
    }
    restore_below_containers(conn, space_id, &restored, deleted_at).await?;
    Ok(changes)
}

/// Brings one deleted container back, with a new short code when its own is
/// taken by a live container now.
async fn revive_container(
    conn: &mut ScopedTx,
    space_id: Uuid,
    id: Uuid,
    name: Option<&str>,
    short_code: &str,
    visual_type: InventoryVisualType,
) -> Result<Option<InventoryShortCodeChange>> {
    let code = free_short_code(conn, space_id, short_code, visual_type).await?;
    let doc = text::container_doc(name, &code);
    sqlx::query!(
        "UPDATE inventory.containers SET deleted_at = NULL, short_code = $2, search_doc = $3 \
          WHERE id = $1",
        id,
        code,
        doc
    )
    .execute(&mut **conn)
    .await?;
    Ok((code != short_code).then(|| InventoryShortCodeChange {
        container_id: id,
        old: short_code.to_owned(),
        new: code,
    }))
}

/// `wanted` when no live container of the space uses it, else a new code.
pub async fn free_short_code(
    conn: &mut ScopedTx,
    space_id: Uuid,
    wanted: &str,
    visual_type: InventoryVisualType,
) -> Result<String> {
    let mut candidate = wanted.to_owned();
    for _ in 0..8 {
        let taken = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM inventory.containers
                               WHERE space_id = $1 AND short_code = $2 AND deleted_at IS NULL)
                      AS "taken!""#,
            space_id,
            candidate
        )
        .fetch_one(&mut **conn)
        .await?;
        if !taken {
            return Ok(candidate);
        }
        candidate = codes::new_short_code(visual_type)?;
    }
    Err(Error::conflict(
        "Could not find a free short code. Try again.",
    ))
}

/// Restores the container at `version` and what was deleted with it. Its
/// place must be live (409 otherwise).
pub async fn restore_container(
    conn: &mut ScopedTx,
    id: Uuid,
    version: i32,
    deleted_at: DateTime<Utc>,
) -> Result<Option<InventoryShortCodeChange>> {
    let row = sqlx::query!(
        r#"SELECT c.space_id, c.name, c.short_code, c.version,
                  c.visual_type AS "visual_type: InventoryVisualType",
                  (p.deleted_at IS NULL) AS "place_live!"
             FROM inventory.containers c
             JOIN inventory.places p ON p.space_id = c.space_id AND p.id = c.place_id
            WHERE c.id = $1 AND c.deleted_at IS NOT NULL
            FOR UPDATE OF c"#,
        id
    )
    .fetch_optional(&mut **conn)
    .await?
    .ok_or_else(|| Error::not_found("deleted container"))?;
    if row.version != version {
        return Err(support::changed("container"));
    }
    if !row.place_live {
        return Err(Error::conflict("Restore the place first."));
    }
    let change = revive_container(
        conn,
        row.space_id,
        id,
        row.name.as_deref(),
        &row.short_code,
        row.visual_type,
    )
    .await?;
    restore_below_containers(conn, row.space_id, &[id], deleted_at).await?;
    Ok(change)
}

async fn restore_below_containers(
    conn: &mut ScopedTx,
    space_id: Uuid,
    containers: &[Uuid],
    deleted_at: DateTime<Utc>,
) -> Result<()> {
    if containers.is_empty() {
        return Ok(());
    }
    // A label whose token is live elsewhere in the space stays deleted.
    sqlx::query!(
        "UPDATE inventory.qr_bindings q SET deleted_at = NULL \
          WHERE q.space_id = $1 AND q.container_id = ANY($2) AND q.deleted_at = $3 \
            AND NOT EXISTS (SELECT 1 FROM inventory.qr_bindings o \
                             WHERE o.space_id = q.space_id AND o.deleted_at IS NULL \
                               AND (o.token = q.token OR o.container_id = q.container_id))",
        space_id,
        containers,
        deleted_at
    )
    .execute(&mut **conn)
    .await?;
    let items = sqlx::query_scalar!(
        "UPDATE inventory.items SET deleted_at = NULL \
          WHERE space_id = $1 AND container_id = ANY($2) AND deleted_at = $3 RETURNING id",
        space_id,
        containers,
        deleted_at
    )
    .fetch_all(&mut **conn)
    .await?;
    restore_below_items(conn, space_id, &items, deleted_at).await
}

/// Restores the item at `version` with its tags and photos deleted with it.
/// Its container must be live (409 otherwise).
pub async fn restore_item(
    conn: &mut ScopedTx,
    id: Uuid,
    version: i32,
    deleted_at: DateTime<Utc>,
) -> Result<()> {
    let row = sqlx::query!(
        r#"SELECT i.space_id, i.version, (c.deleted_at IS NULL) AS "container_live!"
             FROM inventory.items i
             JOIN inventory.containers c ON c.space_id = i.space_id AND c.id = i.container_id
            WHERE i.id = $1 AND i.deleted_at IS NOT NULL
            FOR UPDATE OF i"#,
        id
    )
    .fetch_optional(&mut **conn)
    .await?
    .ok_or_else(|| Error::not_found("deleted item"))?;
    if row.version != version {
        return Err(support::changed("item"));
    }
    if !row.container_live {
        return Err(Error::conflict("Restore the container first."));
    }
    sqlx::query!(
        "UPDATE inventory.items SET deleted_at = NULL WHERE id = $1",
        id
    )
    .execute(&mut **conn)
    .await?;
    restore_below_items(conn, row.space_id, &[id], deleted_at).await
}

async fn restore_below_items(
    conn: &mut ScopedTx,
    space_id: Uuid,
    items: &[Uuid],
    deleted_at: DateTime<Utc>,
) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    // Only links to tags that are still live come back.
    sqlx::query!(
        "UPDATE inventory.item_tags it SET deleted_at = NULL \
          WHERE it.space_id = $1 AND it.item_id = ANY($2) AND it.deleted_at = $3 \
            AND EXISTS (SELECT 1 FROM inventory.tags t \
                         WHERE t.space_id = it.space_id AND t.id = it.tag_id \
                           AND t.deleted_at IS NULL)",
        space_id,
        items,
        deleted_at
    )
    .execute(&mut **conn)
    .await?;
    sqlx::query!(
        "UPDATE inventory.item_photos SET deleted_at = NULL \
          WHERE space_id = $1 AND item_id = ANY($2) AND deleted_at = $3",
        space_id,
        items,
        deleted_at
    )
    .execute(&mut **conn)
    .await?;
    // Tags may have changed while the items were deleted.
    tags::refresh_item_docs(conn, items).await?;
    Ok(())
}
