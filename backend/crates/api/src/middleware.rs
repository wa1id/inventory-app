//! The middleware stack every request passes, outermost first:
//!
//! 1. mark `Authorization` / `Cookie` as sensitive (never logged);
//! 2. give the request an `x-request-id` (kept if the client sent one);
//! 3. one tracing span per request (`method`, `path`, `request_id`) and a
//!    log line per response;
//! 4. copy `x-request-id` onto the response;
//! 5. turn a panic into a 500 problem response.
//!
//! Never put secrets in URLs: paths are logged (the one-time codes of
//! `/invite/<code>` and `/auth/link/<code>` are masked, see
//! [`loggable_path`](crate::extract::loggable_path)).

use std::any::Any;

use axum::Router;
use axum::body::Body;
use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::{HeaderName, Request};
use axum::response::{IntoResponse, Response};
use thuis_kernel::Error;
use tower::ServiceBuilder;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::sensitive_headers::SetSensitiveRequestHeadersLayer;
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::{Level, Span};

use crate::ApiError;

/// The request-id header.
pub const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

/// Wraps `router` in the stack described above.
pub fn apply<S>(router: Router<S>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    router.layer(
        ServiceBuilder::new()
            .layer(SetSensitiveRequestHeadersLayer::new([
                AUTHORIZATION,
                COOKIE,
            ]))
            .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
            .layer(
                TraceLayer::new_for_http()
                    .make_span_with(make_span)
                    .on_response(DefaultOnResponse::new().level(Level::INFO)),
            )
            .layer(PropagateRequestIdLayer::new(REQUEST_ID))
            .layer(CatchPanicLayer::custom(panic_response)),
    )
}

fn make_span(request: &Request<Body>) -> Span {
    let request_id = request
        .headers()
        .get(&REQUEST_ID)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-");
    tracing::info_span!(
        "http",
        method = %request.method(),
        path = %crate::extract::loggable_path(request.uri().path()),
        request_id,
    )
}

fn panic_response(_panic: Box<dyn Any + Send + 'static>) -> Response {
    ApiError(Error::internal("handler panicked")).into_response()
}
