//! Saved positions (templates): a frame remembered for a label layout,
//! matched by page signature on the next import of the same layout. Saving
//! one replaces the older positions of that layout.

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::json;
use thuis_api::extract::{Json, etag};
use thuis_api::{ApiResult, Auth, Db, Problem};
use thuis_kernel::access::Decision;
use thuis_kernel::audit::AuditEntry;
use thuis_kernel::db::{ScopedDb, ScopedTx};
use thuis_kernel::scope::SpaceScope;
use thuis_kernel::{Access, Actor, Error, Page, PageQuery, Result, authz};
use thuis_render::limits::FRAME_WIDTH_PT;
use thuis_render::template::{self, MATCH_THRESHOLD, Signature};
use uuid::Uuid;

use crate::model::{ReturnsRect, ReturnsTemplate, ReturnsTemplateCreate, SpaceListQuery};
use crate::store::{self, TEMPLATE};
use crate::{READ, WRITE, errors, labels, rules};

/// The longest name of a saved position, in characters.
pub const NAME_MAX_CHARS: usize = 80;

#[derive(Debug, Clone)]
struct TemplateRow {
    id: Uuid,
    space_id: Uuid,
    name: String,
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
        SELECT t.id, t.space_id, t.name, t.signature,
               t.crop_x, t.crop_y, t.crop_width, t.crop_height, t.crop_rotation, t.use_count,
               t.last_used_at, t.created_by, t.created_at, t.updated_at, t.version
        FROM returns.templates t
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

/// A saved position's name: 1-80 characters on one line.
fn template_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > NAME_MAX_CHARS || name.contains(['\n', '\r']) {
        return Err(errors::invalid(
            "returns.name_invalid",
            "name",
            "name must be 1 to 80 characters on one line",
        )
        .param("max", NAME_MAX_CHARS));
    }
    Ok(name.to_owned())
}

/// The name of a saved position nobody named: the return's name (the first
/// line of its note, else its title), cut to 80 characters.
fn default_name(title: &str, notes: Option<&str>) -> String {
    rules::display_name(title, notes)
        .chars()
        .take(NAME_MAX_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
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

/// Saves a label's current frame as the saved position of its page's
/// layout (`returns.write`, editor). The name defaults to the return's.
/// In the same transaction every live position of the space whose page
/// signature matches this one (`template::score` at least
/// `MATCH_THRESHOLD`) is deleted, so a fresh position always wins over
/// older ones for that layout. A page without words matches nothing.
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
    let name = match wanted_name {
        Some(name) => name,
        None => {
            let case = store::case_row(&mut tx, label.case_id).await?;
            template_name(&default_name(&case.title, case.notes.as_deref()))?
        }
    };

    // The older positions of this layout.
    let live = sqlx::query!(
        "SELECT id, signature FROM returns.templates \
         WHERE space_id = $1 AND deleted_at IS NULL FOR UPDATE",
        label.space_id,
    )
    .fetch_all(&mut *tx)
    .await?;
    let older: Vec<Uuid> = live
        .into_iter()
        .filter(|t| {
            serde_json::from_value::<Signature>(t.signature.clone())
                .is_ok_and(|s| template::score(&page.signature, &s) >= MATCH_THRESHOLD)
        })
        .map(|t| t.id)
        .collect();
    if !older.is_empty() {
        let replaced = sqlx::query!(
            "UPDATE returns.templates SET deleted_at = now() \
             WHERE id = ANY($1) AND deleted_at IS NULL RETURNING id, version",
            &older,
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
             (space_id, name, signature, crop_x, crop_y, crop_width, crop_height, crop_rotation) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
        label.space_id,
        name,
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

/// Save a label's frame as the saved position of its layout (replacing
/// the older positions of that layout).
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_line_of_at_most_80_characters() {
        assert_eq!(template_name(" Zalando A4 ").unwrap(), "Zalando A4");
        for bad in ["", "  ", "two\nlines", &"x".repeat(81)] {
            let refused = template_name(bad).unwrap_err();
            assert_eq!(
                refused.reason_of().map(|r| r.key.as_str()),
                Some("returns.name_invalid"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn an_unnamed_position_takes_the_returns_name() {
        assert_eq!(default_name("Zalando", None), "Zalando");
        assert_eq!(
            default_name("Zalando", Some("\n Winter coat \nM")),
            "Winter coat"
        );
        let long = format!("{} tail", "x".repeat(79));
        // Cut to 80 characters, then trimmed: "xxx…x " loses its space.
        assert_eq!(default_name("Zalando", Some(&long)), "x".repeat(79));
    }
}
