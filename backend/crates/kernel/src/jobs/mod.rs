//! Jobs: durable background work in `core.jobs`.
//!
//! **Owner: events workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! # Queueing a job
//!
//! [`enqueue`] inserts the row inside the caller's transaction (it runs only
//! if the change commits):
//!
//! ```ignore
//! jobs::enqueue(&mut tx, &NewJob::new("returns.print_label")
//!     .in_space(case.space_id)
//!     .payload(json!({ "case_id": case.id }))
//!     .unique_key(&format!("label:{}", case.id))).await?;
//! ```
//!
//! The database enforces (migrations 1004, 1300) that a person queues only as
//! themselves (`created_by`), only fresh rows, only into a space they may
//! write; a job without a space gets a `unique_key` only from the admin or
//! the kernel. A `unique_key` is unique per space among queued and running
//! jobs: a second [`enqueue`] with the same key is [`Enqueued::Duplicate`].
//!
//! # Running jobs
//!
//! Workers (`THUIS_JOB_WORKERS`, default 2 per process) claim due jobs of the
//! kinds this process knows with `FOR UPDATE SKIP LOCKED` and a lease
//! (`locked_until`, renewed by a heartbeat while the handler runs), so
//! several processes never run one job at once and a crashed worker's job is
//! queued again when its lease expires. A handler runs as the person who
//! queued the job, re-checked now ([`acting::as_person`](crate::acting::as_person)),
//! or as the system identity for scheduled jobs and kernel work
//! ([`acting::system`](crate::acting::system)); it gets a
//! [`JobContext`] with a `ScopedDb` for that person. Never trust the row's
//! space or payload beyond what that person may do now.
//!
//! A handler that returns an error is retried with exponential backoff and
//! jitter (10 s, 20 s, 40 s ... at most 1 h) until `max_attempts`, then the
//! job is `failed` and shows up in the admin's `GET /api/v1/jobs?status=failed`.
//! Errors that cannot get better by retrying ([`Error::Invalid`],
//! [`Error::Forbidden`], [`Error::NotFound`], ...) fail the job at once.
//! Jobs run **at least once**: make handlers idempotent.
//!
//! # Schedules
//!
//! A [`JobSpec`] with [`JobSpec::schedule`] (5-field cron in
//! Europe/Brussels: `"0 9 * * *"` is 09:00 Brussels time, winter and
//! summer) is materialised as one row per occurrence; a unique index on
//! `(schedule, scheduled_for)` means several processes never run an
//! occurrence twice. See [`schedule`] for DST rules.

mod admin;
mod purge;
mod runner;
pub mod schedule;

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use thuis_db::{PgConnection, ScopedDb};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub use admin::{JobFilter, JobStatus, JobView, cancel_any, get_job, list_jobs, retry_job};
pub use purge::{PurgeReport, PurgedTable, purge_soft_deleted};
pub use runner::{RunOutcome, Worker, backoff, materialize_schedules, requeue_expired};
pub use schedule::{BRUSSELS, Cron, CronError};

/// Permissions this area checks: none. People queue and cancel jobs in spaces
/// they may write; the job screens (`/api/v1/jobs`) are the admin's.
pub const PERMISSIONS: &[crate::Permission] = &[];

use crate::acting::SYSTEM_USER_ID;
use crate::boot::Boot;
use crate::clock::SharedClock;
use crate::error::{Error, Result};
use crate::events::{self, Subscriptions, Wakeups};
use crate::ids::new_id;
use crate::permission::is_valid_key;
use crate::services::ServicesBuilder;

/// `NOTIFY` channel: a job became queued (trigger `core.jobs_wake`).
pub(crate) const CHANNEL_JOBS: &str = "thuis_jobs";
/// The daily soft-delete purge (03:30 Brussels).
pub const PURGE_JOB: &str = "system.purge";
/// How long soft-deleted rows, dispatched events and finished jobs are kept.
pub const RETENTION: Duration = Duration::from_secs(30 * 24 * 3600);

/// The future a job handler returns.
pub type JobFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

type JobFn = dyn Fn(JobContext) -> JobFuture + Send + Sync;

