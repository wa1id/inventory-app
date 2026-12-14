//! Errors as RFC 9457 problem responses (`application/problem+json`).
//!
//! ```json
//! { "type": "/problems/forbidden", "title": "Forbidden", "status": 403,
//!   "detail": "you do not have the returns.print permission", "code": "forbidden" }
//! ```
//!
//! `code` is the stable, machine-readable part clients switch on; `detail`
//! is for people (English). A refusal the apps show in their own words also
//! carries `reason` (`returns.already_refunded`) and `params` (`{"minutes":
//! "3"}`): the apps translate the reason, never the detail. The request id
//! is in the `x-request-id` response header.

use std::collections::BTreeMap;

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use thuis_db::DbError;
use thuis_kernel::Error;
use utoipa::ToSchema;

/// Result type of handlers.
pub type ApiResult<T> = Result<T, ApiError>;

/// A kernel error on its way to the client. Handlers return it through `?`
/// from kernel, sqlx and database errors.
#[derive(Debug)]
pub struct ApiError(pub Error);

/// The problem document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Problem {
    /// URI reference identifying the problem type: `/problems/<code>`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Short, human-readable summary of the type.
    pub title: String,
    /// HTTP status code.
    pub status: u16,
    /// What went wrong this time.
    pub detail: String,
    /// Stable machine-readable code: `unauthenticated`, `forbidden`,
    /// `not_found`, `method_not_allowed`, `conflict`, `precondition_failed`,
    /// `payload_too_large`, `unsupported_media_type`, `invalid`,
    /// `precondition_required`, `unavailable`, `internal`.
    pub code: String,
    /// Why, as a stable key the apps translate (`returns.already_refunded`,
    /// `recognize.not_configured`); `null` when the detail is all there is.
    /// Each module's contract lists its reasons.
    #[serde(default)]
    pub reason: Option<String>,
    /// Values for the reason's words (`{"minutes": "3", "field":
    /// "dropped_off_on"}`), always strings; empty without a reason.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
}

impl Problem {
    /// A problem document of this module's own `type` (like
    /// `/problems/recently-printed`), with a reason.
    pub fn new(
        kind: impl Into<String>,
        title: impl Into<String>,
        status: StatusCode,
        detail: impl Into<String>,
        code: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            title: title.into(),
            status: status.as_u16(),
            detail: detail.into(),
            code: code.into(),
            reason: None,
            params: BTreeMap::new(),
        }
    }

    /// With a reason key and its values.
    #[must_use]
    pub fn with_reason(mut self, reason: &thuis_kernel::Reason) -> Self {
        self.reason = Some(reason.key.clone());
        self.params = reason.params.iter().cloned().collect();
        self
    }
}

impl ApiError {
    /// The problem document and status for this error. 5xx details are
    /// generic; the cause is logged instead.
    pub fn problem(&self) -> Problem {
        let base = self.0.base();
        let (status, code, title, detail) = match base {
            Error::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Sign-in required",
                base.to_string(),
            ),
            Error::Forbidden(d) => (StatusCode::FORBIDDEN, "forbidden", "Forbidden", d.clone()),
            Error::NotFound(_) => (
                StatusCode::NOT_FOUND,
                "not_found",
                "Not found",
                base.to_string(),
            ),
            Error::Conflict(d) => (StatusCode::CONFLICT, "conflict", "Conflict", d.clone()),
            Error::PreconditionFailed(d) => (
                StatusCode::PRECONDITION_FAILED,
                "precondition_failed",
                "Changed by someone else",
                d.clone(),
            ),
            Error::PreconditionRequired(d) => (
                StatusCode::PRECONDITION_REQUIRED,
                "precondition_required",
                "If-Match required",
                d.clone(),
            ),
            Error::Invalid(d) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid",
                "Invalid input",
                d.clone(),
            ),
            Error::PayloadTooLarge(d) => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Request body too large",
                d.clone(),
            ),
            Error::UnsupportedMediaType(d) => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                "Unsupported content type",
                d.clone(),
            ),
            Error::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "Method not allowed",
                base.to_string(),
            ),
            Error::Unavailable(d) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "Temporarily unavailable",
                d.clone(),
            ),
            Error::Database(_) | Error::Internal(_) | Error::Reasoned { .. } => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "Internal error",
                "something went wrong on the server".to_owned(),
            ),
        };
        let problem = Problem::new(
            format!("/problems/{}", code.replace('_', "-")),
            title,
            status,
            detail,
            code,
        );
        // A 5xx says nothing more than "internal"; anything else may carry
        // its reason.
        match self.0.reason_of() {
            Some(reason) if status != StatusCode::INTERNAL_SERVER_ERROR => {
                problem.with_reason(reason)
            }
            _ => problem,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let problem = self.problem();
        if problem.status >= 500 {
            tracing::error!(error = ?self.0, "request failed");
        } else {
            tracing::debug!(error = %self.0, status = problem.status, "request rejected");
        }
        let status =
            StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = (status, axum::Json(problem)).into_response();
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        if status == StatusCode::UNAUTHORIZED {
            headers.insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"thuis\""),
            );
        }
        response
    }
}

impl From<Error> for ApiError {
    fn from(err: Error) -> Self {
        Self(err)
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        Self(err.into())
    }
}

impl From<DbError> for ApiError {
    fn from(err: DbError) -> Self {
        Self(err.into())
    }
}

/// An axum rejection as a kernel error, by its status: a body over the limit
/// is 413, a missing or wrong `Content-Type` 415, anything else bad input
/// (422).
fn rejection(status: StatusCode, text: String) -> Error {
    match status {
        StatusCode::PAYLOAD_TOO_LARGE => Error::PayloadTooLarge(text),
        StatusCode::UNSUPPORTED_MEDIA_TYPE => Error::UnsupportedMediaType(text),
        _ => Error::invalid(text),
    }
}

impl From<JsonRejection> for ApiError {
    fn from(r: JsonRejection) -> Self {
        Self(rejection(r.status(), r.body_text()))
    }
}

impl From<QueryRejection> for ApiError {
    fn from(r: QueryRejection) -> Self {
        Self(rejection(r.status(), r.body_text()))
    }
}

impl From<PathRejection> for ApiError {
    fn from(r: PathRejection) -> Self {
        Self(rejection(r.status(), r.body_text()))
    }
}
