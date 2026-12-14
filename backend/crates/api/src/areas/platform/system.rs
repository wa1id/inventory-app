//! `/api/v1/system`: health checks for the admin, and thuis-backup's reports.

use axum::body::Bytes;
use axum::extract::State;
use http::StatusCode;
use thuis_kernel::Error;
use thuis_kernel::status::backup::{self, BackupReport};
use thuis_kernel::status::{self, SystemStatus};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::extract::Json;
use crate::{AgentAuth, ApiResult, AppState, Auth, Db, Problem};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_status))
        .routes(routes!(backup_report))
}

/// Every health check (backups, storage, file clean-up) and the overall
/// state: the worst of them. Only the admin can read it.
#[utoipa::path(get, path = "/system/status", tag = "platform", operation_id = "platform_system_status",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "The checks", body = SystemStatus),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn get_status(Auth(actor): Auth, Db(db): Db) -> ApiResult<Json<SystemStatus>> {
    let mut tx = db.begin().await?;
    let status = status::read(&mut tx, &actor).await?;
    tx.commit().await?;
    Ok(Json(status))
}

/// thuis-backup reports one run. Called as
/// `http://thuis-api:8080/api/v1/system/backup-reports` with an agent token
/// that has the `system.backup_report` scope
/// (`thuis admin agent-token --name backup --scope system.backup_report`).
#[utoipa::path(post, path = "/system/backup-reports", tag = "platform",
    operation_id = "platform_system_backup_report",
    extensions(("x-thuis-audience" = json!("agent"))),
    security(("bearer" = [])),
    request_body = BackupReport,
    responses(
        (status = 204, description = "Recorded"),
        (status = 401, description = "No valid token", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an agent token with system.backup_report", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "A bad report", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn backup_report(
    State(state): State<AppState>,
    AgentAuth(agent): AgentAuth,
    body: Bytes,
) -> ApiResult<StatusCode> {
    // The scope is checked before the body is looked at.
    agent.require_permission(status::BACKUP_REPORT)?;
    let report: BackupReport = serde_json::from_slice(&body)
        .map_err(|e| Error::invalid(format!("not a backup report: {e}")))?;
    backup::ingest(&state.db().system(), &report, state.clock().now()).await?;
    Ok(StatusCode::NO_CONTENT)
}
