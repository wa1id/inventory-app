//! Moving items, containers and places, within a space (one row changes)
//! or to another space (everything below moves along, keeping ids; the old
//! space gets departures rows for the sync).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::json;
use thuis_api::AppState;
use thuis_kernel::access::Decision;
use thuis_kernel::db::{ScopedDb, ScopedTx};
use thuis_kernel::files::{self, FileStore, NewFile};
use thuis_kernel::{Actor, Error, Result};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

use crate::model::{
    InventoryContainerKind, InventoryEntity, InventoryItemDetail, InventoryMoveCounts,
    InventoryMoveResult, InventoryPlaceKind, InventoryShortCodeChange, InventoryVisualType,
};
use crate::support::{self, check_version, entity, found, require_live, require_write};
use crate::{cascade, containers, dropzone, items, places, rows, tags, text};

/// Most rows one move may take along.
pub const MAX_ROWS: i64 = 5000;

/// What moves to another space, and where its root goes.
#[derive(Debug, Default)]
struct Subtree {
    places: Vec<Uuid>,
    containers: Vec<Uuid>,
    items: Vec<Uuid>,
    /// The moved container's new place (container moves).
    container_parent: Option<(Uuid, Uuid)>,
    /// The moved item's new container (item moves).
    item_parent: Option<(Uuid, Uuid)>,
}

