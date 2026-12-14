//! `GET /api/v1/audit`: the audit log, for the admin.

use thuis_kernel::audit::{self, AuditFilter, AuditRecord};
use thuis_kernel::{Page, PageQuery};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::extract::{Json, Query};
use crate::{ApiResult, AppState, Auth, Db, Problem};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list))
}

/// Who changed what, newest first. Only the admin can read it.
#[utoipa::path(get, path = "/audit", tag = "platform", operation_id = "platform_audit_list",
    extensions(("x-thuis-audience" = json!("console"))),
    security(("bearer" = []), ("session_cookie" = [])),
    params(AuditFilter, PageQuery),
    responses(
        (status = 200, description = "A page of entries, newest first; pass next_after as after for older ones", body = Page<AuditRecord>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad filter", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(filter): Query<AuditFilter>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<AuditRecord>>> {
    let mut tx = db.begin().await?;
    let entries = audit::list(&mut tx, &actor, &filter, &page).await?;
    tx.commit().await?;
    Ok(Json(entries))
}
