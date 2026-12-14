//! Templates: a saved frame for a label layout ("Zalando A4"), matched by
//! page signature on the next import of the same layout.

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
use thuis_render::limits::FRAME_WIDTH_PT;
use thuis_render::template::Signature;
use uuid::Uuid;

use crate::model::{
    ReturnsRect, ReturnsShopRef, ReturnsTemplate, ReturnsTemplateCreate, ReturnsTemplateField,
    ReturnsTemplateUpdate, SpaceListQuery,
};
use crate::store::{self, TEMPLATE};
use crate::{READ, WRITE, cases, errors, labels};

#[derive(Debug, Clone)]
struct TemplateRow {
    id: Uuid,
    space_id: Uuid,
    name: String,
    shop_id: Option<Uuid>,
    shop_name: Option<String>,
    signature: serde_json::Value,
    crop_x: f64,
    crop_y: f64,
    crop_width: f64,
    crop_height: f64,
    crop_rotation: i16,
    use_count: i32,
    last_used_at: Option<DateTime<Utc>>,
    created_by: Uuid,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    version: i32,
}

impl TemplateRow {
    fn into_template(self) -> ReturnsTemplate {
        let signature: Option<Signature> = serde_json::from_value(self.signature).ok();
        let (page_width, page_height) = signature.map_or((0.0, 0.0), |s| {
            (f64::from(s.width_pt), f64::from(s.height_pt))
        });
        let short = self.crop_width.min(self.crop_height);
        ReturnsTemplate {
            id: self.id,
            space_id: self.space_id,
            name: self.name,
            shop: match (self.shop_id, self.shop_name) {
                (Some(id), Some(name)) => Some(ReturnsShopRef { id, name }),
                _ => None,
            },
            page_width,
            page_height,
            rect: ReturnsRect {
                x: self.crop_x,
                y: self.crop_y,
                width: self.crop_width,
                height: self.crop_height,
            },
            rotation: u16::try_from(self.crop_rotation).unwrap_or_default(),
            scale_percent: if short > 0.0 {
                FRAME_WIDTH_PT / short * 100.0
            } else {
                0.0
            },
            use_count: self.use_count,
            last_used_at: self.last_used_at,
            created_by: self.created_by,
            created_at: self.created_at,
            updated_at: self.updated_at,
            version: self.version,
        }
    }
}

async fn rows(tx: &mut ScopedTx, ids: &[Uuid]) -> Result<Vec<TemplateRow>> {
    Ok(sqlx::query_as!(
        TemplateRow,
        r#"
        SELECT t.id, t.space_id, t.name, t.shop_id, s.name AS "shop_name?", t.signature,
               t.crop_x, t.crop_y, t.crop_width, t.crop_height, t.crop_rotation, t.use_count,
               t.last_used_at, t.created_by, t.created_at, t.updated_at, t.version
        FROM returns.templates t
        LEFT JOIN returns.shops s ON s.space_id = t.space_id AND s.id = t.shop_id
        WHERE t.id = ANY($1) AND t.deleted_at IS NULL
        ORDER BY t.id
        "#,
        ids
    )
    .fetch_all(&mut **tx)
    .await?)
}

async fn row(tx: &mut ScopedTx, id: Uuid) -> Result<TemplateRow> {
    rows(tx, &[id])
        .await?
        .pop()
        .ok_or_else(|| Error::not_found("template"))
}

async fn authorized(
    tx: &mut ScopedTx,
    actor: &Actor,
    id: Uuid,
    permission: &str,
    access: Access,
) -> Result<(TemplateRow, Decision)> {
    let row = row(tx, id).await?;
    let decision = authz::require(tx, actor, Some(permission), row.space_id, access).await?;
    Ok((row, decision))
}

fn template_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(errors::invalid(
            "returns.name_invalid",
            "name",
            "name must be 1 to 80 characters",
        )
        .param("max", 80));
    }
    Ok(name.to_owned())
}

fn audit(action: &str, space_id: Uuid, id: Uuid, decision: &Decision) -> AuditEntry {
    AuditEntry::new(action)
        .entity(TEMPLATE, id)
        .space(space_id)
        .details(json!({ "template_id": id, "space_id": space_id }))
        .via(decision)
}

async fn emit(tx: &mut ScopedTx, what: &str, space_id: Uuid, id: Uuid, version: i32) -> Result<()> {
    store::emit(
        tx,
        &format!("returns.template.{what}"),
        space_id,
        TEMPLATE,
        id,
        json!({ "id": id, "version": version }),
    )
    .await
}

