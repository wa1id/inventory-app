//! Tags: one set per space, found by their normalised name. `/tags`, and
//! the item-tag links every item write goes through.

use std::collections::HashMap;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path, Query};
use thuis_api::{ApiResult, Auth, Db, Problem};
use thuis_kernel::db::ScopedTx;
use thuis_kernel::{Error, Page, PageQuery, Result};
use uuid::Uuid;

use crate::model::{
    InventoryTag, InventoryTagCreate, InventoryTagRef, InventoryTagUpdate, SpaceFilter,
};
use crate::support::{
    self, check_version, entity, found, require_live, require_read, require_write, with_etag,
};
use crate::text;

/// Longest tag name.
pub const NAME_MAX: usize = 40;
/// Most live tags on one item.
pub const MAX_PER_ITEM: usize = 30;

/// A tag name as typed (trimmed) and its normalised form, checked.
pub fn tag_name(raw: &str) -> Result<(String, String)> {
    let name = text::required(raw, "tag", NAME_MAX)?;
    let normalized = text::normalise(&name);
    if normalized.is_empty() || normalized.chars().count() > NAME_MAX {
        return Err(Error::invalid(format!(
            "the tag {name:?} must be 1 to {NAME_MAX} characters"
        )));
    }
    Ok((name, normalized))
}

/// Checks and de-duplicates (by normalised name) the tags of an item.
pub fn tag_names(raw: &[String]) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    for r in raw {
        let (name, normalized) = tag_name(r)?;
        if !out.iter().any(|(_, n)| *n == normalized) {
            out.push((name, normalized));
        }
    }
    if out.len() > MAX_PER_ITEM {
        return Err(Error::invalid(format!(
            "an item has at most {MAX_PER_ITEM} tags"
        )));
    }
    Ok(out)
}

/// The live tags of `space_id` with these names, made when missing.
pub async fn find_or_create(
    conn: &mut ScopedTx,
    space_id: Uuid,
    names: &[(String, String)],
) -> Result<Vec<InventoryTagRef>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let (display, normalized): (Vec<String>, Vec<String>) = names.iter().cloned().unzip();
    sqlx::query!(
        "INSERT INTO inventory.tags (space_id, name, normalized_name) \
         SELECT $1, n, nn FROM unnest($2::text[], $3::text[]) AS x(n, nn) \
         ON CONFLICT (space_id, normalized_name) WHERE deleted_at IS NULL DO NOTHING",
        space_id,
        &display,
        &normalized,
    )
    .execute(&mut **conn)
    .await?;
    let rows = sqlx::query!(
        "SELECT id, name, normalized_name FROM inventory.tags \
          WHERE space_id = $1 AND normalized_name = ANY($2) AND deleted_at IS NULL",
        space_id,
        &normalized,
    )
    .fetch_all(&mut **conn)
    .await?;
    let by_name: HashMap<String, InventoryTagRef> = rows
        .into_iter()
        .map(|r| {
            (
                r.normalized_name,
                InventoryTagRef {
                    id: r.id,
                    name: r.name,
                },
            )
        })
        .collect();
    normalized
        .iter()
        .map(|n| {
            by_name
                .get(n)
                .cloned()
                .ok_or_else(|| Error::internal("a tag vanished while it was linked"))
        })
        .collect()
}

/// Makes `tag_ids` the item's live tags: other links are soft-deleted,
/// missing ones made or revived.
pub async fn link(
    conn: &mut ScopedTx,
    space_id: Uuid,
    item_id: Uuid,
    tag_ids: &[Uuid],
) -> Result<()> {
    sqlx::query!(
        "UPDATE inventory.item_tags SET deleted_at = now() \
          WHERE space_id = $1 AND item_id = $2 AND deleted_at IS NULL \
            AND NOT (tag_id = ANY($3))",
        space_id,
        item_id,
        tag_ids,
    )
    .execute(&mut **conn)
    .await?;
    sqlx::query!(
        "INSERT INTO inventory.item_tags (space_id, item_id, tag_id) \
         SELECT $1, $2, t FROM unnest($3::uuid[]) AS t \
         ON CONFLICT (space_id, item_id, tag_id) \
         DO UPDATE SET deleted_at = NULL WHERE inventory.item_tags.deleted_at IS NOT NULL",
        space_id,
        item_id,
        tag_ids,
    )
    .execute(&mut **conn)
    .await?;
    Ok(())
}

