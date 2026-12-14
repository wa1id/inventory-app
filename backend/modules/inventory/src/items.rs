//! Items: the things. `/items`.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path, Query};
use thuis_api::{ApiResult, AppState, Auth, Db, Problem};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Error, Page, PageQuery, Result, SpaceScope};
use uuid::Uuid;

use crate::model::{
    InventoryItemCounts, InventoryItemCreate, InventoryItemDetail, InventoryItemField,
    InventoryItemList, InventoryItemMove, InventoryItemUpdate, ItemFilter, RecentQuery,
    SpaceFilter,
};
use crate::request_keys::{self, IdempotencyKey, Operation};
use crate::rows::{self, ItemFilter as RowFilter};
use crate::support::{
    self, WRITE, check_version, entity, found, require_live, require_read, require_write, with_etag,
};
use crate::{cascade, dropzone, moves, tags, text};

/// Longest item name.
pub const NAME_MAX: usize = 200;
/// Longest category.
pub const CATEGORY_MAX: usize = 80;
/// Longest notes.
pub const NOTES_MAX: usize = 4000;
/// Smallest quantity (filed here, none there right now).
pub const QUANTITY_MIN: i32 = 0;
/// Largest quantity.
pub const QUANTITY_MAX: i32 = 9999;

/// Default and largest `limit` of `/items/recent`.
const RECENT_DEFAULT: u32 = 40;
const RECENT_MAX: u32 = 100;

/// An item the person can see, live or deleted (404 otherwise).
pub async fn get_detail(tx: &mut ScopedTx, id: Uuid) -> Result<InventoryItemDetail> {
    found(rows::item(tx, id).await?, "item")
}

fn valid_name(raw: &str) -> Result<String> {
    text::required(raw, "name", NAME_MAX)
}

fn valid_quantity(q: i32) -> Result<i32> {
    if (QUANTITY_MIN..=QUANTITY_MAX).contains(&q) {
        Ok(q)
    } else {
        Err(Error::invalid(format!(
            "quantity must be between {QUANTITY_MIN} and {QUANTITY_MAX}"
        )))
    }
}

/// Today's `clampQuantity`: a stored quantity from elsewhere (imports) kept
/// in range.
pub fn clamp_quantity(q: i64) -> i32 {
    let clamped = q.clamp(i64::from(QUANTITY_MIN), i64::from(QUANTITY_MAX));
    i32::try_from(clamped).unwrap_or(QUANTITY_MIN)
}

fn event_payload(item: &InventoryItemDetail) -> serde_json::Value {
    json!({"id": item.id, "version": item.version, "container_id": item.container_id})
}

