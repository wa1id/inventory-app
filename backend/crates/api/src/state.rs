use std::fmt;
use std::sync::Arc;

use thuis_db::Database;
use thuis_db::migrate::MigrationPlan;
use thuis_kernel::services::Services;
use thuis_kernel::{Config, ModuleRegistry, SharedClock};

/// Shared state of every request. Cheap to clone.
///
/// Module code gets the configuration, the clock, the registry and the
/// services, but not the pool: database access goes through the
/// [`Db`](crate::Db) extractor, which always applies the caller's
/// row-level security context. The configuration holds no database URLs
/// (`DbConfig` stays in the binary).
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    config: Config,
    db: Database,
    clock: SharedClock,
    modules: Arc<ModuleRegistry<AppState>>,
    services: Services,
    migrations: MigrationPlan,
}

/// Everything [`AppState::new`] needs (built by `thuis serve` and the testkit).
pub struct AppStateParts {
    /// Configuration (no database URLs).
    pub config: Config,
    /// The `thuis_app` pool.
    pub db: Database,
    /// Time.
    pub clock: SharedClock,
    /// Registered modules.
    pub modules: Arc<ModuleRegistry<AppState>>,
    /// Services the kernel areas registered at start-up.
    pub services: Services,
    /// The migrations this binary expects (for `/readyz`).
    pub migrations: MigrationPlan,
}

impl fmt::Debug for AppStateParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppStateParts")
            .field("modules", &self.modules)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for AppState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppState")
            .field("modules", &self.inner.modules)
            .field("services", &self.inner.services)
            .finish_non_exhaustive()
    }
}

impl AppState {
    /// Builds the state.
    pub fn new(parts: AppStateParts) -> Self {
        Self {
            inner: Arc::new(Inner {
                config: parts.config,
                db: parts.db,
                clock: parts.clock,
                modules: parts.modules,
                services: parts.services,
                migrations: parts.migrations,
            }),
        }
    }

    /// Configuration.
    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    /// Time (use instead of `Utc::now()` so tests can move it).
    pub fn clock(&self) -> &SharedClock {
        &self.inner.clock
    }

    /// Registered modules.
    pub fn modules(&self) -> &ModuleRegistry<AppState> {
        &self.inner.modules
    }

    /// Services registered by the kernel areas at start-up.
    pub fn services(&self) -> &Services {
        &self.inner.services
    }

    /// The pool. Crate-private: kernel-area routes in this crate may create a
    /// `SystemDb`; module code cannot reach it.
    pub(crate) fn db(&self) -> &Database {
        &self.inner.db
    }

    /// The migrations this binary expects.
    pub(crate) fn migrations(&self) -> &MigrationPlan {
        &self.inner.migrations
    }
}
