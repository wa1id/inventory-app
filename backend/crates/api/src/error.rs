//! Errors as RFC 9457 problem responses (`application/problem+json`).
//!
//! ```json
//! { "type": "/problems/forbidden", "title": "Forbidden", "status": 403,
//!   "detail": "you do not have the returns.print permission", "code": "forbidden" }
//! ```
//!
//! `code` is the stable, machine-readable part clients switch on; `detail`
//! is for people. The request id is in the `x-request-id` response header.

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
}

impl ApiError {
    /// The problem document and status for this error. 5xx details are
    /// generic; the cause is logged instead.
    pub fn problem(&self) -> Problem {
        let (status, code, title, detail) = match &self.0 {
            Error::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "Sign-in required",
                self.0.to_string(),
            ),
            Error::Forbidden(d) => (StatusCode::FORBIDDEN, "forbidden", "Forbidden", d.clone()),
            Error::NotFound(_) => (
                StatusCode::NOT_FOUND,
                "not_found",
                "Not found",
                self.0.to_string(),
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
                self.0.to_string(),
            ),
            Error::Unavailable(d) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "Temporarily unavailable",
                d.clone(),
            ),
            Error::Database(_) | Error::Internal(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "Internal error",
                "something went wrong on the server".to_owned(),
            ),
        };
        Problem {
            kind: format!("/problems/{}", code.replace('_', "-")),
            title: title.to_owned(),
            status: status.as_u16(),
            detail,
            code: code.to_owned(),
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