/// Live items you can see, by id.
#[utoipa::path(get, path = "/items", tag = "inventory", operation_id = "item_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SpaceFilter, ItemFilter, PageQuery),
    responses(
        (status = 200, description = "A page of items", body = Page<InventoryItemDetail>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(filter): Query<SpaceFilter>,
    Query(items): Query<ItemFilter>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<InventoryItemDetail>>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let rows = rows::items(
        &mut tx,
        RowFilter {
            container_id: items.container_id,
            unsorted: items.unsorted.unwrap_or(false),
            space_id: filter.space_id,
            scope: filter.scope,
            after: page.after,
            limit: page.fetch_limit(),
            ..RowFilter::default()
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Page::from_rows(rows, &page, |r| r.id)))
}

/// The newest items, drop zone included.
#[utoipa::path(get, path = "/items/recent", tag = "inventory", operation_id = "item_recent",
    security(("bearer" = []), ("session_cookie" = [])),
    params(RecentQuery),
    responses(
        (status = 200, description = "Newest first", body = InventoryItemList),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn recent(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<RecentQuery>,
) -> ApiResult<Json<InventoryItemList>> {
    require_read(&actor)?;
    let limit = query.limit.unwrap_or(RECENT_DEFAULT).clamp(1, RECENT_MAX);
    let mut tx = db.begin().await?;
    let items = rows::items(
        &mut tx,
        RowFilter {
            scope: query.scope,
            recent: true,
            limit: i64::from(limit),
            ..RowFilter::default()
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(InventoryItemList { items }))
}

/// How many live items there are, and how many wait in drop zones.
#[utoipa::path(get, path = "/items/counts", tag = "inventory", operation_id = "item_counts",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SpaceFilter),
    responses(
        (status = 200, description = "The counts", body = InventoryItemCounts),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn counts(
    Auth(actor): Auth,
    Db(db): Db,
    Query(filter): Query<SpaceFilter>,
) -> ApiResult<Json<InventoryItemCounts>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let row = sqlx::query!(
        r#"SELECT count(*) AS "total!",
                  count(*) FILTER (WHERE c.kind = 'drop_zone') AS "unsorted!"
             FROM inventory.items i
             JOIN inventory.containers c ON c.space_id = i.space_id AND c.id = i.container_id
            WHERE i.deleted_at IS NULL
              AND CASE WHEN $1::uuid IS NOT NULL THEN i.space_id = $1
                       ELSE core.space_in_scope(i.space_id, $2) END"#,
        filter.space_id,
        SpaceScope::as_sql(filter.scope),
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(InventoryItemCounts {
        total: row.total,
        unsorted: row.unsorted,
    }))
}

/// Makes an item, in a container or the space's drop zone, with its tags.
/// With an `Idempotency-Key`, sending the same request again answers with
/// the first answer and makes nothing.
#[utoipa::path(post, path = "/items", tag = "inventory", operation_id = "item_create",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("Idempotency-Key" = Option<String>, Header,
            description = "Optional: a new random value per item (a UUID), 1-200 visible ASCII characters. \
                           The same request with the same key again (a retry after a lost answer) answers \
                           with the first answer (status, body, ETag) and makes nothing; the key counts for \
                           30 days, per person.")),
    request_body = InventoryItemCreate,
    responses(
        (status = 201, description = "Made (or, for a known key, made by the first request)", body = InventoryItemDetail,
         headers(
            ("ETag" = String, description = "The row version, for If-Match"),
            ("Idempotent-Replayed" = String, description = "`true` when the answer is the first request's under this Idempotency-Key"),
         )),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live container you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The Idempotency-Key made an item you can no longer see (`inventory.key_reused`)", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks a rule, neither container_id nor space_id, a bad Idempotency-Key (`inventory.key_invalid`), or the key was used for another request (`inventory.key_reused`)", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create(
    Auth(actor): Auth,
    Db(db): Db,
    IdempotencyKey(key): IdempotencyKey,
    Json(body): Json<InventoryItemCreate>,
) -> ApiResult<Response> {
    let name = body
        .name
        .as_deref()
        .map(valid_name)
        .transpose()?
        .unwrap_or_default();
    let category = text::optional(body.category.as_deref(), "category", CATEGORY_MAX)?;
    let notes = text::optional(body.notes.as_deref(), "notes", NOTES_MAX)?;
    let quantity = valid_quantity(body.quantity.unwrap_or(1))?;
    let tag_names = tags::tag_names(body.tags.as_deref().unwrap_or_default())?;

    // The request as checked: what the key's fingerprint covers.
    let keyed = key.as_deref().map(|key| {
        let request = json!({
            "container_id": body.container_id,
            "space_id": body.space_id,
            "name": name,
            "category": category,
            "quantity": quantity,
            "notes": notes,
            "tags": tag_names.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        });
        let fingerprint =
            request_keys::fingerprint(Operation::ItemCreate, &[request.to_string().as_bytes()]);
        (key, fingerprint)
    });
    if let Some((key, fingerprint)) = &keyed {
        actor.require_permission(WRITE)?;
        if let Some(earlier) = request_keys::find(&db, &actor, key).await? {
            return Ok(
                request_keys::replay(&db, earlier, Operation::ItemCreate, fingerprint).await?,
            );
        }
    }

    let mut tx = db.begin().await?;
    let (space_id, container_id, decision) = match (body.container_id, body.space_id) {
        (Some(container_id), space) => {
            let container = found(rows::container(&mut tx, container_id).await?, "container")?;
            require_live("container", container.deleted_at)?;
            if space.is_some_and(|s| s != container.space_id) {
                return Err(
                    Error::invalid("space_id is not the container's space; leave it out").into(),
                );
            }
            let decision = require_write(&mut tx, &actor, container.space_id).await?;
            (container.space_id, container.id, decision)
        }
        (None, Some(space_id)) => {
            let decision = require_write(&mut tx, &actor, space_id).await?;
            let zone = dropzone::ensure(&mut tx, space_id, None).await?;
            (space_id, zone.container_id, decision)
        }
        (None, None) => {
            return Err(Error::invalid("give container_id, or space_id for the drop zone").into());
        }
    };
    let claim = match &keyed {
        Some((key, fingerprint)) => {
            let claimed = request_keys::claim(
                &mut tx,
                &actor,
                space_id,
                key,
                Operation::ItemCreate,
                fingerprint,
            )
            .await?;
            let Some(claim) = claimed else {
                // Another request with this key came first: its answer.
                tx.rollback().await?;
                return Ok(request_keys::after_lost_claim(
                    &db,
                    &actor,
                    key,
                    Operation::ItemCreate,
                    fingerprint,
                )
                .await?);
            };
            Some(claim)
        }
        None => None,
    };
    let tag_refs = tags::find_or_create(&mut tx, space_id, &tag_names).await?;
    let doc = text::item_doc(
        &name,
        category.as_deref(),
        tag_refs.iter().map(|t| t.name.as_str()),
    );
    let id = sqlx::query_scalar!(
        "INSERT INTO inventory.items \
                (space_id, container_id, name, category, quantity, notes, search_doc) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id",
        space_id,
        container_id,
        name,
        category,
        quantity,
        notes,
        doc,
    )
    .fetch_one(&mut *tx)
    .await?;
    let tag_ids: Vec<Uuid> = tag_refs.iter().map(|t| t.id).collect();
    tags::link(&mut tx, space_id, id, &tag_ids).await?;
    let item = get_detail(&mut tx, id).await?;
    support::audit(
        &mut tx,
        "inventory.item.created",
        (entity::ITEM, id),
        space_id,
        json!({"container_id": container_id}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.item.created",
        (entity::ITEM, id),
        space_id,
        event_payload(&item),
    )
    .await?;
    let response = match claim {
        Some(claim) => {
            let body = serde_json::to_string(&item).map_err(|e| Error::internal(e.to_string()))?;
            request_keys::complete(&mut tx, claim, id, StatusCode::CREATED, item.version, body)
                .await?
        }
        None => with_etag(StatusCode::CREATED, item.version, item),
    };
    tx.commit().await?;
    Ok(response)
}

/// One item with where it is, its tags and photos (also a deleted one, for
/// undo).
#[utoipa::path(get, path = "/items/{item_id}", tag = "inventory", operation_id = "item_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("item_id" = Uuid, Path, description = "Item id")),
    responses(
        (status = 200, description = "The item", body = InventoryItemDetail,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such item you can see", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn get(Auth(actor): Auth, Db(db): Db, Path(id): Path<Uuid>) -> ApiResult<Response> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let item = get_detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, item.version, item))
}

/// Changes an item's fields or tags.
#[utoipa::path(patch, path = "/items/{item_id}", tag = "inventory", operation_id = "item_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("item_id" = Uuid, Path, description = "Item id"),
        ("If-Match" = String, Header, description = "The version you edited: \"3\"")),
    request_body = InventoryItemUpdate,
    responses(
        (status = 200, description = "Changed", body = InventoryItemDetail,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live item you can see", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks a rule, or a bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(body): Json<InventoryItemUpdate>,
) -> ApiResult<Response> {
    let name = body.name.as_deref().map(valid_name).transpose()?;
    let category = text::optional(body.category.as_deref(), "category", CATEGORY_MAX)?;
    let notes = text::optional(body.notes.as_deref(), "notes", NOTES_MAX)?;
    let quantity = body.quantity.map(valid_quantity).transpose()?;
    let tag_names = body.tags.as_deref().map(tags::tag_names).transpose()?;
    let clear_category = body.clear.contains(&InventoryItemField::Category);
    let clear_notes = body.clear.contains(&InventoryItemField::Notes);

    let mut tx = db.begin().await?;
    let current = get_detail(&mut tx, id).await?;
    require_live("item", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("item", current.version, version)?;

    let new_name = name.clone().unwrap_or_else(|| current.name.clone());
    let new_category = if clear_category {
        None
    } else if body.category.is_some() {
        category
    } else {
        current.category.clone()
    };
    let new_notes = if clear_notes {
        None
    } else if body.notes.is_some() {
        notes
    } else {
        current.notes.clone()
    };
    let new_quantity = quantity.unwrap_or(current.quantity);
    let tag_refs = match &tag_names {
        Some(names) => {
            let refs = tags::find_or_create(&mut tx, current.space_id, names).await?;
            let ids: Vec<Uuid> = refs.iter().map(|t| t.id).collect();
            tags::link(&mut tx, current.space_id, id, &ids).await?;
            refs
        }
        None => current.tags.clone(),
    };
    let doc = text::item_doc(
        &new_name,
        new_category.as_deref(),
        tag_refs.iter().map(|t| t.name.as_str()),
    );
    let updated = sqlx::query_scalar!(
        "UPDATE inventory.items \
            SET name = $3, category = $4, quantity = $5, notes = $6, search_doc = $7 \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
        new_name,
        new_category,
        new_quantity,
        new_notes,
        doc,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(support::changed("item").into());
    }
    let item = get_detail(&mut tx, id).await?;
    let fields: Vec<&str> = [
        ("name", name.is_some()),
        ("category", body.category.is_some() || clear_category),
        ("quantity", quantity.is_some()),
        ("notes", body.notes.is_some() || clear_notes),
        ("tags", tag_names.is_some()),
    ]
    .into_iter()
    .filter_map(|(f, set)| set.then_some(f))
    .collect();
    support::audit(
        &mut tx,
        "inventory.item.updated",
        (entity::ITEM, id),
        item.space_id,
        json!({"fields": fields}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.item.updated",
        (entity::ITEM, id),
        item.space_id,
        event_payload(&item),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, item.version, item))
}

/// Deletes an item with its photos (soft: restore brings it back).
#[utoipa::path(delete, path = "/items/{item_id}", tag = "inventory", operation_id = "item_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("item_id" = Uuid, Path, description = "Item id"),
        ("If-Match" = String, Header, description = "The version you saw: \"3\"")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live item you can see", body = Problem, content_type = "application/problem+json"),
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
    require_live("item", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("item", current.version, version)?;
    let new_version = cascade::delete_item(&mut tx, id, version).await?;
    support::audit(
        &mut tx,
        "inventory.item.deleted",
        (entity::ITEM, id),
        current.space_id,
        json!({}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.item.deleted",
        (entity::ITEM, id),
        current.space_id,
        json!({"id": id, "version": new_version, "container_id": current.container_id}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Brings back a deleted item with what was deleted with it. Its container
/// must not be deleted.
#[utoipa::path(post, path = "/items/{item_id}/restore", tag = "inventory", operation_id = "item_restore",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("item_id" = Uuid, Path, description = "Item id"),
        ("If-Match" = String, Header, description = "The deleted row's version: \"4\"")),
    responses(
        (status = 200, description = "Restored", body = InventoryItemDetail,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such deleted item you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Its container is deleted: restore the container first", body = Problem, content_type = "application/problem+json"),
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
        return Err(Error::not_found("deleted item").into());
    };
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("item", current.version, version)?;
    cascade::restore_item(&mut tx, id, version, deleted_at).await?;
    let item = get_detail(&mut tx, id).await?;
    support::audit(
        &mut tx,
        "inventory.item.restored",
        (entity::ITEM, id),
        item.space_id,
        json!({}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.item.restored",
        (entity::ITEM, id),
        item.space_id,
        event_payload(&item),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, item.version, item))
}

/// Moves an item to another container, in this or another space.
#[utoipa::path(post, path = "/items/{item_id}/move", tag = "inventory", operation_id = "item_move",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("item_id" = Uuid, Path, description = "Item id"),
        ("If-Match" = String, Header, description = "The version you saw: \"3\"")),
    request_body = InventoryItemMove,
    responses(
        (status = 200, description = "Moved", body = InventoryItemDetail,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in one of the spaces", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live item or container you can see", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn move_item(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(body): Json<InventoryItemMove>,
) -> ApiResult<Response> {
    let item = moves::move_item(&state, &actor, &db, id, version, body.container_id).await?;
    Ok(with_etag(StatusCode::OK, item.version, item))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from src/core/__tests__/quantity.test.ts.

    #[test]
    fn clamp_keeps_a_whole_number_in_range() {
        assert_eq!(clamp_quantity(0), 0);
        assert_eq!(clamp_quantity(8), 8);
        assert_eq!(clamp_quantity(i64::from(QUANTITY_MAX)), QUANTITY_MAX);
    }

    #[test]
    fn clamp_stops_below_zero_and_above_the_household_cap() {
        assert_eq!(clamp_quantity(-1), QUANTITY_MIN);
        assert_eq!(clamp_quantity(i64::from(QUANTITY_MAX) + 1), QUANTITY_MAX);
        assert_eq!(clamp_quantity(i64::MAX), QUANTITY_MAX);
    }

    #[test]
    fn requests_outside_the_range_are_refused() {
        assert_eq!(valid_quantity(0).unwrap(), 0);
        assert_eq!(valid_quantity(12).unwrap(), 12);
        assert!(valid_quantity(-1).is_err());
        assert!(valid_quantity(QUANTITY_MAX + 1).is_err());
    }
}
