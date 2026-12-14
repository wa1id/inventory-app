//! Events: the transactional outbox (`core.events`) and its fan-out.
//!
//! **Owner: events workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! # Writing an event
//!
//! [`emit`] inserts the outbox row inside the caller's transaction, so the
//! change, its audit entry and its event commit together (or not at all):
//!
//! ```ignore
//! let mut tx = db.begin().await?;
//! // ... the change ...
//! events::emit(&mut tx, &NewEvent::new("returns.case.dropped_off")
//!     .in_space(case.space_id)
//!     .about("returns.case", case.id)
//!     .payload(json!({ "status": "dropped_off" }))).await?;
//! tx.commit().await?;
//! ```
//!
//! The database enforces (migrations 1004, 1300) that a person emits only as
//! themselves (`actor_id`), only into a space they may write, and that an
//! event without a space comes from the admin or the kernel, or is addressed
//! to the person emitting it. Payloads stay small (8 KiB) and never hold
//! secrets: everyone who can read the space receives them. Emit a space's
//! `deleted` event before the `UPDATE` that soft-deletes it: afterwards
//! `core.can_access` no longer grants that space.
//!
//! Every writer in the kernel goes through [`emit`]. A statement trigger
//! sends `NOTIFY thuis_events` for each insert, and the dispatcher also
//! polls every few seconds, so a row inserted another way (a migration, a
//! test fixture) is handled the same way.
//!
//! # Fan-out
//!
//! The dispatcher ([`dispatch_pending`], system context) claims undispatched
//! rows with `FOR UPDATE SKIP LOCKED` and, in one transaction,
//!
//! 1. queues one `events.deliver` job per matching module [`Subscription`]
//!    (handlers get the job queue's retries, backoff, leases and the admin's
//!    list of failures, and run at least once),
//! 2. marks the rows `dispatched_at`, and
//! 3. sends their ids on `NOTIFY thuis_sse`; after the commit every API
//!    process's [`EventHub`] loads them and passes them to open SSE streams.
//!
//! A subscription handler runs as the event's `actor_id`, re-checked with
//! [`acting::as_person`](crate::acting::as_person), or as the system identity
//! when the kernel emitted the event (`actor_id` NULL). Handlers run **at
//! least once** and in no guaranteed order: make them idempotent (look at the
//! current state before acting, use unique keys, `ON CONFLICT DO NOTHING`).
//!
//! # Who receives what over SSE
//!
//! Exactly what `core.events`' read policy shows, and [`Access::allows`]
//! mirrors it: an event with a `recipient_id` reaches only that person;
//! otherwise the admin receives everything and others receive the events of
//! spaces they can read (`core.can_access(space, false)`). An event without a
//! space and without a recipient reaches the admin only.

mod dispatch;
mod hub;
pub(crate) mod wake;

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_db::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

pub(crate) use dispatch::deliver;
pub use dispatch::dispatch_pending;
pub use hub::{Access, EventHub, EventStream, HubConfig, StreamEnd, StreamItem};

/// Permissions this area checks: none. The stream shows each person what row-
/// level security lets them read; nothing here needs a grant.
pub const PERMISSIONS: &[crate::Permission] = &[];
pub(crate) use wake::Wakeups;

use crate::boot::Boot;
use crate::config::{ConfigError, Source};
use crate::error::{Error, Result};
use crate::ids::new_id;
use crate::jobs::JobContext;
use crate::module::RegistryInfo;
use crate::permission::{is_snake_segment, is_valid_key};

/// `NOTIFY` channel of new outbox rows (trigger `core.events_wake`).
pub(crate) const CHANNEL_EVENTS: &str = "thuis_events";
/// `NOTIFY` channel the dispatcher sends dispatched event ids on.
pub(crate) const CHANNEL_SSE: &str = "thuis_sse";
/// The job kind that runs one subscription handler for one event.
pub const DELIVER_JOB: &str = "events.deliver";

