//! Containers: boxes, drawers, shelves in a place. `/containers`.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path, Query};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Error, Page, PageQuery, Result};
use uuid::Uuid;

use crate::model::{
    ContainerFilter, InventoryContainerCreate, InventoryContainerDetail, InventoryContainerField,
    InventoryContainerKind, InventoryContainerMove, InventoryContainerUpdate,
    InventoryDeletionImpact, InventoryMoveResult, InventoryPlaceKind, InventoryVisualType,
    SpaceFilter,
};
use crate::rows::{self, ContainerFilter as RowFilter};
use crate::support::{
    self, check_version, entity, found, require_live, require_read, require_write, with_etag,
};
use crate::{cascade, codes, dropzone, moves, text};

/// Longest container name.
pub const NAME_MAX: usize = 80;

/// A container the person can see, live or deleted (404 otherwise).
pub async fn get_detail(tx: &mut ScopedTx, id: Uuid) -> Result<InventoryContainerDetail> {
    found(rows::container(tx, id).await?, "container")
}

/// Inserts a container with a fresh short code (retried on a clash);
/// returns its id and code.
pub async fn insert(
    conn: &mut ScopedTx,
    space_id: Uuid,
    place_id: Uuid,
    name: Option<&str>,
    visual_type: InventoryVisualType,
) -> Result<(Uuid, String)> {
    for _ in 0..8 {
        let code = codes::new_short_code(visual_type)?;
        let doc = text::container_doc(name, &code);
        let id = sqlx::query_scalar!(
            "INSERT INTO inventory.containers \
                    (space_id, place_id, name, visual_type, short_code, search_doc) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             ON CONFLICT (space_id, short_code) WHERE deleted_at IS NULL DO NOTHING \
             RETURNING id",
            space_id,
            place_id,
            name,
            visual_type.as_str(),
            code,
            doc,
        )
        .fetch_optional(&mut **conn)
        .await?;
        if let Some(id) = id {
            return Ok((id, code));
        }
    }
    Err(Error::conflict(
        "Could not find a free short code. Try again.",
    ))
}

