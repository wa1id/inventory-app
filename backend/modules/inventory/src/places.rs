//! Places: rooms and areas. `/places`.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path, Query};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Error, Page, PageQuery, Result};
use uuid::Uuid;

use crate::cascade;
use crate::model::{
    InventoryDeletionImpact, InventoryMoveResult, InventoryPlaceCreate, InventoryPlaceDetail,
    InventoryPlaceKind, InventoryPlaceMove, InventoryPlaceUpdate, SpaceFilter,
};
use crate::moves;
use crate::rows::{self, PlaceFilter};
use crate::support::{
    self, check_version, entity, found, require_live, require_read, require_write, with_etag,
};
use crate::{dropzone, text};

/// Longest place name.
pub const NAME_MAX: usize = 80;

fn valid_icon(icon: Option<&str>) -> Result<Option<String>> {
    icon.map(|i| text::required(i, "icon", 64)).transpose()
}

fn valid_color(color: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = color else { return Ok(None) };
    let c = raw.trim();
    let ok = c.len() == 7 && c.starts_with('#') && c.bytes().skip(1).all(|b| b.is_ascii_hexdigit());
    if ok {
        Ok(Some(c.to_owned()))
    } else {
        Err(Error::invalid("color must look like #5B8DEF"))
    }
}

/// A place the person can see, live or deleted (404 otherwise).
pub async fn get_detail(tx: &mut ScopedTx, id: Uuid) -> Result<InventoryPlaceDetail> {
    found(rows::place(tx, id).await?, "place")
}

