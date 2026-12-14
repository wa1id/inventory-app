//! Thuis HTTP API.
//!
//! * [`router`] assembles the axum router: health checks, `/api/v1/me`, each
//!   kernel area's routes ([`areas`]), every registered module under
//!   `/api/v1/<key>`, the OpenAPI document at `/api/openapi.json`, and the
//!   admin web console under `/admin` ([`console`]).
//! * [`AppState`] is the shared state; it keeps the pool to itself.
//! * [`extract`] has the extractors handlers use: [`Auth`] (the signed-in
//!   person), [`Db`] (a `ScopedDb` for them), [`AgentAuth`] (the print agent,
//!   thuis-backup), and problem-JSON versions of `Json`, `Query`, `Path`.
//! * [`ApiError`] turns kernel errors into RFC 9457 problem responses.

pub mod areas;
pub mod console;
mod error;
pub mod extract;
mod middleware;
pub mod openapi;
mod router;
pub mod routes;
mod state;

pub use error::{ApiError, ApiResult, Problem};
pub use extract::{AgentAuth, Auth, Db};
pub use router::{api_routes, openapi_document, router};
pub use state::{AppState, AppStateParts};
