use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

use crate::listen::Listener;
use crate::role::{self, RoleCheck};
use crate::scoped::{ScopedDb, SessionContext};
use crate::system::SystemDb;
use crate::{DbError, migrate};

/// Pool settings for [`Database::connect`].
#[derive(Debug, Clone)]
pub struct PoolSettings {
    /// Upper bound of open connections.
    pub max_connections: u32,
    /// How long a request waits for a free connection before failing.
    pub acquire_timeout: Duration,
    /// Shown in `pg_stat_activity`.
    pub application_name: &'static str,
    /// Check every new connection with [`role::check`] and refuse it when the
    /// login could bypass row-level security (superuser, `BYPASSRLS`, owner).
    /// On for `thuis serve`; off for tools that log in as the owner on purpose
    /// (`thuis verify`).
    pub require_app_role: bool,
}

impl Default for PoolSettings {
    fn default() -> Self {
        Self {
            max_connections: 10,
            acquire_timeout: Duration::from_secs(5),
            application_name: "thuis-api",
            require_app_role: true,
        }
    }
}

/// The API's connection pool, logged in as `thuis_app`.
///
/// Kernel-internal: hand out [`ScopedDb`]s (to request handlers, through the
/// API extractor) and [`SystemDb`]s (to kernel code), never the pool itself.
#[derive(Clone)]
pub struct Database {
    pool: PgPool,
}

impl fmt::Debug for Database {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Database")
            .field("size", &self.pool.size())
            .finish_non_exhaustive()
    }
}

impl Database {
    /// Connects and checks one connection.
    pub async fn connect(url: &str, settings: &PoolSettings) -> Result<Self, DbError> {
        let options = PgConnectOptions::from_str(url)?.application_name(settings.application_name);
        let pool = pool_options(settings).connect_with(options).await?;
        Ok(Self { pool })
    }

    /// Creates the pool without connecting; connections open on first use.
    /// The server uses this so it starts (and `/readyz` reports) while the
    /// database is still coming up.
    pub fn connect_lazy(url: &str, settings: &PoolSettings) -> Result<Self, DbError> {
        let options = PgConnectOptions::from_str(url)?.application_name(settings.application_name);
        Ok(Self {
            pool: pool_options(settings).connect_lazy_with(options),
        })
    }

    /// Wraps an existing pool (tests). The pool must log in as `thuis_app`
    /// for row-level security to mean anything.
    pub fn from_pool(pool: PgPool) -> Self {
        Self { pool }
    }

    /// A handle that runs every transaction as `ctx` (row-level security on).
    pub fn scoped(&self, ctx: SessionContext) -> ScopedDb {
        ScopedDb::new(self.pool.clone(), ctx)
    }

    /// A handle for kernel-internal work without a person (`app.system = on`).
    pub fn system(&self) -> SystemDb {
        SystemDb::new(self.pool.clone())
    }

    /// A connection that `LISTEN`s on `channels`, for wake-ups from
    /// `NOTIFY` triggers. It keeps one pool connection while it lives.
    pub async fn listen(&self, channels: &[&str]) -> Result<Listener, DbError> {
        Listener::new(&self.pool, channels).await
    }

    /// Opens connections up to the pool's maximum now, during start-up,
    /// instead of one by one later. Background loops then never sign in to
    /// Postgres at an arbitrary moment: a sign-in still in progress holds up
    /// every `DROP DATABASE` on the server, which matters for test databases.
    /// Returns how many connections are open.
    pub async fn warm_up(&self) -> Result<u32, DbError> {
        let missing = self
            .pool
            .options()
            .get_max_connections()
            .saturating_sub(self.pool.size());
        let mut held = Vec::new();
        for _ in 0..missing {
            held.push(self.pool.acquire().await?);
        }
        drop(held);
        Ok(self.pool.size())
    }

    /// What Postgres says about the role this pool logs in as (see
    /// [`role::check`]).
    pub async fn check_role(&self) -> Result<RoleCheck, DbError> {
        let mut conn = self.pool.acquire().await?;
        role::check(&mut conn).await
    }

    /// Cheapest possible round trip, for readiness checks.
    pub async fn ping(&self) -> Result<(), DbError> {
        sqlx::query_scalar!(r#"SELECT 1 AS "one!""#)
            .fetch_one(&self.pool)
            .await?;
        Ok(())
    }

    /// Which of the plan's migrations are applied, pending or failed.
    pub async fn migration_status(
        &self,
        plan: &migrate::MigrationPlan,
    ) -> Result<migrate::MigrationStatus, DbError> {
        let mut conn = self.pool.acquire().await?;
        migrate::status(&mut conn, plan).await
    }

    /// Closes all connections (graceful shutdown).
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

fn pool_options(settings: &PoolSettings) -> PgPoolOptions {
    let options = PgPoolOptions::new()
        .max_connections(settings.max_connections)
        .acquire_timeout(settings.acquire_timeout)
        // Connections are recycled regularly so a role or setting change on
        // the server side is picked up without a restart.
        .max_lifetime(Duration::from_secs(30 * 60));
    if !settings.require_app_role {
        return options;
    }
    options.after_connect(|conn, _meta| {
        Box::pin(async move {
            let check = role::check(conn).await.map_err(|err| match err {
                DbError::Sqlx(e) => e,
                other => sqlx::Error::Configuration(other.into()),
            })?;
            if check.is_ok() {
                Ok(())
            } else {
                tracing::error!(%check, "refusing a database connection");
                Err(sqlx::Error::Configuration(check.to_string().into()))
            }
        })
    })
}