/// A kind of background work, declared in `Module::jobs` (or by a kernel
/// area with [`register_kernel_job`]).
///
/// ```ignore
/// fn jobs(&self) -> Vec<JobSpec> {
///     vec![
///         // Queued by requests with jobs::enqueue.
///         JobSpec::new("returns.print_label", |cx: JobContext| async move {
///             let input: PrintLabel = cx.payload()?;     // Error::Invalid: fails at once
///             let mut tx = cx.db().begin().await?;       // as the person who queued it
///             // ... idempotent work ...
///             tx.commit().await?;
///             Ok(())
///         }),
///         // Every day at 04:10 Brussels time, as the system identity.
///         JobSpec::new("inventory.prune_departures", prune_departures).schedule("10 4 * * *"),
///     ]
/// }
/// ```
#[derive(Clone)]
#[non_exhaustive]
pub struct JobSpec {
    /// `<module>.<job>`: `inventory.prune_departures`.
    pub kind: &'static str,
    /// Cron (5 fields, Europe/Brussels) for recurring jobs.
    pub schedule: Option<&'static str>,
    /// Attempts of each scheduled occurrence (default 5). Queued jobs carry
    /// their own ([`NewJob::max_attempts`]).
    pub max_attempts: u32,
    /// Longest one attempt may run (default 10 minutes); then it is
    /// cancelled and counts as failed.
    pub timeout: Duration,
    /// How late a missed occurrence still runs, after downtime (default 6 h).
    /// Only the latest missed occurrence runs.
    pub catch_up: Duration,
    handler: Arc<JobFn>,
}

impl fmt::Debug for JobSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobSpec")
            .field("kind", &self.kind)
            .field("schedule", &self.schedule)
            .field("max_attempts", &self.max_attempts)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl JobSpec {
    /// Jobs of `kind` run `handler`.
    pub fn new<F, Fut>(kind: &'static str, handler: F) -> Self
    where
        F: Fn(JobContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self {
            kind,
            schedule: None,
            max_attempts: 5,
            timeout: Duration::from_secs(600),
            catch_up: Duration::from_secs(6 * 3600),
            handler: Arc::new(move |cx| Box::pin(handler(cx))),
        }
    }

    /// Also runs on this cron schedule (Europe/Brussels), as the system
    /// identity: `"0 9 * * *"`, `"30 3 * * *"`, `"@hourly"`.
    pub fn schedule(mut self, cron: &'static str) -> Self {
        self.schedule = Some(cron);
        self
    }

    /// Attempts of each scheduled occurrence (1-100).
    pub fn max_attempts(mut self, attempts: u32) -> Self {
        self.max_attempts = attempts;
        self
    }

    /// Longest one attempt may run.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// How late a missed occurrence still runs.
    pub fn catch_up(mut self, window: Duration) -> Self {
        self.catch_up = window;
        self
    }

    pub(crate) fn call(&self, cx: JobContext) -> JobFuture {
        (self.handler)(cx)
    }

    fn validate(&self) -> Result<Option<Cron>> {
        if !is_valid_key(self.kind) {
            return Err(Error::invalid(format!(
                "job kind {:?} must look like <module>.<job>",
                self.kind
            )));
        }
        if !(1..=100).contains(&self.max_attempts) {
            return Err(Error::invalid(format!(
                "job {}: max_attempts must be 1 to 100",
                self.kind
            )));
        }
        if self.timeout.is_zero() {
            return Err(Error::invalid(format!(
                "job {}: timeout must be positive",
                self.kind
            )));
        }
        self.schedule
            .map(|cron| {
                cron.parse::<Cron>().map_err(|e| {
                    Error::invalid(format!("job {}: schedule {cron:?}: {e}", self.kind))
                })
            })
            .transpose()
    }
}

/// What a job handler gets.
#[derive(Clone)]
pub struct JobContext {
    pub(crate) id: Uuid,
    pub(crate) kind: String,
    pub(crate) space_id: Option<Uuid>,
    pub(crate) attempt: u32,
    pub(crate) max_attempts: u32,
    pub(crate) scheduled_for: Option<DateTime<Utc>>,
    pub(crate) payload: serde_json::Value,
    pub(crate) db: ScopedDb,
    pub(crate) clock: SharedClock,
    pub(crate) cancel: CancellationToken,
}

impl fmt::Debug for JobContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobContext")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("attempt", &self.attempt)
            .finish_non_exhaustive()
    }
}

impl JobContext {
    /// The job's id.
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Its kind.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The space it was queued in. Row-level security still decides what
    /// the handler may touch there.
    pub fn space_id(&self) -> Option<Uuid> {
        self.space_id
    }

    /// This attempt, from 1.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// Attempts it gets.
    pub fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    /// Whether a failure now fails the job for good.
    pub fn is_last_attempt(&self) -> bool {
        self.attempt >= self.max_attempts
    }