/// Containers you can see, by id.
#[utoipa::path(get, path = "/containers", tag = "inventory", operation_id = "container_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SpaceFilter, ContainerFilter, PageQuery),
    responses(
        (status = 200, description = "A page of containers", body = Page<InventoryContainerDetail>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(filter): Query<SpaceFilter>,
    Query(by_place): Query<ContainerFilter>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<InventoryContainerDetail>>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let rows = rows::containers(
        &mut tx,
        RowFilter {
            id: None,
            place_id: by_place.place_id,
            space_id: filter.space_id,
            scope: filter.scope,
            after: page.after,
            limit: page.fetch_limit(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Page::from_rows(rows, &page, |r| r.id)))
}

/// Makes a container in a place, with a new short code.
#[utoipa::path(post, path = "/containers", tag = "inventory", operation_id = "container_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = InventoryContainerCreate,
    responses(
        (status = 201, description = "Made", body = InventoryContainerDetail,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live place you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Containers cannot go in the drop zone", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks a rule", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create(
    Auth(actor): Auth,
    Db(db): Db,
    Json(body): Json<InventoryContainerCreate>,
) -> ApiResult<Response> {
    let name = text::optional(body.name.as_deref(), "name", NAME_MAX)?;
    let visual_type = body.visual_type.unwrap_or(InventoryVisualType::Box);
    let mut tx = db.begin().await?;
    let place = found(rows::place(&mut tx, body.place_id).await?, "place")?;
    require_live("place", place.deleted_at)?;
    let decision = require_write(&mut tx, &actor, place.space_id).await?;
    if place.kind == InventoryPlaceKind::DropZone {
        return Err(Error::conflict("Containers cannot go in the drop zone.").into());
    }
    let (id, _) = insert(
        &mut tx,
        place.space_id,
        place.id,
        name.as_deref(),
        visual_type,
    )
    .await?;
    let container = get_detail(&mut tx, id).await?;
    support::audit(
        &mut tx,
        "inventory.container.created",
        (entity::CONTAINER, id),
        container.space_id,
        json!({"place_id": place.id}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.container.created",
        (entity::CONTAINER, id),
        container.space_id,
        json!({"id": id, "version": container.version, "place_id": place.id}),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::CREATED, container.version, container))
}

/// One container with its place, item count and QR label (also a deleted
/// one, for undo).
#[utoipa::path(get, path = "/containers/{container_id}", tag = "inventory", operation_id = "container_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("container_id" = Uuid, Path, description = "Container id")),
    responses(
        (status = 200, description = "The container", body = InventoryContainerDetail,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such container you can see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn get(Auth(actor): Auth, Db(db): Db, Path(id): Path<Uuid>) -> ApiResult<Response> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let container = get_detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, container.version, container))
}

/// Renames a container or changes what it looks like (the short code stays).
#[utoipa::path(patch, path = "/containers/{container_id}", tag = "inventory", operation_id = "container_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("container_id" = Uuid, Path, description = "Container id"),
        ("If-Match" = String, Header, description = "The version you edited: \"3\"")),
    request_body = InventoryContainerUpdate,
    responses(
        (status = 200, description = "Changed", body = InventoryContainerDetail,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live container you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The drop zone cannot be renamed", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks a rule, or a bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(body): Json<InventoryContainerUpdate>,
) -> ApiResult<Response> {
    let clear_name = body.clear.contains(&InventoryContainerField::Name);
    let name = text::optional(body.name.as_deref(), "name", NAME_MAX)?;
    // An empty name clears it too.
    let name_changes = clear_name || body.name.is_some();
    let mut tx = db.begin().await?;
    let current = get_detail(&mut tx, id).await?;
    require_live("container", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("container", current.version, version)?;
    if current.kind == InventoryContainerKind::DropZone && name_changes {
        return Err(dropzone::refuse("renamed").into());
    }
    let new_name = if name_changes {
        if clear_name { None } else { name }
    } else {
        current.name.clone()
    };
    let visual_type = body.visual_type.unwrap_or(current.visual_type);
    let doc = text::container_doc(new_name.as_deref(), &current.short_code);
    let updated = sqlx::query_scalar!(
        "UPDATE inventory.containers SET name = $3, visual_type = $4, search_doc = $5 \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
        new_name,
        visual_type.as_str(),
        doc,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(support::changed("container").into());
    }
    let container = get_detail(&mut tx, id).await?;
    let fields: Vec<&str> = [
        ("name", name_changes),
        ("visual_type", body.visual_type.is_some()),
    ]
    .into_iter()
    .filter_map(|(f, set)| set.then_some(f))
    .collect();
    support::audit(
        &mut tx,
        "inventory.container.updated",
        (entity::CONTAINER, id),
        container.space_id,
        json!({"fields": fields}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.container.updated",
        (entity::CONTAINER, id),
        container.space_id,
        json!({"id": id, "version": container.version, "place_id": container.place_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, container.version, container))
}

/// Deletes a container with everything in it (soft: restore brings it back).
#[utoipa::path(delete, path = "/containers/{container_id}", tag = "inventory", operation_id = "container_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("container_id" = Uuid, Path, description = "Container id"),
        ("If-Match" = String, Header, description = "The version you saw: \"3\"")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live container you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The drop zone cannot be deleted", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let current = get_detail(&mut tx, id).await?;
    require_live("container", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("container", current.version, version)?;
    if current.kind == InventoryContainerKind::DropZone {
        return Err(dropzone::refuse("deleted").into());
    }
    let new_version = cascade::delete_container(&mut tx, id, version).await?;
    support::audit(
        &mut tx,
        "inventory.container.deleted",
        (entity::CONTAINER, id),
        current.space_id,
        json!({}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.container.deleted",
        (entity::CONTAINER, id),
        current.space_id,
        json!({"id": id, "version": new_version, "place_id": current.place_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Brings back a deleted container and what was deleted with it. Its place
/// must not be deleted.
#[utoipa::path(post, path = "/containers/{container_id}/restore", tag = "inventory", operation_id = "container_restore",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("container_id" = Uuid, Path, description = "Container id"),
        ("If-Match" = String, Header, description = "The deleted row's version: \"4\"")),
    responses(
        (status = 200, description = "Restored (its short code may be new when the old one was taken)", body = InventoryContainerDetail,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such deleted container you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Its place is deleted: restore the place first", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn restore(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    let current = get_detail(&mut tx, id).await?;
    let Some(deleted_at) = current.deleted_at else {
        return Err(Error::not_found("deleted container").into());
    };
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("container", current.version, version)?;
    let change = cascade::restore_container(&mut tx, id, version, deleted_at).await?;
    let container = get_detail(&mut tx, id).await?;
    support::audit(
        &mut tx,
        "inventory.container.restored",
        (entity::CONTAINER, id),
        container.space_id,
        json!({"short_code_changed": change.is_some()}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.container.restored",
        (entity::CONTAINER, id),
        container.space_id,
        json!({"id": id, "version": container.version, "place_id": container.place_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, container.version, container))
}

/// What deleting the container would take with it.
#[utoipa::path(get, path = "/containers/{container_id}/deletion-impact", tag = "inventory", operation_id = "container_deletion_impact",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("container_id" = Uuid, Path, description = "Container id")),
    responses(
        (status = 200, description = "Live rows inside", body = InventoryDeletionImpact),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such container you can see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn deletion_impact(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<InventoryDeletionImpact>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let container = get_detail(&mut tx, id).await?;
    let impact = cascade::container_impact(&mut tx, container.space_id, id).await?;
    tx.commit().await?;
    Ok(Json(impact))
}

/// Moves a container to another place, in this or another space.
#[utoipa::path(post, path = "/containers/{container_id}/move", tag = "inventory", operation_id = "container_move",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("container_id" = Uuid, Path, description = "Container id"),
        ("If-Match" = String, Header, description = "The version you saw: \"3\"")),
    request_body = InventoryContainerMove,
    responses(
        (status = 200, description = "Moved", body = InventoryMoveResult),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in one of the spaces", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live container or place you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The drop zone cannot be moved, nor can things go into the drop-zone place", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Too much to move at once, or a bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn move_container(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(body): Json<InventoryContainerMove>,
) -> ApiResult<Json<InventoryMoveResult>> {
    let result = moves::move_container(&state, &actor, &db, id, version, body.place_id).await?;
    Ok(Json(result))
}
