//! Shop settings per space: how many days a shop takes to refund and how
//! long a parcel may wait before it must be handed in.

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::json;
use thuis_api::extract::{IfMatch, Json, Path, Query, etag};
use thuis_api::{ApiResult, Auth, Db, Problem};
use thuis_kernel::access::Decision;
use thuis_kernel::audit::AuditEntry;
use thuis_kernel::db::{ScopedDb, ScopedTx};
use thuis_kernel::scope::SpaceScope;
use thuis_kernel::{Access, Actor, Error, Page, PageQuery, Result, authz};
use uuid::Uuid;

use crate::model::{
    ReturnsShop, ReturnsShopCreate, ReturnsShopField, ReturnsShopUpdate, ReturnsStatus,
    SpaceListQuery,
};
use crate::store::{self, SHOP};
use crate::{READ, WRITE, errors, rules};

#[derive(Debug, Clone)]
struct ShopRow {
    id: Uuid,
    space_id: Uuid,
    name: String,
    refund_days: Option<i32>,
    drop_off_days: Option<i32>,
    open_cases: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    version: i32,
}

impl ShopRow {
    fn into_shop(self) -> ReturnsShop {
        ReturnsShop {
            id: self.id,
            space_id: self.space_id,
            name: self.name,
            refund_days: self.refund_days,
            drop_off_days: self.drop_off_days,
            effective_refund_days: rules::effective_refund_days(None, self.refund_days),
            open_cases: self.open_cases,
            created_at: self.created_at,
            updated_at: self.updated_at,
            version: self.version,
        }
    }
}

async fn rows(tx: &mut ScopedTx, ids: &[Uuid]) -> Result<Vec<ShopRow>> {
    Ok(sqlx::query_as!(
        ShopRow,
        r#"
        SELECT s.id, s.space_id, s.name, s.refund_days, s.drop_off_days,
               (SELECT count(*) FROM returns.cases c
                WHERE c.space_id = s.space_id AND c.shop_id = s.id AND c.deleted_at IS NULL
                  AND c.status IN ('imported', 'printed', 'dropped_off', 'partly_refunded',
                                   'disputed')) AS "open_cases!",
               s.created_at, s.updated_at, s.version
        FROM returns.shops s
        WHERE s.id = ANY($1) AND s.deleted_at IS NULL
        ORDER BY s.id
        "#,
        ids
    )
    .fetch_all(&mut **tx)
    .await?)
}

async fn row(tx: &mut ScopedTx, id: Uuid) -> Result<ShopRow> {
    rows(tx, &[id])
        .await?
        .pop()
        .ok_or_else(|| Error::not_found("shop"))
}

fn days(value: Option<i32>, field: &str) -> Result<Option<i32>> {
    match value {
        Some(d) if !(1..=365).contains(&d) => Err(errors::days_out_of_range(field)),
        other => Ok(other),
    }
}

fn duplicate() -> Error {
    Error::conflict("A shop with this name already exists.").reason("returns.shop_exists")
}

fn audit(action: &str, space_id: Uuid, id: Uuid, decision: &Decision) -> AuditEntry {
    AuditEntry::new(action)
        .entity(SHOP, id)
        .space(space_id)
        .details(json!({ "shop_id": id, "space_id": space_id }))
        .via(decision)
}

async fn emit(tx: &mut ScopedTx, what: &str, space_id: Uuid, id: Uuid, version: i32) -> Result<()> {
    store::emit(
        tx,
        &format!("returns.shop.{what}"),
        space_id,
        SHOP,
        id,
        json!({ "id": id, "version": version }),
    )
    .await
}

/// Live shops in scope, by id (`returns.read`).
pub async fn list_shops(
    db: &ScopedDb,
    actor: &Actor,
    query: &SpaceListQuery,
) -> Result<Page<ReturnsShop>> {
    actor.require_permission(READ)?;
    let page = PageQuery {
        limit: query.limit,
        after: query.after,
    };
    let mut tx = db.begin().await?;
    let ids = sqlx::query_scalar!(
        "SELECT id FROM returns.shops \
         WHERE deleted_at IS NULL AND core.space_in_scope(space_id, $1) \
           AND ($2::uuid IS NULL OR space_id = $2) AND ($3::uuid IS NULL OR id > $3) \
         ORDER BY id LIMIT $4",
        SpaceScope::as_sql(query.scope),
        query.space_id,
        page.after,
        page.fetch_limit(),
    )
    .fetch_all(&mut *tx)
    .await?;
    let found = rows(&mut tx, &ids).await?;
    tx.commit().await?;
    let shops = found.into_iter().map(ShopRow::into_shop).collect();
    Ok(Page::from_rows(shops, &page, |s| s.id))
}