/// One outbox row, as subscription handlers and open screens receive it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Event {
    /// Event id (UUIDv7, time-ordered). Also the SSE `id:`: a client resumes
    /// with `Last-Event-ID`.
    pub id: Uuid,
    /// `<module>.<entity>.<what happened>`: `returns.case.dropped_off`.
    #[serde(rename = "type")]
    pub event_type: String,
    /// The space it happened in, if any.
    pub space_id: Option<Uuid>,
    /// `<module>.<entity>` it is about: `returns.case`.
    pub entity: Option<String>,
    /// Id of that entity.
    pub entity_id: Option<Uuid>,
    /// Who caused it; `null` when the kernel did.
    pub actor_id: Option<Uuid>,
    /// Set when the event is for one person only.
    pub recipient_id: Option<Uuid>,
    /// When it was written.
    pub at: DateTime<Utc>,
    /// Small, event-specific details. Never secrets.
    #[schema(value_type = Object)]
    pub payload: serde_json::Value,
}

/// An event to write with [`emit`].
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent<'a> {
    /// `<module>.<entity>.<what happened>`.
    pub event_type: &'a str,
    /// The space it happened in. People other than the admin need one
    /// (unless the event is addressed to themselves).
    pub space_id: Option<Uuid>,
    /// `<module>.<entity>`.
    pub entity: Option<&'a str>,
    /// Id of that entity.
    pub entity_id: Option<Uuid>,
    /// Only this person receives it (set by the admin or the kernel, or to
    /// yourself).
    pub recipient_id: Option<Uuid>,
    /// Who caused it. Leave it empty in a person's transaction (it is that
    /// person); kernel code writing with a `SystemTx` after its own check
    /// names the person it acted for. Subscription handlers run as them.
    pub actor_id: Option<Uuid>,
    /// Small details (at most 8 KiB as JSON). Never secrets.
    pub payload: serde_json::Value,
}

impl<'a> NewEvent<'a> {
    /// An event of `event_type` with an empty payload.
    pub fn new(event_type: &'a str) -> Self {
        Self {
            event_type,
            space_id: None,
            entity: None,
            entity_id: None,
            recipient_id: None,
            actor_id: None,
            payload: serde_json::Value::Object(serde_json::Map::new()),
        }
    }

    /// Caused by `user_id`: for kernel code in system context that acted for
    /// a person. In a person's transaction the database requires it to be
    /// that person anyway.
    pub fn by(mut self, user_id: Uuid) -> Self {
        self.actor_id = Some(user_id);
        self
    }

    /// In `space_id`.
    pub fn in_space(mut self, space_id: Uuid) -> Self {
        self.space_id = Some(space_id);
        self
    }

    /// About `entity` (`returns.case`) `id`.
    pub fn about(mut self, entity: &'a str, id: Uuid) -> Self {
        self.entity = Some(entity);
        self.entity_id = Some(id);
        self
    }

    /// For one person only.
    pub fn for_person(mut self, user_id: Uuid) -> Self {
        self.recipient_id = Some(user_id);
        self
    }

    /// With details.
    pub fn payload(mut self, payload: serde_json::Value) -> Self {
        self.payload = payload;
        self
    }
}

/// Writes `event` to the outbox inside the caller's transaction (a
/// `ScopedTx`, or in kernel code a `SystemTx`: pass `&mut tx`) and returns
/// its id. Row-level security decides whether the acting person may emit it.
pub async fn emit(conn: &mut PgConnection, event: &NewEvent<'_>) -> Result<Uuid> {
    if !is_valid_key(event.event_type) {
        return Err(Error::internal(format!(
            "event type {:?} must look like <module>.<entity>.<what>",
            event.event_type
        )));
    }
    let id = new_id();
    // No RETURNING: the id is ours, and the row need not be readable back.
    // actor_id defaults to the acting person (NULL in system context); the
    // insert policy pins it to that person outside system context.
    sqlx::query!(
        "INSERT INTO core.events (id, type, space_id, entity, entity_id, recipient_id, payload, actor_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, coalesce($8, core.current_user_id()))",
        id,
        event.event_type,
        event.space_id,
        event.entity,
        event.entity_id,
        event.recipient_id,
        event.payload,
        event.actor_id,
    )
    .execute(conn)
    .await?;
    Ok(id)
}

/// The future a subscription handler returns.
pub type SubscriptionFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

