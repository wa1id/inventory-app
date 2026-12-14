//! Extractors for handlers.
//!
//! ```ignore
//! async fn list(Auth(actor): Auth, Db(db): Db, Query(q): Query<ScopeQuery>) -> ApiResult<Json<Vec<Place>>> {
//!     let mut tx = db.begin().await?;
//!     // ... query!(...).fetch_all(&mut *tx).await? — row-level security applies
//!     tx.commit().await?;
//! }
//! ```

mod auth;
mod db;
mod input;
mod precondition;

pub use auth::{
    AgentAuth, Auth, Credential, CredentialSource, CsrfForm, HOST_COOKIE_PREFIX,
    LOCAL_SESSION_COOKIE, SESSION_COOKIE, Transport, clear_session_cookie, cookie, credential,
    host_cookie, loggable_path, secure_cookies, session_cookie, session_cookie_name, set_cookie,
};
pub use db::Db;
pub use input::{Json, Path, Query};
pub use precondition::{IfMatch, etag};
