use std::ops::Deref;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use thuis_kernel::db::ScopedDb;

use crate::{ApiError, AppState, Auth};

/// A [`ScopedDb`] for the signed-in person: every transaction it opens runs
/// with their row-level security context. Rejects with 401 like [`Auth`].
#[derive(Debug, Clone)]
pub struct Db(pub ScopedDb);

impl Deref for Db {
    type Target = ScopedDb;

    fn deref(&self) -> &ScopedDb {
        &self.0
    }
}

impl FromRequestParts<AppState> for Db {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let Auth(actor) = Auth::from_request_parts(parts, state).await?;
        Ok(Self(state.db().scoped(actor.session_context())))
    }
}
