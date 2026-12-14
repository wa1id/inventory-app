//! `GET /healthz` (the process is up) and `GET /readyz` (the database answers
//! and every migration this binary expects is applied).

use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::extract::Json;

/// Routes at the root (not under `/api/v1`).
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(healthz))
        .routes(routes!(readyz))
}

/// Liveness.
#[derive(Debug, Serialize, ToSchema)]
pub struct Health {
    /// Always `ok`.
    pub status: String,
    /// Binary version.
    pub version: String,
}

/// Liveness: answers without touching the database.
#[utoipa::path(get, path = "/healthz", tag = "system", operation_id = "system_health_get",
    extensions(("x-thuis-audience" = json!("probe"))),
    responses((status = 200, description = "The process is up", body = Health)))]
pub async fn healthz() -> Json<Health> {
    Json(Health {
        status: "ok".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    })
}

/// Readiness details.
#[derive(Debug, Serialize, ToSchema)]
pub struct Readiness {
    /// `ready` or `not_ready`.
    pub status: String,
    /// The database answered.
    pub database: bool,
    /// Expected migrations not applied yet.
    pub pending_migrations: Vec<i64>,
    /// Migrations recorded as failed.
    pub failed_migrations: Vec<i64>,
    /// Migrations a newer version applied that this binary does not know
    /// (an older binary on a newer database: roll back by restoring the
    /// pre-upgrade dump instead).
    pub newer_migrations: Vec<i64>,
}

/// Readiness: database reachable, migrations applied, and no newer version
/// has run on the database.
#[utoipa::path(get, path = "/readyz", tag = "system", operation_id = "system_readiness_get",
    extensions(("x-thuis-audience" = json!("probe"))),
    responses(
        (status = 200, description = "Ready to serve", body = Readiness),
        (status = 503, description = "Not ready", body = Readiness),
    ))]
pub async fn readyz(State(state): State<AppState>) -> (StatusCode, Json<Readiness>) {
    let check = async {
        state.db().ping().await?;
        state.db().migration_status(state.migrations()).await
    };
    let readiness = match tokio::time::timeout(Duration::from_secs(3), check).await {
        Ok(Ok(status)) => Readiness {
            status: if status.is_current() {
                "ready"
            } else {
                "not_ready"
            }
            .into(),
            database: true,
            pending_migrations: status.pending,
            failed_migrations: status.failed,
            newer_migrations: status.newer,
        },
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "readiness check failed");
            not_ready()
        }
        Err(_) => {
            tracing::warn!("readiness check timed out");
            not_ready()
        }
    };
    let code = if readiness.status == "ready" {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (code, Json(readiness))
}

fn not_ready() -> Readiness {
    Readiness {
        status: "not_ready".into(),
        database: false,
        pending_migrations: Vec::new(),
        failed_migrations: Vec::new(),
        newer_migrations: Vec::new(),
    }
}