/// Adds a shop to a space (`returns.write`, editor). 409 when the space
/// has one of that name (case and accents ignored).
pub async fn create_shop(
    db: &ScopedDb,
    actor: &Actor,
    input: ReturnsShopCreate,
) -> Result<ReturnsShop> {
    let name = store::shop_name(&input.name)?;
    let refund_days = days(input.refund_days, "refund_days")?;
    let drop_off_days = days(input.drop_off_days, "drop_off_days")?;
    let mut tx = db.begin().await?;
    let decision =
        authz::require(&mut tx, actor, Some(WRITE), input.space_id, Access::Write).await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO returns.shops (space_id, name, normalized_name, refund_days, drop_off_days) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (space_id, normalized_name) WHERE deleted_at IS NULL DO NOTHING \
         RETURNING id",
        input.space_id,
        name,
        rules::normalize_shop_name(&name),
        refund_days,
        drop_off_days,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(duplicate)?;
    store::audit(
        &mut tx,
        audit("returns.shop.created", input.space_id, id, &decision),
    )
    .await?;
    emit(&mut tx, "created", input.space_id, id, 1).await?;
    let shop = row(&mut tx, id).await?.into_shop();
    tx.commit().await?;
    Ok(shop)
}

/// Changes a shop (`returns.write`, editor, `If-Match`). A new
/// `refund_days` moves the refund due day of the shop's open, dropped-off
/// cases that have no number of their own, in the same transaction.
pub async fn update_shop(
    db: &ScopedDb,
    actor: &Actor,
    id: Uuid,
    version: i32,
    input: ReturnsShopUpdate,
) -> Result<ReturnsShop> {
    let mut tx = db.begin().await?;
    let current = row(&mut tx, id).await?;
    let decision =
        authz::require(&mut tx, actor, Some(WRITE), current.space_id, Access::Write).await?;
    store::check_version(version, current.version)?;
    let name = match &input.name {
        Some(n) => store::shop_name(n)?,
        None => current.name.clone(),
    };
    let pick = |value: Option<i32>, field: ReturnsShopField, now: Option<i32>, label: &str| {
        if input.clear.contains(&field) {
            if value.is_some() {
                return Err(errors::both_set_and_cleared(label));
            }
            return Ok(None);
        }
        Ok(days(value, label)?.or(now))
    };
    let refund_days = pick(
        input.refund_days,
        ReturnsShopField::RefundDays,
        current.refund_days,
        "refund_days",
    )?;
    let drop_off_days = pick(
        input.drop_off_days,
        ReturnsShopField::DropOffDays,
        current.drop_off_days,
        "drop_off_days",
    )?;
    if name == current.name
        && refund_days == current.refund_days
        && drop_off_days == current.drop_off_days
    {
        tx.commit().await?;
        return Ok(current.into_shop());
    }
    let normalized = rules::normalize_shop_name(&name);
    let taken = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM returns.shops
               WHERE space_id = $1 AND normalized_name = $2 AND id <> $3 AND deleted_at IS NULL
           ) AS "taken!""#,
        current.space_id,
        normalized,
        id,
    )
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(duplicate());
    }
    let updated = sqlx::query_scalar!(
        "UPDATE returns.shops SET name = $3, normalized_name = $4, refund_days = $5, \
             drop_off_days = $6 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
        name,
        normalized,
        refund_days,
        drop_off_days,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(store::changed)?;
    if refund_days != current.refund_days {
        let moved = sqlx::query!(
            "UPDATE returns.cases \
             SET refund_due_on = GREATEST(requested_on + COALESCE($3::integer, 14), \
                                          dropped_off_on) \
             WHERE space_id = $1 AND shop_id = $2 AND refund_days IS NULL \
               AND dropped_off_on IS NOT NULL AND deleted_at IS NULL \
               AND status IN ('imported', 'printed', 'dropped_off', 'partly_refunded', \
                              'disputed') \
               AND refund_due_on IS DISTINCT FROM \
                   GREATEST(requested_on + COALESCE($3::integer, 14), dropped_off_on) \
             RETURNING id, version, status",
            current.space_id,
            id,
            refund_days,
        )
        .fetch_all(&mut *tx)
        .await?;
        for case in moved {
            store::emit_case(
                &mut tx,
                "updated",
                current.space_id,
                case.id,
                case.version,
                ReturnsStatus::parse(&case.status)?,
            )
            .await?;
        }
    }
    if drop_off_days != current.drop_off_days {
        // Open returns not handed in yet whose deadline came from the shop
        // (not set by a person) move with it.
        let moved = sqlx::query!(
            "UPDATE returns.cases \
             SET drop_off_by = requested_on + $3::integer \
             WHERE space_id = $1 AND shop_id = $2 AND NOT drop_off_by_set \
               AND dropped_off_on IS NULL AND deleted_at IS NULL \
               AND status IN ('imported', 'printed', 'partly_refunded', 'disputed') \
               AND drop_off_by IS DISTINCT FROM requested_on + $3::integer \
             RETURNING id, version, status",
            current.space_id,
            id,
            drop_off_days,
        )
        .fetch_all(&mut *tx)
        .await?;
        for case in moved {
            store::emit_case(
                &mut tx,
                "updated",
                current.space_id,
                case.id,
                case.version,
                ReturnsStatus::parse(&case.status)?,
            )
            .await?;
        }
    }
    store::audit(
        &mut tx,
        audit("returns.shop.updated", current.space_id, id, &decision),
    )
    .await?;
    emit(&mut tx, "updated", current.space_id, id, updated).await?;
    let shop = row(&mut tx, id).await?.into_shop();
    tx.commit().await?;
    Ok(shop)
}

