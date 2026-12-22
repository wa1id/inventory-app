//! `/api/v1/auth/browser-sign-in` (the admin's app): what a scanned console
//! QR code is asking for, and approving it. The page's side is
//! `console/sign_in.rs`; the kernel's `identity::browser_sign_in` has the
//! whole picture.

use axum::extract::State;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::service;
use crate::extract::Json;
use crate::openapi::tags;
use crate::{ApiResult, AppState, Auth, Db, Problem};

/// The code of a console sign-in QR code.
#[derive(Debug, Deserialize, ToSchema)]
pub struct BrowserSignInCode {
    /// The last part of the scanned `https://<origin>/sign-in/<code>`.
    pub code: String,
}

/// A browser that asks to be signed in.
#[derive(Debug, Serialize, ToSchema)]
pub struct BrowserSignIn {
    /// "Chrome on Mac": show it before approving.
    pub browser: String,
    /// When the code stops working (5 minutes after the page made it).
    pub expires_at: DateTime<Utc>,
}

/// Which browser a scanned console QR code is for (the admin's app). Show
/// it and ask before approving. Changes nothing.
#[utoipa::path(post, path = "/auth/browser-sign-in/look", tag = tags::IDENTITY,
    operation_id = "identity_browser_sign_in_look",
    security(("bearer" = [])),
    request_body = BrowserSignInCode,
    responses(
        (status = 200, description = "The browser that asks", body = BrowserSignIn),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or not an app session", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown, approved or expired code (`identity.browser_sign_in_gone`)", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn look(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Json(body): Json<BrowserSignInCode>,
) -> ApiResult<Json<BrowserSignIn>> {
    let asking = service(&state)?.look_at_browser_sign_in(&actor, &body.code)?;
    Ok(Json(BrowserSignIn {
        browser: asking.browser,
        expires_at: asking.expires_at,
    }))
}

/// Sign that browser in to the console as the admin who approves (from
/// their app). Works once per code.
#[utoipa::path(post, path = "/auth/browser-sign-in/approve", tag = tags::IDENTITY,
    operation_id = "identity_browser_sign_in_approve",
    security(("bearer" = [])),
    request_body = BrowserSignInCode,
    responses(
        (status = 204, description = "Approved: the page opens the console within seconds"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not the admin, or not an app session", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "Unknown, approved or expired code (`identity.browser_sign_in_gone`)", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn approve(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    Json(body): Json<BrowserSignInCode>,
) -> ApiResult<StatusCode> {
    service(&state)?
        .approve_browser_sign_in(&db, &actor, &body.code)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