/// Live templates in scope, by id (`returns.read`).
pub async fn list_templates(
    db: &ScopedDb,
    actor: &Actor,
    query: &SpaceListQuery,
) -> Result<Page<ReturnsTemplate>> {
    actor.require_permission(READ)?;
    let page = PageQuery {
        limit: query.limit,
        after: query.after,
    };
    let mut tx = db.begin().await?;
    let ids = sqlx::query_scalar!(
        "SELECT id FROM returns.templates \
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
    let templates = found.into_iter().map(TemplateRow::into_template).collect();
    Ok(Page::from_rows(templates, &page, |t| t.id))
}

/// Saves a label's current frame as a template of its page's layout
/// (`returns.write`, editor). The shop defaults to the case's, the name to
/// the shop's (else the case's title). With `replace_shop_positions` the
/// shop's other templates for a page of the same size go in the same
/// transaction ("Remember for Zalando": the next Zalando label opens here).
pub async fn create_template(
    db: &ScopedDb,
    actor: &Actor,
    input: ReturnsTemplateCreate,
) -> Result<ReturnsTemplate> {
    let wanted_name = input.name.as_deref().map(template_name).transpose()?;
    let mut tx = db.begin().await?;
    let (label, decision) =
        labels::authorized(&mut tx, actor, input.label_id, WRITE, Access::Write).await?;
    let crop = label.crop()?;
    let page = label.page(crop.page_index())?;
    let signature = serde_json::to_value(&page.signature)
        .map_err(|e| Error::internal(format!("template signature: {e}")))?;
    let case = store::case_row(&mut tx, label.case_id).await?;
    let (shop_id, shop_name) = match cases::trimmed(input.shop_name) {
        Some(shop) => {
            let shop =
                store::find_or_create_shop(&mut tx, label.space_id, &shop, decision.via_admin())
                    .await?;
            (Some(shop.id), Some(shop.name))
        }
        None => (case.shop_id, case.shop_name.clone()),
    };
    if input.replace_shop_positions && shop_id.is_none() {
        return Err(errors::invalid(
            "returns.template_needs_shop",
            "shop_name",
            "replace_shop_positions needs a shop: name one or set the return's shop",
        ));
    }
    let name = match wanted_name {
        Some(name) => name,
        None => template_name(
            &shop_name
                .unwrap_or_else(|| case.title.clone())
                .chars()
                .take(80)
                .collect::<String>(),
        )?,
    };
    if input.replace_shop_positions
        && let Some(shop_id) = shop_id
    {
        let replaced = sqlx::query!(
            "UPDATE returns.templates SET deleted_at = now() \
             WHERE space_id = $1 AND shop_id = $2 AND deleted_at IS NULL \
               AND abs((signature->>'width_pt')::float8 - $3) <= 0.5 \
               AND abs((signature->>'height_pt')::float8 - $4) <= 0.5 \
             RETURNING id, version",
            label.space_id,
            shop_id,
            f64::from(page.signature.width_pt),
            f64::from(page.signature.height_pt),
        )
        .fetch_all(&mut *tx)
        .await?;
        for old in replaced {
            store::audit(
                &mut tx,
                audit(
                    "returns.template.deleted",
                    label.space_id,
                    old.id,
                    &decision,
                ),
            )
            .await?;
            emit(&mut tx, "deleted", label.space_id, old.id, old.version).await?;
        }
    }
    let rect = crop.rect();
    let id = sqlx::query_scalar!(
        "INSERT INTO returns.templates \
             (space_id, name, shop_id, signature, crop_x, crop_y, crop_width, crop_height, \
              crop_rotation) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
        label.space_id,
        name,
        shop_id,
        signature,
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        i16::try_from(crop.rotation().degrees()).unwrap_or_default(),
    )
    .fetch_one(&mut *tx)
    .await?;
    store::audit(
        &mut tx,
        audit("returns.template.created", label.space_id, id, &decision),
    )
    .await?;
    emit(&mut tx, "created", label.space_id, id, 1).await?;
    let template = row(&mut tx, id).await?.into_template();
    tx.commit().await?;
    Ok(template)
}

/// Renames a template or changes its shop (`returns.write`, editor,
/// `If-Match`).
pub async fn update_template(
    db: &ScopedDb,
    actor: &Actor,
    id: Uuid,
    version: i32,
    input: ReturnsTemplateUpdate,
) -> Result<ReturnsTemplate> {
    let mut tx = db.begin().await?;
    let (current, decision) = authorized(&mut tx, actor, id, WRITE, Access::Write).await?;
    store::check_version(version, current.version)?;
    let name = match &input.name {
        Some(n) => template_name(n)?,
        None => current.name.clone(),
    };
    let clear_shop = input.clear.contains(&ReturnsTemplateField::Shop);
    let shop_id = match (input.shop_name.as_deref(), clear_shop) {
        (Some(_), true) => return Err(errors::both_set_and_cleared("shop")),
        (_, true) => None,
        (Some(raw), false) => match cases::trimmed(Some(raw.to_owned())) {
            Some(shop) => Some(
                store::find_or_create_shop(&mut tx, current.space_id, &shop, decision.via_admin())
                    .await?
                    .id,
            ),
            None => None,
        },
        (None, false) => current.shop_id,
    };
    if name == current.name && shop_id == current.shop_id {
        tx.commit().await?;
        return Ok(current.into_template());
    }
    let updated = sqlx::query_scalar!(
        "UPDATE returns.templates SET name = $3, shop_id = $4 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
        name,
        shop_id,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(store::changed)?;
    store::audit(
        &mut tx,
        audit("returns.template.updated", current.space_id, id, &decision),
    )
    .await?;
    emit(&mut tx, "updated", current.space_id, id, updated).await?;
    let template = row(&mut tx, id).await?.into_template();
    tx.commit().await?;
    Ok(template)
}

/// Deletes a template (`returns.write`, editor, `If-Match`). Labels made
/// with it keep their frame.
pub async fn delete_template(db: &ScopedDb, actor: &Actor, id: Uuid, version: i32) -> Result<()> {
    let mut tx = db.begin().await?;
    let (current, decision) = authorized(&mut tx, actor, id, WRITE, Access::Write).await?;
    store::check_version(version, current.version)?;
    let deleted = sqlx::query_scalar!(
        "UPDATE returns.templates SET deleted_at = now() \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING version",
        id,
        version,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(store::changed)?;
    store::audit(
        &mut tx,
        audit("returns.template.deleted", current.space_id, id, &decision),
    )
    .await?;
    emit(&mut tx, "deleted", current.space_id, id, deleted).await?;
    tx.commit().await?;
    Ok(())
}

fn template_response(status: StatusCode, template: ReturnsTemplate) -> Response {
    let tag = etag(template.version);
    (status, [(header::ETAG, tag)], Json(template)).into_response()
}

/// Saved frames in scope, by id.
#[utoipa::path(get, path = "/templates", tag = "returns", operation_id = "returns_template_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SpaceListQuery),
    responses(
        (status = 200, description = "A page of templates", body = Page<ReturnsTemplate>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.read", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn template_list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(query): Query<SpaceListQuery>,
) -> ApiResult<Json<Page<ReturnsTemplate>>> {
    Ok(Json(list_templates(&db, &actor, &query).await?))
}

/// Save a label's frame for its layout.
#[utoipa::path(post, path = "/templates", tag = "returns", operation_id = "returns_template_create",
    security(("bearer" = []), ("session_cookie" = [])),
    request_body = ReturnsTemplateCreate,
    responses(
        (status = 201, description = "Saved", body = ReturnsTemplate,
         headers(("ETag" = String, description = "The template version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such label", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad name", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn template_create(
    Auth(actor): Auth,
    Db(db): Db,
    Json(input): Json<ReturnsTemplateCreate>,
) -> ApiResult<Response> {
    let template = create_template(&db, &actor, input).await?;
    Ok(template_response(StatusCode::CREATED, template))
}

/// Rename a template or change its shop.
#[utoipa::path(patch, path = "/templates/{template_id}", tag = "returns", operation_id = "returns_template_update",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("template_id" = Uuid, Path, description = "Template id"),
        ("If-Match" = String, Header, description = "The template version")),
    request_body = ReturnsTemplateUpdate,
    responses(
        (status = 200, description = "Changed", body = ReturnsTemplate,
         headers(("ETag" = String, description = "The new version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such template", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad name", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn template_update(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
    Json(input): Json<ReturnsTemplateUpdate>,
) -> ApiResult<Response> {
    let template = update_template(&db, &actor, id, version, input).await?;
    Ok(template_response(StatusCode::OK, template))
}

/// Delete a template.
#[utoipa::path(delete, path = "/templates/{template_id}", tag = "returns", operation_id = "returns_template_delete",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("template_id" = Uuid, Path, description = "Template id"),
        ("If-Match" = String, Header, description = "The template version")),
    responses(
        (status = 204, description = "Deleted"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No returns.write, or not an editor", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such template", body = Problem, content_type = "application/problem+json"),
        (status = 412, description = "Changed by someone else", body = Problem, content_type = "application/problem+json"),
        (status = 428, description = "If-Match missing", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn template_delete(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
    IfMatch(version): IfMatch,
) -> ApiResult<StatusCode> {
    delete_template(&db, &actor, id, version).await?;
    Ok(StatusCode::NO_CONTENT)
}