/// Rewrites `search_doc` of these items from their name, category and live
/// tags, where it changed.
pub async fn refresh_item_docs(conn: &mut ScopedTx, item_ids: &[Uuid]) -> Result<()> {
    if item_ids.is_empty() {
        return Ok(());
    }
    let rows = sqlx::query!(
        r#"SELECT i.id, i.name, i.category, i.search_doc,
                  coalesce(array_agg(t.name ORDER BY t.normalized_name)
                           FILTER (WHERE t.id IS NOT NULL), '{}') AS "tags!: Vec<String>"
             FROM inventory.items i
             LEFT JOIN inventory.item_tags it
                    ON it.space_id = i.space_id AND it.item_id = i.id AND it.deleted_at IS NULL
             LEFT JOIN inventory.tags t
                    ON t.space_id = it.space_id AND t.id = it.tag_id AND t.deleted_at IS NULL
            WHERE i.id = ANY($1)
            GROUP BY i.id"#,
        item_ids,
    )
    .fetch_all(&mut **conn)
    .await?;
    let mut ids = Vec::new();
    let mut docs = Vec::new();
    for r in rows {
        let doc = text::item_doc(
            &r.name,
            r.category.as_deref(),
            r.tags.iter().map(String::as_str),
        );
        if doc != r.search_doc {
            ids.push(r.id);
            docs.push(doc);
        }
    }
    if !ids.is_empty() {
        sqlx::query!(
            "UPDATE inventory.items i SET search_doc = d.doc \
               FROM unnest($1::uuid[], $2::text[]) AS d(id, doc) WHERE i.id = d.id",
            &ids,
            &docs,
        )
        .execute(&mut **conn)
        .await?;
    }
    Ok(())
}

async fn tag_row(conn: &mut ScopedTx, id: Uuid) -> Result<Option<InventoryTag>> {
    let row = sqlx::query_as!(
        InventoryTag,
        "SELECT id, space_id, name, normalized_name, created_by, created_at, updated_at, \
                deleted_at, version \
           FROM inventory.tags WHERE id = $1",
        id
    )
    .fetch_optional(&mut **conn)
    .await?;
    Ok(row)
}

async fn get_tag(tx: &mut ScopedTx, id: Uuid) -> Result<InventoryTag> {
    found(tag_row(tx, id).await?, "tag")
}

async fn tagged_items(conn: &mut ScopedTx, space_id: Uuid, tag_id: Uuid) -> Result<Vec<Uuid>> {
    let ids = sqlx::query_scalar!(
        "SELECT item_id FROM inventory.item_tags \
          WHERE space_id = $1 AND tag_id = $2 AND deleted_at IS NULL",
        space_id,
        tag_id
    )
    .fetch_all(&mut **conn)
    .await?;
    Ok(ids)
}