    /// For a scheduled job: the occurrence (09:00 Brussels of which day).
    pub fn scheduled_for(&self) -> Option<DateTime<Utc>> {
        self.scheduled_for
    }

    /// The payload as `T`; a payload that does not fit is
    /// [`Error::Invalid`], which fails the job without retrying.
    pub fn payload<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_value(self.payload.clone())
            .map_err(|e| Error::invalid(format!("job {} payload: {e}", self.kind)))
    }

    /// The raw payload.
    pub fn raw_payload(&self) -> &serde_json::Value {
        &self.payload
    }

    /// The database, acting as the person who queued the job (or the system
    /// identity).
    pub fn db(&self) -> &ScopedDb {
        &self.db
    }

    /// Who the job acts as.
    pub fn acting_as(&self) -> Uuid {
        self.db.user_id()
    }

    /// The application clock (due dates, "tomorrow").
    pub fn now(&self) -> DateTime<Utc> {
        self.clock.now()
    }

    /// Whether the job should stop (cancelled by someone, timed out, lease
    /// lost, or shutdown). Long handlers check this between steps.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Resolves when the job should stop.
    pub async fn cancelled(&self) {
        self.cancel.cancelled().await;
    }
}

/// A job to queue with [`enqueue`].
#[derive(Debug, Clone, PartialEq)]
pub struct NewJob<'a> {
    /// `<module>.<job>`; a kind no process knows stays queued.
    pub kind: &'a str,
    /// Input for the handler (at most 64 KiB as JSON). Never secrets.
    pub payload: serde_json::Value,
    /// The space it concerns.
    pub space_id: Option<Uuid>,
    /// Not before (default: now).
    pub run_at: Option<DateTime<Utc>>,
    /// Dedupe key, unique per space among queued and running jobs.
    pub unique_key: Option<&'a str>,
    /// Attempts (default 5, at most 100).
    pub max_attempts: Option<u32>,
    /// Kernel code only (system context): queue on behalf of this person
    /// (the job then runs as them).
    pub on_behalf_of: Option<Uuid>,
}

impl<'a> NewJob<'a> {
    /// A job of `kind` with an empty payload, due now.
    pub fn new(kind: &'a str) -> Self {
        Self {
            kind,
            payload: serde_json::Value::Object(serde_json::Map::new()),
            space_id: None,
            run_at: None,
            unique_key: None,
            max_attempts: None,
            on_behalf_of: None,
        }
    }

    /// With input.
    pub fn payload(mut self, payload: serde_json::Value) -> Self {
        self.payload = payload;
        self
    }

    /// In a space.
    pub fn in_space(mut self, space_id: Uuid) -> Self {
        self.space_id = Some(space_id);
        self
    }

    /// Not before `at`.
    pub fn run_at(mut self, at: DateTime<Utc>) -> Self {
        self.run_at = Some(at);
        self
    }

    /// Deduplicated by `key` (per space) while one is queued or running.
    pub fn unique_key(mut self, key: &'a str) -> Self {
        self.unique_key = Some(key);
        self
    }

    /// Attempts before it fails for good.
    pub fn max_attempts(mut self, attempts: u32) -> Self {
        self.max_attempts = Some(attempts);
        self
    }

    /// Kernel code: on behalf of `user_id`.
    pub fn on_behalf_of(mut self, user_id: Uuid) -> Self {
        self.on_behalf_of = Some(user_id);
        self
    }
}

/// What [`enqueue`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    /// Queued with this id.
    Queued(Uuid),
    /// A job with the same `unique_key` is already queued or running in that
    /// space; nothing was added.
    Duplicate,
}