/// Places you can see, by id.
#[utoipa::path(get, path = "/places", tag = "inventory", operation_id = "place_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SpaceFilter, PageQuery),
    responses(
        (status = 200, description = "A page of places", body = Page<InventoryPlaceDetail>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(filter): Query<SpaceFilter>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<InventoryPlaceDetail>>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let rows = rows::places(
        &mut tx,
        PlaceFilter {
            id: None,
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

/// Makes a place.
#[utoipa::path(post, path = "/places", tag = "inventory", operation_id = "place_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = InventoryPlaceCreate,
    responses(
        (status = 201, description = "Made", body = InventoryPlaceDetail,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks a rule", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create(
    Auth(actor): Auth,
    Db(db): Db,
    Json(body): Json<InventoryPlaceCreate>,
) -> ApiResult<Response> {
    let name = text::required(&body.name, "name", NAME_MAX)?;
    let icon = valid_icon(body.icon.as_deref())?;
    let color = valid_color(body.color.as_deref())?;
    let mut tx = db.begin().await?;
    let decision = require_write(&mut tx, &actor, body.space_id).await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO inventory.places (space_id, name, icon, color, search_doc) \
         VALUES ($1, $2, coalesce($3, 'cube'), coalesce($4, '#5B8DEF'), $5) RETURNING id",
        body.space_id,
        name,
        icon,
        color,
        text::place_doc(&name),
    )
    .fetch_one(&mut *tx)
    .await?;
    let place = get_detail(&mut tx, id).await?;
    support::audit(
        &mut tx,
        "inventory.place.created",
        (entity::PLACE, id),
        place.space_id,
        json!({}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.place.created",
        (entity::PLACE, id),
        place.space_id,
        json!({"id": id, "version": place.version}),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::CREATED, place.version, place))
}

/// One place with its counts (also a deleted one, for undo).
#[utoipa::path(get, path = "/places/{place_id}", tag = "inventory", operation_id = "place_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("place_id" = Uuid, Path, description = "Place id")),
    responses(
        (status = 200, description = "The place", body = InventoryPlaceDetail,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such place you can see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn get(Auth(actor): Auth, Db(db): Db, Path(id): Path<Uuid>) -> ApiResult<Response> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let place = get_detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, place.version, place))
}

/// Renames a place or changes its icon or color.
#[utoipa::path(patch, path = "/places/{place_id}", tag = "inventory", operation_id = "place_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("place_id" = Uuid, Path, description = "Place id"),
        ("If-Match" = String, Header, description = "The version you edited: \"3\"")),
    request_body = InventoryPlaceUpdate,
    responses(
        (status = 200, description = "Changed", body = InventoryPlaceDetail,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live place you can see", body = Problem, content_type = "application/problem+json"),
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
    Json(body): Json<InventoryPlaceUpdate>,
) -> ApiResult<Response> {
    let name = body
        .name
        .as_deref()
        .map(|n| text::required(n, "name", NAME_MAX))
        .transpose()?;
    let icon = valid_icon(body.icon.as_deref())?;
    let color = valid_color(body.color.as_deref())?;
    let mut tx = db.begin().await?;
    let current = get_detail(&mut tx, id).await?;
    require_live("place", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("place", current.version, version)?;
    if current.kind == InventoryPlaceKind::DropZone && name.is_some() {
        return Err(dropzone::refuse("renamed").into());
    }
    let doc = name.as_deref().map(text::place_doc);
    let updated = sqlx::query_scalar!(
        "UPDATE inventory.places \
            SET name = coalesce($3, name), icon = coalesce($4, icon), \
                color = coalesce($5, color), search_doc = coalesce($6, search_doc) \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
        name,
        icon,
        color,
        doc,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(support::changed("place").into());
    }
    let place = get_detail(&mut tx, id).await?;
    let fields: Vec<&str> = [
        ("name", name.is_some()),
        ("icon", icon.is_some()),
        ("color", color.is_some()),
    ]
    .into_iter()
    .filter_map(|(f, set)| set.then_some(f))
    .collect();
    support::audit(
        &mut tx,
        "inventory.place.updated",
        (entity::PLACE, id),
        place.space_id,
        json!({"fields": fields}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.place.updated",
        (entity::PLACE, id),
        place.space_id,
        json!({"id": id, "version": place.version}),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, place.version, place))
}

/// Deletes a place with everything in it (soft: restore brings it back).
#[utoipa::path(delete, path = "/places/{place_id}", tag = "inventory", operation_id = "place_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("place_id" = Uuid, Path, description = "Place id"),
        ("If-Match" = String, Header, description = "The version you saw: \"3\"")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live place you can see", body = Problem, content_type = "application/problem+json"),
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
    require_live("place", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("place", current.version, version)?;
    if current.kind == InventoryPlaceKind::DropZone {
        return Err(dropzone::refuse("deleted").into());
    }
    let new_version = cascade::delete_place(&mut tx, id, version).await?;
    support::audit(
        &mut tx,
        "inventory.place.deleted",
        (entity::PLACE, id),
        current.space_id,
        json!({}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.place.deleted",
        (entity::PLACE, id),
        current.space_id,
        json!({"id": id, "version": new_version}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Brings back a deleted place and what was deleted with it.
#[utoipa::path(post, path = "/places/{place_id}/restore", tag = "inventory", operation_id = "place_restore",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("place_id" = Uuid, Path, description = "Place id"),
        ("If-Match" = String, Header, description = "The deleted row's version: \"4\"")),
    responses(
        (status = 200, description = "Restored", body = InventoryPlaceDetail,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such deleted place you can see", body = Problem, content_type = "application/problem+json"),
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
        return Err(Error::not_found("deleted place").into());
    };
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("place", current.version, version)?;
    cascade::restore_place(&mut tx, id, version, deleted_at).await?;
    let place = get_detail(&mut tx, id).await?;
    support::audit(
        &mut tx,
        "inventory.place.restored",
        (entity::PLACE, id),
        place.space_id,
        json!({}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.place.restored",
        (entity::PLACE, id),
        place.space_id,
        json!({"id": id, "version": place.version}),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, place.version, place))
}

/// What deleting the place would take with it.
#[utoipa::path(get, path = "/places/{place_id}/deletion-impact", tag = "inventory", operation_id = "place_deletion_impact",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("place_id" = Uuid, Path, description = "Place id")),
    responses(
        (status = 200, description = "Live rows inside", body = InventoryDeletionImpact),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such place you can see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn deletion_impact(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<InventoryDeletionImpact>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let place = get_detail(&mut tx, id).await?;
    let impact = cascade::place_impact(&mut tx, place.space_id, id).await?;
    tx.commit().await?;
    Ok(Json(impact))
}

/// Moves a place, with everything in it, to another space.
#[utoipa::path(post, path = "/places/{place_id}/move", tag = "inventory", operation_id = "place_move",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("place_id" = Uuid, Path, description = "Place id"),
        ("If-Match" = String, Header, description = "The version you saw: \"3\"")),
    request_body = InventoryPlaceMove,
    responses(
        (status = 200, description = "Moved", body = InventoryMoveResult),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in one of the spaces", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live place you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The drop zone cannot be moved", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Too much to move at once, or a bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn move_place(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(body): Json<InventoryPlaceMove>,
) -> ApiResult<Json<InventoryMoveResult>> {
    let result = moves::move_place(&state, &actor, &db, id, version, body.space_id).await?;
    Ok(Json(result))
}