/// Tags you can see, by id.
#[utoipa::path(get, path = "/tags", tag = "inventory", operation_id = "tag_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SpaceFilter, PageQuery),
    responses(
        (status = 200, description = "A page of tags", body = Page<InventoryTag>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.read", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(filter): Query<SpaceFilter>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<InventoryTag>>> {
    require_read(&actor)?;
    let mut tx = db.begin().await?;
    let rows = sqlx::query_as!(
        InventoryTag,
        "SELECT id, space_id, name, normalized_name, created_by, created_at, updated_at, \
                deleted_at, version \
           FROM inventory.tags \
          WHERE deleted_at IS NULL \
            AND CASE WHEN $1::uuid IS NOT NULL THEN space_id = $1 \
                     ELSE core.space_in_scope(space_id, $2) END \
            AND ($3::uuid IS NULL OR id > $3) \
          ORDER BY id LIMIT $4",
        filter.space_id,
        thuis_kernel::SpaceScope::as_sql(filter.scope),
        page.after,
        page.fetch_limit(),
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(Page::from_rows(rows, &page, |r| r.id)))
}

/// Makes a tag; when a live tag with the same normalised name exists, that
/// one comes back (200).
#[utoipa::path(post, path = "/tags", tag = "inventory", operation_id = "tag_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = InventoryTagCreate,
    responses(
        (status = 201, description = "Made", body = InventoryTag,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 200, description = "It existed already", body = InventoryTag,
         headers(("ETag" = String, description = "The row version, for If-Match"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad name", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create(
    Auth(actor): Auth,
    Db(db): Db,
    Json(body): Json<InventoryTagCreate>,
) -> ApiResult<Response> {
    let (name, normalized) = tag_name(&body.name)?;
    let mut tx = db.begin().await?;
    let decision = require_write(&mut tx, &actor, body.space_id).await?;
    let made = sqlx::query_scalar!(
        "INSERT INTO inventory.tags (space_id, name, normalized_name) VALUES ($1, $2, $3) \
         ON CONFLICT (space_id, normalized_name) WHERE deleted_at IS NULL DO NOTHING \
         RETURNING id",
        body.space_id,
        name,
        normalized,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let (status, id) = match made {
        Some(id) => (StatusCode::CREATED, id),
        None => (
            StatusCode::OK,
            sqlx::query_scalar!(
                "SELECT id FROM inventory.tags \
                  WHERE space_id = $1 AND normalized_name = $2 AND deleted_at IS NULL",
                body.space_id,
                normalized
            )
            .fetch_one(&mut *tx)
            .await?,
        ),
    };
    let tag = get_tag(&mut tx, id).await?;
    if status == StatusCode::CREATED {
        support::audit(
            &mut tx,
            "inventory.tag.created",
            (entity::TAG, id),
            tag.space_id,
            json!({}),
            &decision,
        )
        .await?;
        support::event(
            &mut tx,
            "inventory.tag.created",
            (entity::TAG, id),
            tag.space_id,
            json!({"id": id, "version": tag.version}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(with_etag(status, tag.version, tag))
}

/// Renames a tag (its items' search follows).
#[utoipa::path(patch, path = "/tags/{tag_id}", tag = "inventory", operation_id = "tag_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("tag_id" = Uuid, Path, description = "Tag id"),
        ("If-Match" = String, Header, description = "The version you edited: \"3\"")),
    request_body = InventoryTagUpdate,
    responses(
        (status = 200, description = "Renamed", body = InventoryTag,
         headers(("ETag" = String, description = "The new row version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live tag you can see", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Another tag has that name", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad name, or a bad If-Match", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match is missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(body): Json<InventoryTagUpdate>,
) -> ApiResult<Response> {
    let (name, normalized) = tag_name(&body.name)?;
    let mut tx = db.begin().await?;
    let current = get_tag(&mut tx, id).await?;
    require_live("tag", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("tag", current.version, version)?;
    let clash = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM inventory.tags
                           WHERE space_id = $1 AND normalized_name = $2 AND id <> $3
                             AND deleted_at IS NULL) AS "clash!""#,
        current.space_id,
        normalized,
        id
    )
    .fetch_one(&mut *tx)
    .await?;
    if clash {
        return Err(Error::conflict("Another tag already has this name.").into());
    }
    let updated = sqlx::query_scalar!(
        "UPDATE inventory.tags SET name = $3, normalized_name = $4 \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
        name,
        normalized,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(support::changed("tag").into());
    }
    let items = tagged_items(&mut tx, current.space_id, id).await?;
    refresh_item_docs(&mut tx, &items).await?;
    let tag = get_tag(&mut tx, id).await?;
    support::audit(
        &mut tx,
        "inventory.tag.renamed",
        (entity::TAG, id),
        tag.space_id,
        json!({"items": items.len()}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.tag.updated",
        (entity::TAG, id),
        tag.space_id,
        json!({"id": id, "version": tag.version}),
    )
    .await?;
    tx.commit().await?;
    Ok(with_etag(StatusCode::OK, tag.version, tag))
}

/// Deletes a tag and takes it off every item.
#[utoipa::path(delete, path = "/tags/{tag_id}", tag = "inventory", operation_id = "tag_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("tag_id" = Uuid, Path, description = "Tag id"),
        ("If-Match" = String, Header, description = "The version you saw: \"3\"")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No inventory.write, or you cannot change things in this space", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such live tag you can see", body = Problem, content_type = "application/problem+json"),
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
    let current = get_tag(&mut tx, id).await?;
    require_live("tag", current.deleted_at)?;
    let decision = require_write(&mut tx, &actor, current.space_id).await?;
    check_version("tag", current.version, version)?;
    let new_version = sqlx::query_scalar!(
        "UPDATE inventory.tags SET deleted_at = now() \
          WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| support::changed("tag"))?;
    let items = sqlx::query_scalar!(
        "UPDATE inventory.item_tags SET deleted_at = now() \
          WHERE space_id = $1 AND tag_id = $2 AND deleted_at IS NULL RETURNING item_id",
        current.space_id,
        id
    )
    .fetch_all(&mut *tx)
    .await?;
    refresh_item_docs(&mut tx, &items).await?;
    support::audit(
        &mut tx,
        "inventory.tag.deleted",
        (entity::TAG, id),
        current.space_id,
        json!({"items": items.len()}),
        &decision,
    )
    .await?;
    support::event(
        &mut tx,
        "inventory.tag.deleted",
        (entity::TAG, id),
        current.space_id,
        json!({"id": id, "version": new_version}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
