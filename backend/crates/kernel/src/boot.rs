//! Start-up and background work.
//!
//! `thuis serve` (and the testkit's `TestApp`) call [`start`] once, after
//! migrations and before serving. It runs each area's `start` hook in a fixed
//! order; a hook may check its settings, prepare state, register services and
//! spawn background workers. Each area edits only its own hook.

use std::future::Future;
use std::time::Duration;

use thuis_db::Database;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::clock::SharedClock;
use crate::config::Source;
use crate::error::Result;
use crate::module::RegistryInfo;
use crate::services::ServicesBuilder;
use crate::{
    audit, authz, events, files, identity, jobs, links, notifications, printing, settings, status,
};

/// What an area's start hook gets.
pub struct Boot<'a> {
    /// Environment, for area-specific settings (`XConfig::load(boot.env)`).
    pub env: &'a dyn Source,
    /// The kernel's configuration.
    pub config: &'a crate::Config,
    /// The pool: create `SystemDb`s for kernel work. Never hand it to modules.
    pub db: &'a Database,
    /// Time.
    pub clock: &'a SharedClock,
    /// Registered modules (permissions, jobs, subscriptions).
    pub modules: &'a RegistryInfo,
    /// Services request handlers can read (`AppState::services()`).
    pub services: &'a mut ServicesBuilder,
    /// Long-running workers, stopped on shutdown.
    pub tasks: &'a mut BackgroundTasks,
}

impl std::fmt::Debug for Boot<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Boot")
            .field("modules", &self.modules)
            .field("services", &self.services)
            .finish_non_exhaustive()
    }
}

/// Runs every area's start hook, in dependency order.
pub async fn start(boot: &mut Boot<'_>) -> Result<()> {
    // Foundations first: who people are and what they may do.
    identity::start(boot).await?;
    authz::start(boot).await?;
    // Platform services other areas build on.
    audit::start(boot).await?;
    files::start(boot).await?;
    links::start(boot).await?;
    settings::start(boot).await?;
    status::start(boot).await?;
    // Asynchronous machinery last: it may dispatch to everything above.
    events::start(boot).await?;
    jobs::start(boot).await?;
    notifications::start(boot).await?;
    // Printing: the agent hub and the job sweep.
    printing::start(boot).await?;
    Ok(())
}

/// Background workers (job runner, event dispatcher). Each gets a
/// [`CancellationToken`] to watch; [`BackgroundTasks::shutdown`] cancels and
/// waits for them.
#[derive(Debug)]
pub struct BackgroundTasks {
    set: JoinSet<()>,
    cancel: CancellationToken,
}

impl Default for BackgroundTasks {
    fn default() -> Self {
        Self::new()
    }
}

impl BackgroundTasks {
    /// No tasks yet.
    pub fn new() -> Self {
        Self {
            set: JoinSet::new(),
            cancel: CancellationToken::new(),
        }
    }

    /// The token a worker selects on to stop.
    pub fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Number of running workers.
    pub fn len(&self) -> usize {
        self.set.len()
    }

    /// Whether no worker runs.
    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    /// Spawns a worker. It should return soon after the token is cancelled.
    pub fn spawn<F>(&mut self, name: &'static str, task: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        tracing::info!(task = name, "background task started");
        self.set.spawn(async move {
            task.await;
            tracing::info!(task = name, "background task stopped");
        });
    }

    /// Cancels every worker and waits up to `grace` before aborting them.
    pub async fn shutdown(mut self, grace: Duration) {
        self.cancel.cancel();
        let drained = tokio::time::timeout(grace, async {
            while let Some(result) = self.set.join_next().await {
                if let Err(err) = result {
                    tracing::warn!(error = %err, "background task failed");
                }
            }
        })
        .await;
        if drained.is_err() {
            tracing::warn!(remaining = self.set.len(), "aborting background tasks");
            self.set.abort_all();
        }
    }
}

impl Drop for BackgroundTasks {
    fn drop(&mut self) {
        // Dropping without shutdown (tests): stop the workers too.
        self.cancel.cancel();
    }
}
