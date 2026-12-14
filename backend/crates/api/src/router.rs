use axum::Router;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use thuis_kernel::{Error, ModuleRegistry};
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

use crate::openapi::ApiDoc;
use crate::{ApiError, AppState, areas, console, middleware, routes};

/// Every documented route: health checks and the sign-in browser routes at
/// the root, everything else under `/api/v1` (kernel areas, then each
/// module under `/api/v1/<key>`).
///
/// Axum panics at start-up if two areas register the same path, so a clash
/// shows up in the first test run.
pub fn api_routes(modules: &ModuleRegistry<AppState>) -> OpenApiRouter<AppState> {
    let v1 = OpenApiRouter::new()
        .merge(routes::me::routes())
        .merge(areas::identity::routes())
        .merge(areas::authz::routes())
        .merge(areas::events::routes())
        .merge(areas::platform::routes())
        .merge(areas::printing::routes())
        .merge(modules.routes());
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(routes::health::routes())
        // Sign-in pages and redirects (/auth/login, /auth/callback,
        // /invite/{code}, /auth/link/{code}) live at the root.
        .merge(areas::identity::browser_routes())
        .nest("/api/v1", v1)
}

/// The OpenAPI document (`thuis openapi` prints it for the Swift generator).
/// Check it with [`openapi::duplicate_operation_ids`](crate::openapi::duplicate_operation_ids).
pub fn openapi_document(modules: &ModuleRegistry<AppState>) -> utoipa::openapi::OpenApi {
    api_routes(modules).into_openapi()
}

/// The complete application: routes, `/api/openapi.json`, problem-JSON 404s,
/// and the middleware stack.
pub fn router(state: AppState) -> Router {
    let (router, openapi) = api_routes(state.modules()).split_for_parts();
    let document = openapi.to_json().unwrap_or_else(|err| {
        tracing::error!(error = %err, "could not serialise the OpenAPI document");
        "{}".to_owned()
    });
    let router = router
        .route(
            "/api/openapi.json",
            get(move || {
                let document = document.clone();
                async move {
                    (
                        [(
                            header::CONTENT_TYPE,
                            HeaderValue::from_static("application/json"),
                        )],
                        document,
                    )
                }
            }),
        )
        // After every API route: it replaces axum's default 405 on the
        // method routers registered so far. The console comes after it and
        // brings its own (an HTML page behind its gate and headers).
        .method_not_allowed_fallback(method_not_allowed)
        .merge(console::router(&state))
        .fallback(not_found);
    middleware::apply(router).with_state(state)
}

async fn not_found() -> Response {
    ApiError(Error::not_found("route")).into_response()
}

async fn method_not_allowed() -> Response {
    ApiError(Error::MethodNotAllowed).into_response()
}