type SubscriptionFn = dyn Fn(JobContext, Event) -> SubscriptionFuture + Send + Sync;

/// An event type a module reacts to, declared in `Module::subscriptions`.
///
/// ```ignore
/// fn subscriptions(&self) -> Vec<Subscription> {
///     vec![Subscription::new("inventory.item.deleted", |cx: JobContext, event: Event| async move {
///         let mut tx = cx.db().begin().await?; // acting as the event's actor
///         sqlx::query!("UPDATE returns.cases SET item_id = NULL WHERE item_id = $1", event.entity_id)
///             .execute(&mut *tx).await?;      // idempotent: safe to run twice
///         tx.commit().await?;
///         Ok(())
///     })]
/// }
/// ```
///
/// The handler runs as an `events.deliver` job acting as the event's actor,
/// at least once, retried with backoff up to [`Subscription::max_attempts`].
#[derive(Clone)]
#[non_exhaustive]
pub struct Subscription {
    /// The event type: exact (`returns.case.dropped_off`) or every type
    /// under a prefix (`returns.case.*`, `inventory.*`).
    pub event_type: &'static str,
    /// Unique within the module; defaults to `event_type`. It names queued
    /// deliveries, so renaming one strands deliveries already queued.
    pub name: &'static str,
    /// Attempts before a delivery is marked failed (default 10).
    pub max_attempts: u32,
    handler: Arc<SubscriptionFn>,
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subscription")
            .field("event_type", &self.event_type)
            .field("name", &self.name)
            .field("max_attempts", &self.max_attempts)
            .finish_non_exhaustive()
    }
}

impl Subscription {
    /// Calls `handler` for every event of `event_type`.
    pub fn new<F, Fut>(event_type: &'static str, handler: F) -> Self
    where
        F: Fn(JobContext, Event) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            event_type,
            name: event_type,
            max_attempts: 10,
            handler: Arc::new(move |cx, event| Box::pin(handler(cx, event))),
        }
    }

    /// Names the subscription (needed when a module subscribes to one event
    /// type twice).
    pub fn named(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }

    /// Attempts before a delivery is marked failed (1-100).
    pub fn max_attempts(mut self, attempts: u32) -> Self {
        self.max_attempts = attempts;
        self
    }

    /// Whether this subscription wants events of `event_type`.
    pub fn matches(&self, event_type: &str) -> bool {
        match self.event_type.strip_suffix(".*") {
            Some(prefix) => event_type
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('.')),
            None => self.event_type == event_type,
        }
    }

    pub(crate) fn call(&self, cx: JobContext, event: Event) -> SubscriptionFuture {
        (self.handler)(cx, event)
    }

    fn validate(&self, module: &str) -> Result<()> {
        let pattern_ok = match self.event_type.strip_suffix(".*") {
            Some(prefix) => !prefix.is_empty() && prefix.split('.').all(is_snake_segment),
            None => is_valid_key(self.event_type),
        };
        if !pattern_ok {
            return Err(Error::invalid(format!(
                "module {module}: subscription to {:?} must name an event type \
                 (returns.case.dropped_off) or a prefix (returns.case.*)",
                self.event_type
            )));
        }
        if self.name.is_empty() || self.name.contains('/') {
            return Err(Error::invalid(format!(
                "module {module}: subscription name {:?} must be non-empty, without '/'",
                self.name
            )));
        }
        if !(1..=100).contains(&self.max_attempts) {
            return Err(Error::invalid(format!(
                "module {module}: subscription {} needs 1 to 100 attempts",
                self.name
            )));
        }
        Ok(())
    }
}

/// Every module's subscriptions, by id (`<module>/<name>`).
#[derive(Debug, Clone, Default)]
pub struct Subscriptions {
    list: Arc<Vec<(String, Subscription)>>,
    by_id: Arc<HashMap<String, Subscription>>,
}

