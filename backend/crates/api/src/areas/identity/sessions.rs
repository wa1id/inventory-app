//! `/api/v1/sessions`: a person's signed-in devices, signing one out, and
//! the app's push token.

use axum::http::StatusCode;
use serde::Deserialize;
use thuis_kernel::identity::session::{self, ApnsEnvironment, Revoked, SessionInfo};
use thuis_kernel::page::{Page, PageQuery};
use thuis_kernel::{Error, SessionKind};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::extract::{Json, Path, Query};
use crate::openapi::tags;
use crate::{ApiResult, AppState, Auth, Db, Problem};

/// `GET /api/v1/sessions`.
#[derive(Debug, Clone, Copy, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SessionsQuery {
    /// Whose sessions (admin only for someone else); default: your own.
    pub user_id: Option<Uuid>,
    /// Page size, 1-200 (default 50).
    pub limit: Option<u32>,
    /// Return sessions after this id (the previous page's `next_after`).
    pub after: Option<Uuid>,
}

/// Signed-in devices: your own, or (admin) a person's. Only active ones;
/// the session this request came with has `current: true`.
#[utoipa::path(get, path = "/sessions", tag = tags::IDENTITY,
    operation_id = "identity_sessions_list",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SessionsQuery),
    responses(
        (status = 200, description = "Active sessions, oldest first", body = Page<SessionInfo>),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Someone else's sessions, and you are not the admin", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn list(
    Auth(actor): Auth,
    Db(db): Db,
    Query(q): Query<SessionsQuery>,
) -> ApiResult<Json<Page<SessionInfo>>> {
    let user_id = q.user_id.unwrap_or_else(|| actor.user_id());
    if user_id != actor.user_id() {
        actor.require_admin()?;
    }
    let page = PageQuery {
        limit: q.limit,
        after: q.after,
    };
    let mut tx = db.begin().await?;
    let rows = session::list(
        &mut tx,
        user_id,
        actor.session_id(),
        page.after,
        page.fetch_limit(),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Page::from_rows(rows, &page, |s| s.id)))
}

/// Sign a device out: your own session, or (admin) anyone's. Signing out
/// the session this request came with is allowed (prefer `POST
/// /api/v1/auth/logout`, which also removes the cookie). Revoking twice is
/// fine. Recorded in the audit log.
#[utoipa::path(delete, path = "/sessions/{id}", tag = tags::IDENTITY,
    operation_id = "identity_sessions_revoke",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Session id")),
    responses(
        (status = 204, description = "Signed out"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Cookie request without the CSRF token", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such session (or not yours)", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn revoke(Auth(actor): Auth, Db(db): Db, Path(id): Path<Uuid>) -> ApiResult<StatusCode> {
    let mut tx = db.begin().await?;
    let outcome = session::revoke(&mut tx, actor.user_id(), id).await?;
    tx.commit().await?;
    match outcome {
        Revoked::Now { .. } | Revoked::Already => Ok(StatusCode::NO_CONTENT),
        Revoked::NotFound => Err(Error::not_found("session").into()),
    }
}

/// `PUT /api/v1/sessions/current/push`.
#[derive(Debug, Deserialize, ToSchema)]
pub struct PushRequest {
    /// The APNs device token (hex), or `null` to stop pushes to this
    /// device.
    pub apns_token: Option<String>,
    /// `production` (TestFlight, App Store; the default) or `sandbox`
    /// (Xcode builds).
    pub environment: Option<ApnsEnvironment>,
}

/// Register this iPhone or iPad for push notifications (app sessions only).
/// A token registered by another session moves here (the device changed
/// hands); signing out stops the pushes.
#[utoipa::path(put, path = "/sessions/current/push", tag = tags::IDENTITY,
    operation_id = "identity_sessions_push_put",
    security(("bearer" = [])),
    request_body = PushRequest,
    responses(
        (status = 204, description = "Saved"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Not an Apple device token, or not an app session", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn put_push(
    axum::extract::State(state): axum::extract::State<AppState>,
    Auth(actor): Auth,
    Json(body): Json<PushRequest>,
) -> ApiResult<StatusCode> {
    if actor.session_kind() != SessionKind::App {
        return Err(
            Error::invalid("only the iPhone and iPad app receive push notifications").into(),
        );
    }
    let push = body.apns_token.as_deref().map(|token| {
        (
            token,
            body.environment.unwrap_or(ApnsEnvironment::Production),
        )
    });
    // The actor's own session only; the system context lets the token move
    // away from another person's old session on the same device.
    let mut tx = state.db().system().begin().await?;
    session::set_push_token(&mut tx, actor.session_id(), push).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