/// Queues `job` inside the caller's transaction (`&mut tx` of a `ScopedTx`,
/// or a `SystemTx` in kernel code).
pub async fn enqueue(conn: &mut PgConnection, job: &NewJob<'_>) -> Result<Enqueued> {
    if !is_valid_key(job.kind) {
        return Err(Error::internal(format!(
            "job kind {:?} must look like <module>.<job>",
            job.kind
        )));
    }
    let max_attempts = job.max_attempts.unwrap_or(5);
    if !(1..=100).contains(&max_attempts) {
        return Err(Error::internal("max_attempts must be 1 to 100"));
    }
    let id = new_id();
    // created_by: the acting person; in system context the given person or
    // the system identity. Row-level security checks the rest.
    let inserted = sqlx::query!(
        "INSERT INTO core.jobs (id, kind, payload, space_id, run_at, unique_key, max_attempts, created_by) \
         VALUES ($1, $2, $3, $4, coalesce($5, now()), $6, $7, \
                 coalesce(core.current_user_id(), $8, $9)) \
         ON CONFLICT DO NOTHING",
        id,
        job.kind,
        job.payload,
        job.space_id,
        job.run_at,
        job.unique_key,
        i32::try_from(max_attempts).unwrap_or(5),
        job.on_behalf_of,
        SYSTEM_USER_ID,
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok(if inserted == 1 {
        Enqueued::Queued(id)
    } else {
        Enqueued::Duplicate
    })
}

/// What [`cancel`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancelled {
    /// It was queued and will not run.
    Cancelled,
    /// It is running; the handler is asked to stop
    /// ([`JobContext::is_cancelled`]) and the job ends `cancelled`.
    Requested,
}

/// Cancels a queued or running job of a space the acting person may write
/// (`&mut tx` of a `ScopedTx`). [`Error::NotFound`] when there is no such
/// job, or it already finished.
pub async fn cancel(conn: &mut PgConnection, job_id: Uuid) -> Result<Cancelled> {
    let status = sqlx::query_scalar!(
        r#"
        UPDATE core.jobs
        SET status = CASE WHEN status = 'queued' THEN 'cancelled' ELSE status END,
            finished_at = CASE WHEN status = 'queued' THEN now() ELSE finished_at END,
            cancel_requested_at = now()
        WHERE id = $1 AND status IN ('queued', 'running') AND cancel_requested_at IS NULL
        RETURNING status
        "#,
        job_id
    )
    .fetch_optional(conn)
    .await?;
    match status.as_deref() {
        Some("cancelled") => Ok(Cancelled::Cancelled),
        Some(_) => Ok(Cancelled::Requested),
        None => Err(Error::not_found("job")),
    }
}

/// Every job kind this process runs, with its handler.
#[derive(Clone, Default)]
pub struct JobRegistry {
    specs: Arc<HashMap<&'static str, (JobSpec, Option<Cron>)>>,
    kinds: Arc<Vec<String>>,
}

impl fmt::Debug for JobRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.kinds.iter()).finish()
    }
}

impl JobRegistry {
    /// Checks `specs` (valid kinds, schedules, no duplicates).
    pub fn new(specs: impl IntoIterator<Item = JobSpec>) -> Result<Self> {
        let mut map = HashMap::new();
        for spec in specs {
            let cron = spec.validate()?;
            let kind = spec.kind;
            if map.insert(kind, (spec, cron)).is_some() {
                return Err(Error::invalid(format!("job kind {kind} is declared twice")));
            }
        }
        let mut kinds: Vec<String> = map.keys().map(|k| (*k).to_owned()).collect();
        kinds.sort();
        Ok(Self {
            specs: Arc::new(map),
            kinds: Arc::new(kinds),
        })
    }

    /// The kinds, sorted.
    pub fn kinds(&self) -> &[String] {
        &self.kinds
    }

    /// The spec of `kind`.
    pub fn get(&self, kind: &str) -> Option<&JobSpec> {
        self.specs.get(kind).map(|(spec, _)| spec)
    }

    pub(crate) fn scheduled(&self) -> impl Iterator<Item = (&JobSpec, &Cron)> {
        self.specs
            .values()
            .filter_map(|(spec, cron)| cron.as_ref().map(|c| (spec, c)))
    }
}

/// Jobs kernel areas declare during start-up ([`register_kernel_job`]).
#[derive(Debug, Clone, Default)]
struct KernelJobs(Vec<JobSpec>);

/// For kernel areas: declare a job kind (with a handler, maybe a schedule) in
/// your start hook. Only areas whose hook runs before `jobs` in
/// [`boot::start`](crate::boot::start) can (identity, authz, audit, files,
/// links, settings, status, events): the jobs area takes the registry when
/// it starts, so a later call (notifications, printing) fails instead of
/// declaring a job that would never run. Use your area name as the prefix:
/// `platform.backup_check`.
pub fn register_kernel_job(boot: &mut Boot<'_>, spec: JobSpec) -> Result<()> {
    declare_kernel_job(boot.services, spec)
}

