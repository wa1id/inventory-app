//! `?scope=mine|shared|all` on list endpoints.
//!
//! In SQL: `WHERE core.space_in_scope(t.space_id, $1)` with
//! [`SpaceScope::as_sql`] as `$1` (`NULL` when absent = mine + shared).

use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// Which spaces a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpaceScope {
    /// Only the caller's personal space.
    Mine,
    /// Shared spaces (the admin: all shared spaces).
    Shared,
    /// Everything the caller may see (the admin: everyone's).
    All,
}

impl SpaceScope {
    /// The value for `core.space_in_scope(space, scope)`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mine => "mine",
            Self::Shared => "shared",
            Self::All => "all",
        }
    }

    /// Bind parameter for `core.space_in_scope`: `None` means the default
    /// (personal space + shared spaces).
    pub fn as_sql(scope: Option<Self>) -> Option<&'static str> {
        scope.map(Self::as_str)
    }
}

/// Query parameters for list endpoints. Use as `Query<ScopeQuery>`, or copy
/// the field into the endpoint's own query struct.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ScopeQuery {
    /// `mine`, `shared` or `all`; absent = your personal space and the shared ones.
    pub scope: Option<SpaceScope>,
}