impl Subscriptions {
    /// Collects and checks the subscriptions of `modules`.
    pub fn from_registry(modules: &RegistryInfo) -> Result<Self> {
        let mut list = Vec::new();
        let mut by_id = HashMap::new();
        for module in &modules.modules {
            for sub in &module.subscriptions {
                sub.validate(module.key)?;
                let id = format!("{}/{}", module.key, sub.name);
                if by_id.insert(id.clone(), sub.clone()).is_some() {
                    return Err(Error::invalid(format!(
                        "module {}: two subscriptions are named {:?}; name one with .named()",
                        module.key, sub.name
                    )));
                }
                list.push((id, sub.clone()));
            }
        }
        Ok(Self {
            list: Arc::new(list),
            by_id: Arc::new(by_id),
        })
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Subscriptions that want `event_type`, with their ids.
    pub(crate) fn matching<'a>(
        &'a self,
        event_type: &'a str,
    ) -> impl Iterator<Item = &'a (String, Subscription)> + 'a {
        self.list.iter().filter(move |(_, s)| s.matches(event_type))
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Subscription> {
        self.by_id.get(id)
    }
}

/// Settings of this area, from the environment.
///
/// | Variable | Default | Meaning |
/// |---|---|---|
/// | `THUIS_JOB_WORKERS` | 2 | job workers in this process, 0-32 (0: this process runs no jobs) |
/// | `THUIS_SSE_MAX_STREAMS_PER_PERSON` | 5 | open event streams per person, 1-100; a new one closes their oldest |
/// | `THUIS_SSE_REFRESH_SECONDS` | 30 | how often an open stream re-reads its person's spaces, 1-30 |
///
/// Apple push has its own variables, see
/// [`ApnsConfig`](crate::notifications::ApnsConfig).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventsConfig {
    /// Job workers in this process.
    pub job_workers: usize,
    /// Open SSE streams per person.
    pub sse_max_streams_per_person: usize,
    /// How often an open stream re-reads its person's access.
    pub sse_refresh: Duration,
}

impl Default for EventsConfig {
    fn default() -> Self {
        Self {
            job_workers: 2,
            sse_max_streams_per_person: 5,
            sse_refresh: Duration::from_secs(30),
        }
    }
}

impl EventsConfig {
    /// Loads `THUIS_JOB_WORKERS`, `THUIS_SSE_MAX_STREAMS_PER_PERSON` and
    /// `THUIS_SSE_REFRESH_SECONDS`.
    pub fn load(src: &dyn Source) -> Result<Self, ConfigError> {
        let defaults = Self::default();
        let count = |n: u64, default: usize| usize::try_from(n).unwrap_or(default);
        Ok(Self {
            job_workers: number(src, "THUIS_JOB_WORKERS", 0, 32)?
                .map_or(defaults.job_workers, |n| count(n, defaults.job_workers)),
            sse_max_streams_per_person: number(src, "THUIS_SSE_MAX_STREAMS_PER_PERSON", 1, 100)?
                .map_or(defaults.sse_max_streams_per_person, |n| {
                    count(n, defaults.sse_max_streams_per_person)
                }),
            sse_refresh: number(src, "THUIS_SSE_REFRESH_SECONDS", 1, 30)?
                .map_or(defaults.sse_refresh, Duration::from_secs),
        })
    }
}

fn number(
    src: &dyn Source,
    var: &'static str,
    min: u64,
    max: u64,
) -> Result<Option<u64>, ConfigError> {
    let Some(raw) = src.get(var) else {
        return Ok(None);
    };
    let n: u64 = raw.trim().parse().map_err(|_| ConfigError::Invalid {
        var,
        reason: format!("{raw:?} is not a whole number"),
    })?;
    if !(min..=max).contains(&n) {
        return Err(ConfigError::Invalid {
            var,
            reason: format!("must be between {min} and {max}"),
        });
    }
    Ok(Some(n))
}

/// A start-up configuration problem as a kernel error (it names the variable).
pub(crate) fn config_error(err: ConfigError) -> Error {
    Error::invalid(err.to_string())
}

