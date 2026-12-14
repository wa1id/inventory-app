//! Cluster-level setup for development and test databases: the two roles and
//! their passwords. Production does the same from the Postgres init scripts in
//! `deploy/postgres/initdb/`; this module runs the very same `01-roles.sql`.
//!
//! Every function here needs a superuser connection.

use sqlx::{Connection, PgConnection};

use crate::DbError;

/// `deploy/postgres/initdb/01-roles.sql`: creates `thuis_owner` and
/// `thuis_app` if missing and enforces their attributes. Idempotent.
pub const ROLES_SQL: &str = include_str!("../../../deploy/postgres/initdb/01-roles.sql");

/// The two database roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Owns every object; migrations run as this role.
    Owner,
    /// The API's login; owns nothing, row-level security always applies.
    App,
}

impl Role {
    /// The Postgres role name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "thuis_owner",
            Self::App => "thuis_app",
        }
    }
}

/// Creates the roles if missing (runs [`ROLES_SQL`]).
pub async fn ensure_roles(conn: &mut PgConnection) -> Result<(), DbError> {
    sqlx::raw_sql(ROLES_SQL).execute(conn).await?;
    Ok(())
}

/// Gives `role` LOGIN and sets its password. The password travels as a bound
/// parameter and is quoted by Postgres (`format('%L')`), never spliced into SQL.
pub async fn set_login_password(
    conn: &mut PgConnection,
    role: Role,
    password: &str,
) -> Result<(), DbError> {
    let mut tx = conn.begin().await?;
    sqlx::query!(
        "SELECT set_config('thuis.bootstrap_password', $1, true) AS password_set",
        password
    )
    .fetch_one(&mut *tx)
    .await?;
    let statement = match role {
        Role::Owner => {
            "DO $$ BEGIN EXECUTE format('ALTER ROLE thuis_owner WITH LOGIN PASSWORD %L', \
             current_setting('thuis.bootstrap_password')); END $$"
        }
        Role::App => {
            "DO $$ BEGIN EXECUTE format('ALTER ROLE thuis_app WITH LOGIN PASSWORD %L', \
             current_setting('thuis.bootstrap_password')); END $$"
        }
    };
    sqlx::raw_sql(statement).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