/// Deletes a shop (`returns.write`, editor, `If-Match`); cases keep their
/// link and name.
pub async fn delete_shop(db: &ScopedDb, actor: &Actor, id: Uuid, version: i32) -> Result<()> {
    let mut tx = db.begin().await?;
    let current = row(&mut tx, id).await?;
    let decision =
        authz::require(&mut tx, actor, Some(WRITE), current.space_id, Access::Write).await?;
    store::check_version(version, current.version)?;
    let deleted = sqlx::query_scalar!(
        "UPDATE returns.shops SET deleted_at = now() \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(store::changed)?;
    store::audit(
        &mut tx,
        audit("returns.shop.deleted", current.space_id, id, &decision),
    )
    .await?;
    emit(&mut tx, "deleted", current.space_id, id, deleted).await?;
    tx.commit().await?;
    Ok(())
}

fn shop_response(status: StatusCode, shop: ReturnsShop) -> Response {
    let tag = etag(shop.version);
    (status, [(header::ETAG, tag)], Json(shop)).into_response()
}

/// Shops in scope, by id.
#[utoipa::path(get, path = "/shops", tag = "returns", operation_id = "returns_shop_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SpaceListQuery),
    responses(
        (status = 200, description = "A page of shops", body = Page<ReturnsShop>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn shop_list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<SpaceListQuery>,
) -> ApiResult<Json<Page<ReturnsShop>>> {
    Ok(Json(list_shops(&db, &actor, &query).await?))
}

/// Add a shop with its refund and drop-off days.
#[utoipa::path(post, path = "/shops", tag = "returns", operation_id = "returns_shop_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = ReturnsShopCreate,
    responses(
        (status = 201, description = "Added", body = ReturnsShop,
         headers(("ETag" = String, description = "The shop version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such space", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "A shop of this name exists", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks its rule", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn shop_create(
    Auth(actor): Auth,
    Db(db): Db,
    Json(input): Json<ReturnsShopCreate>,
) -> ApiResult<Response> {
    let shop = create_shop(&db, &actor, input).await?;
    Ok(shop_response(StatusCode::CREATED, shop))
}

/// Change a shop.
#[utoipa::path(patch, path = "/shops/{shop_id}", tag = "returns", operation_id = "returns_shop_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("shop_id" = Uuid, Path, description = "Shop id"),
        ("If-Match" = String, Header, description = "The shop version")),
    request_body = ReturnsShopUpdate,
    responses(
        (status = 200, description = "Changed", body = ReturnsShop,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such shop", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "A shop of this name exists", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A field breaks its rule", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn shop_update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(input): Json<ReturnsShopUpdate>,
) -> ApiResult<Response> {
    let shop = update_shop(&db, &actor, id, version, input).await?;
    Ok(shop_response(StatusCode::OK, shop))
}

/// Delete a shop (cases keep their link).
#[utoipa::path(delete, path = "/shops/{shop_id}", tag = "returns", operation_id = "returns_shop_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("shop_id" = Uuid, Path, description = "Shop id"),
        ("If-Match" = String, Header, description = "The shop version")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such shop", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn shop_delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<StatusCode> {
    delete_shop(&db, &actor, id, version).await?;
    Ok(StatusCode::NO_CONTENT)
}