fn declare_kernel_job(services: &mut ServicesBuilder, spec: JobSpec) -> Result<()> {
    if services.get::<JobRegistry>().is_some() {
        return Err(Error::internal(format!(
            "job kind {} was declared after the jobs area started; declare it from a \
             start hook that runs before jobs::start (see boot::start)",
            spec.kind
        )));
    }
    let mut jobs = services
        .get::<KernelJobs>()
        .map(|k| k.0.clone())
        .unwrap_or_default();
    jobs.push(spec);
    services.insert(KernelJobs(jobs));
    Ok(())
}

/// How long a claimed job's lease lasts; the heartbeat renews it every third.
pub const LEASE: Duration = Duration::from_secs(60);

/// Start-up hook (see [`boot::start`](crate::boot::start)): builds the job
/// registry (module jobs, kernel jobs, `events.deliver`, `system.purge`) and
/// spawns the workers and the scheduler.
pub(crate) async fn start(boot: &mut Boot<'_>) -> Result<()> {
    let config = boot
        .services
        .get::<events::EventsConfig>()
        .map(|c| *c)
        .unwrap_or_default();
    let subscriptions = boot
        .services
        .get::<Subscriptions>()
        .map(|s| (*s).clone())
        .unwrap_or_default();
    let wakeups = boot
        .services
        .get::<Wakeups>()
        .map(|w| (*w).clone())
        .unwrap_or_default();

    let module_keys: Vec<&str> = boot.modules.modules.iter().map(|m| m.key).collect();
    let mut specs = Vec::new();
    for module in &boot.modules.modules {
        for spec in &module.jobs {
            if spec.kind.split('.').next() != Some(module.key) {
                return Err(Error::invalid(format!(
                    "module {}: job kind {} must start with \"{}.\"",
                    module.key, spec.kind, module.key
                )));
            }
            specs.push(spec.clone());
        }
    }
    let kernel = boot
        .services
        .get::<KernelJobs>()
        .map(|k| k.0.clone())
        .unwrap_or_default();
    for spec in kernel {
        let prefix = spec.kind.split('.').next().unwrap_or_default();
        if module_keys.contains(&prefix) {
            return Err(Error::invalid(format!(
                "kernel job kind {} uses the prefix of module {prefix}; use the area name",
                spec.kind
            )));
        }
        specs.push(spec);
    }
    let deliver_subscriptions = subscriptions.clone();
    specs.push(
        JobSpec::new(events::DELIVER_JOB, move |cx| {
            events::deliver(deliver_subscriptions.clone(), cx)
        })
        .timeout(Duration::from_secs(300)),
    );
    let purge_db = boot.db.clone();
    specs.push(
        JobSpec::new(PURGE_JOB, move |cx| {
            let db = purge_db.clone();
            async move {
                let _ = &cx;
                let report = purge_soft_deleted(&db, RETENTION).await?;
                tracing::info!(?report, "soft-deleted rows purged");
                Ok(())
            }
        })
        .schedule("30 3 * * *")
        .timeout(Duration::from_secs(1800)),
    );
    let registry = JobRegistry::new(specs)?;
    tracing::info!(kinds = ?registry.kinds(), workers = config.job_workers, "job kinds");

    let cancel = boot.tasks.cancellation();
    boot.tasks.spawn(
        "jobs.scheduler",
        runner::scheduler(boot.db.clone(), registry.clone(), cancel.clone()),
    );
    for n in 0..config.job_workers {
        let worker = Worker::new(
            boot.db.clone(),
            registry.clone(),
            boot.clock.clone(),
            format!("{}#{n}", runner::process_tag()),
        );
        boot.tasks
            .spawn("jobs.worker", worker.run(wakeups.clone(), cancel.clone()));
    }
    boot.services.insert(registry);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_jobs_declared_after_the_jobs_area_started_are_refused() {
        let noop = |kind: &'static str| JobSpec::new(kind, |_cx| async { Ok(()) });
        let mut services = ServicesBuilder::new();
        declare_kernel_job(&mut services, noop("status.early")).unwrap();
        declare_kernel_job(&mut services, noop("status.also_early")).unwrap();
        let declared = services.get::<KernelJobs>().unwrap();
        assert_eq!(declared.0.len(), 2);

        // What jobs::start leaves behind: the registry is built.
        services.insert(JobRegistry::new([noop("status.early")]).unwrap());
        let late = declare_kernel_job(&mut services, noop("printing.late")).unwrap_err();
        assert!(late.to_string().contains("printing.late"), "{late}");
        assert_eq!(services.get::<KernelJobs>().unwrap().0.len(), 2);
    }
}