/// Start-up hook (see [`boot::start`](crate::boot::start)): the wake-up
/// listener, the [`EventHub`] (a service, for the SSE route) and the
/// dispatcher. Nothing here needs the database yet: every worker connects
/// lazily and retries.
pub(crate) async fn start(boot: &mut Boot<'_>) -> Result<()> {
    let config = EventsConfig::load(boot.env).map_err(config_error)?;
    let subscriptions = Subscriptions::from_registry(boot.modules)?;
    let cancel = boot.tasks.cancellation();
    let wakeups = Wakeups::default();
    let (hub, pump) = EventHub::new(
        boot.db.clone(),
        HubConfig {
            max_streams_per_person: config.sse_max_streams_per_person,
            refresh: config.sse_refresh,
            ..HubConfig::default()
        },
        cancel.clone(),
    );
    boot.tasks.spawn("events.hub", pump);
    // Listen, and open the pool's connections, while start-up is awaited (a
    // database that is not there yet is retried in the background): the
    // loops below then reuse connections instead of signing in at random
    // moments (see `Database::warm_up`).
    let first = tokio::time::timeout(Duration::from_secs(2), boot.db.listen(&wake::CHANNELS))
        .await
        .ok()
        .and_then(std::result::Result::ok);
    if first.is_some() {
        match tokio::time::timeout(Duration::from_secs(5), boot.db.warm_up()).await {
            Ok(Ok(open)) => tracing::debug!(open, "database connections ready"),
            Ok(Err(err)) => tracing::warn!(error = %err, "cannot open database connections yet"),
            Err(_) => tracing::warn!("opening database connections takes long; going on"),
        }
    }
    boot.tasks.spawn(
        "events.listener",
        wake::listen(
            boot.db.clone(),
            wakeups.clone(),
            hub.clone(),
            cancel.clone(),
            first,
        ),
    );
    boot.tasks.spawn(
        "events.dispatcher",
        dispatch::run(
            boot.db.clone(),
            subscriptions.clone(),
            wakeups.clone(),
            cancel,
        ),
    );
    boot.services.insert(hub);
    boot.services.insert(wakeups);
    boot.services.insert(subscriptions);
    boot.services.insert(config);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(event_type: &'static str) -> Subscription {
        Subscription::new(event_type, |_cx, _event| async { Ok(()) })
    }

    #[test]
    fn subscriptions_match_exact_types_and_prefixes() {
        assert!(sub("returns.case.dropped_off").matches("returns.case.dropped_off"));
        assert!(!sub("returns.case.dropped_off").matches("returns.case.refunded"));
        assert!(sub("returns.case.*").matches("returns.case.refunded"));
        assert!(sub("returns.*").matches("returns.case.refunded"));
        assert!(!sub("returns.case.*").matches("returns.cases.refunded"));
        assert!(!sub("returns.case.*").matches("returns.case"));
    }

    #[test]
    fn subscriptions_are_checked() {
        assert!(sub("returns.case.*").validate("x").is_ok());
        assert!(sub("returns.*").validate("x").is_ok());
        assert!(sub("returns.case").validate("x").is_ok());
        assert!(sub("Returns.case").validate("x").is_err());
        assert!(sub("returns").validate("x").is_err());
        assert!(sub("*").validate("x").is_err());
        assert!(sub(".*").validate("x").is_err());
        assert!(sub("returns.case").named("a/b").validate("x").is_err());
        assert!(sub("returns.case").max_attempts(0).validate("x").is_err());
    }

    #[test]
    fn config_has_defaults_and_bounds() {
        let none = |_: &str| None::<String>;
        assert_eq!(EventsConfig::load(&none).unwrap(), EventsConfig::default());
        let bad = |name: &str| (name == "THUIS_JOB_WORKERS").then(|| "99".to_owned());
        assert!(EventsConfig::load(&bad).is_err());
        let words = |name: &str| (name == "THUIS_SSE_REFRESH_SECONDS").then(|| "soon".to_owned());
        assert!(EventsConfig::load(&words).is_err());
        let set = |name: &str| match name {
            "THUIS_JOB_WORKERS" => Some("0".to_owned()),
            "THUIS_SSE_REFRESH_SECONDS" => Some("2".to_owned()),
            _ => None,
        };
        let config = EventsConfig::load(&set).unwrap();
        assert_eq!(config.job_workers, 0);
        assert_eq!(config.sse_refresh, Duration::from_secs(2));
    }
}