async fn departure(
    tx: &mut ScopedTx,
    space: Uuid,
    what: InventoryEntity,
    rows: &[(Uuid, i32)],
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let (ids, versions): (Vec<Uuid>, Vec<i32>) = rows.iter().copied().unzip();
    sqlx::query!(
        "INSERT INTO inventory.departures (space_id, entity, entity_id, entity_version) \
         SELECT $1, $2, d.id, d.version FROM unnest($3::uuid[], $4::int4[]) AS d(id, version)",
        space,
        what.as_str(),
        &ids,
        &versions,
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn count(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Moves `tree` from space `from` to space `to`. The caller checked write
/// access to both and the root's version.
#[allow(clippy::too_many_lines)]
async fn move_subtree(
    tx: &mut ScopedTx,
    actor: &Actor,
    store: &FileStore,
    from: Uuid,
    to: Uuid,
    tree: &Subtree,
) -> Result<InventoryMoveResult> {
    // Everything below the roots, deleted rows too.
    let mut container_ids = tree.containers.clone();
    if !tree.places.is_empty() {
        container_ids.extend(
            sqlx::query_scalar!(
                "SELECT id FROM inventory.containers WHERE space_id = $1 AND place_id = ANY($2)",
                from,
                &tree.places
            )
            .fetch_all(&mut **tx)
            .await?,
        );
    }
    let mut item_ids = tree.items.clone();
    if !container_ids.is_empty() {
        item_ids.extend(
            sqlx::query_scalar!(
                "SELECT id FROM inventory.items WHERE space_id = $1 AND container_id = ANY($2)",
                from,
                &container_ids
            )
            .fetch_all(&mut **tx)
            .await?,
        );
    }
    let totals = sqlx::query!(
        r#"SELECT (SELECT count(*) FROM inventory.item_tags
                    WHERE space_id = $1 AND item_id = ANY($2)) AS "item_tags!",
                  (SELECT count(*) FROM inventory.item_photos
                    WHERE space_id = $1 AND item_id = ANY($2)) AS "photos!",
                  (SELECT count(*) FROM inventory.qr_bindings
                    WHERE space_id = $1 AND container_id = ANY($3)) AS "qr!""#,
        from,
        &item_ids,
        &container_ids
    )
    .fetch_one(&mut **tx)
    .await?;
    let total = count(tree.places.len())
        + count(container_ids.len())
        + count(item_ids.len())
        + totals.item_tags
        + totals.photos
        + totals.qr;
    if total > MAX_ROWS {
        return Err(Error::invalid(
            "Too much to move at once; move the containers one by one.",
        ));
    }

    // Parents and children are rewritten in any order; checked at commit.
    sqlx::query("SET CONSTRAINTS ALL DEFERRED")
        .execute(&mut **tx)
        .await?;

    let mut result = InventoryMoveResult::default();

    // Places.
    let moved_places: Vec<(Uuid, i32)> = sqlx::query!(
        "UPDATE inventory.places SET space_id = $2 WHERE space_id = $1 AND id = ANY($3) \
         RETURNING id, version",
        from,
        to,
        &tree.places
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.id, r.version))
    .collect();
    departure(tx, from, InventoryEntity::Place, &moved_places).await?;

    // Containers: a live one whose short code is taken there gets a new one.
    let current = sqlx::query!(
        r#"SELECT id, name, short_code, deleted_at,
                  visual_type AS "visual_type: InventoryVisualType"
             FROM inventory.containers WHERE space_id = $1 AND id = ANY($2) ORDER BY id"#,
        from,
        &container_ids
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut moved_containers = Vec::with_capacity(current.len());
    for c in current {
        let code = if c.deleted_at.is_none() {
            cascade::free_short_code(tx, to, &c.short_code, c.visual_type).await?
        } else {
            c.short_code.clone()
        };
        if code != c.short_code {
            result.short_codes_changed.push(InventoryShortCodeChange {
                container_id: c.id,
                old: c.short_code.clone(),
                new: code.clone(),
            });
        }
        let place = tree
            .container_parent
            .filter(|(id, _)| *id == c.id)
            .map(|(_, place)| place);
        let version = sqlx::query_scalar!(
            "UPDATE inventory.containers \
                SET space_id = $2, place_id = coalesce($3, place_id), short_code = $4, \
                    search_doc = $5 \
              WHERE id = $1 RETURNING version",
            c.id,
            to,
            place,
            code,
            text::container_doc(c.name.as_deref(), &code),
        )
        .fetch_one(&mut **tx)
        .await?;
        moved_containers.push((c.id, version));
    }
    departure(tx, from, InventoryEntity::Container, &moved_containers).await?;

    // QR labels keep their token; one already live there wins.
    let moved_qr: Vec<(Uuid, i32)> = sqlx::query!(
        "UPDATE inventory.qr_bindings q \
            SET space_id = $2, \
                deleted_at = CASE WHEN q.deleted_at IS NULL AND EXISTS ( \
                                    SELECT 1 FROM inventory.qr_bindings o \
                                     WHERE o.space_id = $2 AND o.token = q.token \
                                       AND o.deleted_at IS NULL) \
                                  THEN now() ELSE q.deleted_at END \
          WHERE q.space_id = $1 AND q.container_id = ANY($3) \
          RETURNING id, version",
        from,
        to,
        &container_ids
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.id, r.version))
    .collect();
    departure(tx, from, InventoryEntity::QrBinding, &moved_qr).await?;

    // Items.
    let (item_root, new_container) = tree.item_parent.unzip();
    let moved_items: Vec<(Uuid, i32)> = sqlx::query!(
        "UPDATE inventory.items \
            SET space_id = $2, \
                container_id = CASE WHEN id = $4 THEN $5 ELSE container_id END \
          WHERE space_id = $1 AND id = ANY($3) RETURNING id, version",
        from,
        to,
        &item_ids,
        item_root,
        new_container,
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.id, r.version))
    .collect();
    departure(tx, from, InventoryEntity::Item, &moved_items).await?;

    // Item tags point to the target's tag of the same name (made when
    // missing); removed links do not move, they are dropped.
    let links = sqlx::query!(
        "SELECT it.id, it.version, it.deleted_at, t.name, t.normalized_name \
           FROM inventory.item_tags it \
           JOIN inventory.tags t ON t.space_id = it.space_id AND t.id = it.tag_id \
          WHERE it.space_id = $1 AND it.item_id = ANY($2)",
        from,
        &item_ids
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut names: Vec<(String, String)> = Vec::new();
    for l in links.iter().filter(|l| l.deleted_at.is_none()) {
        if !names.iter().any(|(_, n)| *n == l.normalized_name) {
            names.push((l.name.clone(), l.normalized_name.clone()));
        }
    }
    let target_tags = tags::find_or_create(tx, to, &names).await?;
    let by_name: HashMap<&str, Uuid> = names
        .iter()
        .zip(&target_tags)
        .map(|((_, n), t)| (n.as_str(), t.id))
        .collect();
    let mut moved_links = Vec::new();
    let mut dropped_links = Vec::new();
    for l in &links {
        match (l.deleted_at, by_name.get(l.normalized_name.as_str())) {
            (None, Some(tag)) => {
                let version = sqlx::query_scalar!(
                    "UPDATE inventory.item_tags SET space_id = $2, tag_id = $3 \
                      WHERE id = $1 RETURNING version",
                    l.id,
                    to,
                    tag
                )
                .fetch_one(&mut **tx)
                .await?;
                moved_links.push((l.id, version));
            }
            _ => {
                sqlx::query!("DELETE FROM inventory.item_tags WHERE id = $1", l.id)
                    .execute(&mut **tx)
                    .await?;
                dropped_links.push((l.id, l.version + 1));
            }
        }
    }
    departure(tx, from, InventoryEntity::ItemTag, &moved_links).await?;
    departure(tx, from, InventoryEntity::ItemTag, &dropped_links).await?;
    let live_items: Vec<Uuid> = moved_items.iter().map(|(id, _)| *id).collect();
    tags::refresh_item_docs(tx, &live_items).await?;

    // Photos: files are re-created in the target from the same blob (no
    // extra disk use) and the old rows soft-deleted.
    let photos = sqlx::query!(
        "SELECT id, deleted_at, file_id, thumb_file_id FROM inventory.item_photos \
          WHERE space_id = $1 AND item_id = ANY($2) ORDER BY id",
        from,
        &item_ids
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut moved_photos = Vec::with_capacity(photos.len());
    for p in photos {
        let (file, thumb) = if p.deleted_at.is_none() {
            (
                copy_file(tx, store, p.file_id, to).await?,
                copy_file(tx, store, p.thumb_file_id, to).await?,
            )
        } else {
            (None, None)
        };
        let version = sqlx::query_scalar!(
            "UPDATE inventory.item_photos SET space_id = $2, file_id = $3, thumb_file_id = $4 \
              WHERE id = $1 RETURNING version",
            p.id,
            to,
            file,
            thumb
        )
        .fetch_one(&mut **tx)
        .await?;
        for old in [p.file_id, p.thumb_file_id].into_iter().flatten() {
            release_file(tx, actor, old).await?;
        }
        moved_photos.push((p.id, version));
    }
    departure(tx, from, InventoryEntity::Photo, &moved_photos).await?;

    result.moved = InventoryMoveCounts {
        places: count(moved_places.len()),
        containers: count(moved_containers.len()),
        items: count(moved_items.len()),
        photos: count(moved_photos.len()),
        qr_bindings: count(moved_qr.len()),
    };
    Ok(result)
}

/// A copy of file `id` (when there is one and it is still there) in space
/// `to`, from the same blob.
async fn copy_file(
    tx: &mut ScopedTx,
    store: &FileStore,
    id: Option<Uuid>,
    to: Uuid,
) -> Result<Option<Uuid>> {
    let Some(id) = id else { return Ok(None) };
    let file = match files::get(tx, id).await {
        Ok(file) => file,
        Err(Error::NotFound(_)) => return Ok(None),
        Err(e) => return Err(e),
    };
    let hash = file.hash()?;
    let blob = store.open(&hash).await?;
    let len = u64::try_from(file.bytes).ok();
    let staged = store.stage(ReaderStream::new(blob), len).await?;
    let copy = files::create(
        tx,
        store,
        staged,
        NewFile {
            space_id: to,
            name: Some(&file.name),
            owner: Some(entity::ITEM),
        },
    )
    .await?;
    Ok(Some(copy.id))
}

async fn release_file(tx: &mut ScopedTx, actor: &Actor, id: Uuid) -> Result<()> {
    match files::get(tx, id).await {
        Ok(file) => files::delete(tx, actor, id, file.version).await,
        Err(Error::NotFound(_)) => Ok(()),
        Err(e) => Err(e),
    }
}

struct Moved<'a> {
    action: &'a str,
    kind: &'a str,
    id: Uuid,
    from: Uuid,
    to: Uuid,
    version: i32,
    parent: Option<(&'a str, Uuid)>,
}

/// The audit row and the two events of a move.
async fn record(
    tx: &mut ScopedTx,
    m: &Moved<'_>,
    decision: &Decision,
    details: serde_json::Value,
) -> Result<()> {
    support::audit(tx, m.action, (m.kind, m.id), m.to, details, decision).await?;
    let mut payload = json!({"id": m.id, "version": m.version, "from_space_id": m.from});
    if let (Some((key, parent)), Some(map)) = (m.parent, payload.as_object_mut()) {
        map.insert(key.to_owned(), json!(parent));
    }
    support::event(tx, m.action, (m.kind, m.id), m.to, payload).await?;
    if m.from != m.to {
        support::event(tx, m.action, (m.kind, m.id), m.from, json!({"id": m.id})).await?;
    }
    Ok(())
}

fn file_store(state: &AppState) -> Result<Arc<FileStore>> {
    state.services().require::<FileStore>()
}

/// `POST /items/{id}/move`.
pub async fn move_item(
    state: &AppState,
    actor: &Actor,
    db: &ScopedDb,
    id: Uuid,
    version: i32,
    container_id: Uuid,
) -> Result<InventoryItemDetail> {
    let mut tx = db.begin().await?;
    let item = items::get_detail(&mut tx, id).await?;
    require_live("item", item.deleted_at)?;
    let target = found(rows::container(&mut tx, container_id).await?, "container")?;
    require_live("container", target.deleted_at)?;
    let decision = require_write(&mut tx, actor, item.space_id).await?;
    check_version("item", item.version, version)?;
    let from = item.space_id;
    let to = target.space_id;
    let details;
    if from == to {
        sqlx::query_scalar!(
            "UPDATE inventory.items SET container_id = $3 \
              WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
            id,
            version,
            container_id
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| support::changed("item"))?;
        details = json!({"from_container_id": item.container_id, "to_container_id": container_id});
    } else {
        require_write(&mut tx, actor, to).await?;
        let store = file_store(state)?;
        let result = move_subtree(
            &mut tx,
            actor,
            &store,
            from,
            to,
            &Subtree {
                items: vec![id],
                item_parent: Some((id, container_id)),
                ..Subtree::default()
            },
        )
        .await?;
        details = json!({
            "from_container_id": item.container_id, "to_container_id": container_id,
            "from_space_id": from, "photos": result.moved.photos,
        });
    }
    let moved = items::get_detail(&mut tx, id).await?;
    record(
        &mut tx,
        &Moved {
            action: "inventory.item.moved",
            kind: entity::ITEM,
            id,
            from,
            to,
            version: moved.version,
            parent: Some(("container_id", container_id)),
        },
        &decision,
        details,
    )
    .await?;
    tx.commit().await?;
    Ok(moved)
}

/// `POST /containers/{id}/move`.
pub async fn move_container(
    state: &AppState,
    actor: &Actor,
    db: &ScopedDb,
    id: Uuid,
    version: i32,
    place_id: Uuid,
) -> Result<InventoryMoveResult> {
    let mut tx = db.begin().await?;
    let container = containers::get_detail(&mut tx, id).await?;
    require_live("container", container.deleted_at)?;
    let place = found(rows::place(&mut tx, place_id).await?, "place")?;
    require_live("place", place.deleted_at)?;
    let decision = require_write(&mut tx, actor, container.space_id).await?;
    check_version("container", container.version, version)?;
    if container.kind == InventoryContainerKind::DropZone {
        return Err(dropzone::refuse("moved"));
    }
    if place.kind == InventoryPlaceKind::DropZone {
        return Err(Error::conflict("Containers cannot go in the drop zone."));
    }
    let from = container.space_id;
    let to = place.space_id;
    let result = if from == to {
        sqlx::query_scalar!(
            "UPDATE inventory.containers SET place_id = $3 \
              WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
            id,
            version,
            place_id
        )
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| support::changed("container"))?;
        InventoryMoveResult {
            moved: InventoryMoveCounts {
                containers: 1,
                ..InventoryMoveCounts::default()
            },
            short_codes_changed: Vec::new(),
        }
    } else {
        require_write(&mut tx, actor, to).await?;
        let store = file_store(state)?;
        move_subtree(
            &mut tx,
            actor,
            &store,
            from,
            to,
            &Subtree {
                containers: vec![id],
                container_parent: Some((id, place_id)),
                ..Subtree::default()
            },
        )
        .await?
    };
    let moved = containers::get_detail(&mut tx, id).await?;
    record(
        &mut tx,
        &Moved {
            action: "inventory.container.moved",
            kind: entity::CONTAINER,
            id,
            from,
            to,
            version: moved.version,
            parent: Some(("place_id", place_id)),
        },
        &decision,
        json!({"from_place_id": container.place_id, "to_place_id": place_id,
               "from_space_id": from, "moved": result.moved}),
    )
    .await?;
    tx.commit().await?;
    Ok(result)
}

/// `POST /places/{id}/move`.
pub async fn move_place(
    state: &AppState,
    actor: &Actor,
    db: &ScopedDb,
    id: Uuid,
    version: i32,
    space_id: Uuid,
) -> Result<InventoryMoveResult> {
    let mut tx = db.begin().await?;
    let place = places::get_detail(&mut tx, id).await?;
    require_live("place", place.deleted_at)?;
    let decision = require_write(&mut tx, actor, place.space_id).await?;
    check_version("place", place.version, version)?;
    if place.kind == InventoryPlaceKind::DropZone {
        return Err(dropzone::refuse("moved"));
    }
    if place.space_id == space_id {
        return Err(Error::invalid("The place is in this space already."));
    }
    require_write(&mut tx, actor, space_id).await?;
    let store = file_store(state)?;
    let from = place.space_id;
    let result = move_subtree(
        &mut tx,
        actor,
        &store,
        from,
        space_id,
        &Subtree {
            places: vec![id],
            ..Subtree::default()
        },
    )
    .await?;
    let moved = places::get_detail(&mut tx, id).await?;
    record(
        &mut tx,
        &Moved {
            action: "inventory.place.moved",
            kind: entity::PLACE,
            id,
            from,
            to: space_id,
            version: moved.version,
            parent: None,
        },
        &decision,
        json!({"from_space_id": from, "moved": result.moved}),
    )
    .await?;
    tx.commit().await?;
    Ok(result)
}
