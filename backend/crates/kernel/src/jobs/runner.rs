//! The job runner: claiming, heartbeats, outcomes, lease recovery and the
//! scheduler that turns cron schedules into rows.

use std::time::Duration;

use chrono::{DateTime, Utc};
use thuis_db::{Database, SessionContext};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::schedule::{BRUSSELS, Cron};
use super::{JobContext, JobRegistry, JobStatus, LEASE};
use crate::acting;
use crate::clock::SharedClock;
use crate::error::{Error, Result};
use crate::events::Wakeups;
use crate::events::wake::{Trouble, idle};
use crate::ids::new_id;

/// Longest a worker sleeps without a wake-up.
const POLL: Duration = Duration::from_secs(30);
/// How often the scheduler materialises schedules and recovers leases.
const SCHEDULER_EVERY: Duration = Duration::from_secs(30);
/// What a handler gets to wind down after it was asked to stop.
const GRACE: Duration = Duration::from_secs(5);
const BACKOFF_BASE_SECS: u64 = 10;
const BACKOFF_MAX_SECS: u64 = 3600;
const ERROR_MAX_CHARS: usize = 2000;

/// The delay before retry number `attempt` (1 = after the first failure):
/// 10 s doubling per attempt up to 1 h, with "equal jitter" (a random point
/// in the upper half) so failing jobs do not retry in lockstep.
pub fn backoff(attempt: u32, random: u64) -> Duration {
    let exponent = attempt.saturating_sub(1).min(20);
    let full = BACKOFF_BASE_SECS
        .saturating_mul(1u64 << exponent)
        .min(BACKOFF_MAX_SECS);
    let half = full / 2;
    Duration::from_secs(half + random % (full - half + 1))
}

/// A tag for this process in `locked_by`.
pub(crate) fn process_tag() -> String {
    format!(
        "pid{}-{:08x}",
        std::process::id(),
        getrandom::u32().unwrap_or_default()
    )
}

/// What one run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    /// The job.
    pub job_id: Uuid,
    /// Its kind.
    pub kind: String,
    /// The attempt that ran (from 1).
    pub attempt: u32,
    /// The job's status afterwards; `None` when the lease was lost (another
    /// worker owns the job now) and nothing was recorded.
    pub status: Option<JobStatus>,
    /// The error, when it did not succeed.
    pub error: Option<String>,
}

struct Claimed {
    id: Uuid,
    kind: String,
    payload: serde_json::Value,
    space_id: Option<Uuid>,
    attempt: u32,
    max_attempts: u32,
    scheduled_for: Option<DateTime<Utc>>,
    acting_as: Option<SessionContext>,
}

enum Finish {
    Succeeded,
    Failed(String),
    Cancelled(String),
    Retry(String, Duration),
    /// Interrupted by shutdown: back in the queue, the attempt not counted.
    Requeue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Requested,
    TimedOut,
    Shutdown,
}

/// One job worker. The kernel starts `THUIS_JOB_WORKERS` per process; tests
/// drive one with [`Worker::run_once`].
#[derive(Clone)]
pub struct Worker {
    db: Database,
    registry: JobRegistry,
    clock: SharedClock,
    id: String,
    lease: Duration,
    shutdown: CancellationToken,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Worker")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Worker {
    /// A worker named `id` (stored in `locked_by`) for the kinds in `registry`.
    pub fn new(
        db: Database,
        registry: JobRegistry,
        clock: SharedClock,
        id: impl Into<String>,
    ) -> Self {
        Self {
            db,
            registry,
            clock,
            id: id.into(),
            lease: LEASE,
            shutdown: CancellationToken::new(),
        }
    }

    /// With another lease length (tests).
    pub fn with_lease(mut self, lease: Duration) -> Self {
        self.lease = lease;
        self
    }

    /// Its name.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Claims one due job and runs it to the end; `None` when nothing is due.
    pub async fn run_once(&self) -> Result<Option<RunOutcome>> {
        let Some(job) = self.claim().await? else {
            return Ok(None);
        };
        self.execute(job).await.map(Some)
    }

    /// Runs jobs until `cancel`.
    pub(crate) async fn run(mut self, wake: Wakeups, cancel: CancellationToken) {
        self.shutdown = cancel.clone();
        let mut trouble = Trouble::default();
        loop {
            let notified = wake.jobs().notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            loop {
                if cancel.is_cancelled() {
                    return;
                }
                match self.run_once().await {
                    Ok(Some(_)) => trouble.ok("jobs.worker"),
                    Ok(None) => {
                        trouble.ok("jobs.worker");
                        break;
                    }
                    Err(err) => {
                        trouble.failed("jobs.worker", &err);
                        break;
                    }
                }
            }
            let wait = self.next_due().await.unwrap_or(POLL);
            if !idle(notified.as_mut(), wait, &cancel).await {
                return;
            }
        }
    }

    /// How long until the next queued job of a known kind is due (at most
    /// [`POLL`]).
    async fn next_due(&self) -> Result<Duration> {
        let mut tx = self.db.system().begin().await?;
        let secs = sqlx::query_scalar!(
            "SELECT EXTRACT(EPOCH FROM min(run_at) - now())::float8 \
             FROM core.jobs WHERE status = 'queued' AND kind = ANY($1)",
            self.registry.kinds()
        )
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(secs.map_or(POLL, |s| {
            Duration::from_secs_f64(s.clamp(0.05, POLL.as_secs_f64()))
        }))
    }

    async fn claim(&self) -> Result<Option<Claimed>> {
        let mut tx = self.db.system().begin().await?;
        let row = sqlx::query!(
            r#"
            UPDATE core.jobs
            SET status = 'running',
                attempts = attempts + 1,
                locked_by = $2,
                locked_until = now() + make_interval(secs => $3),
                started_at = now()
            WHERE id = (
                SELECT id FROM core.jobs
                WHERE status = 'queued' AND run_at <= now() AND kind = ANY($1)
                ORDER BY run_at, id
                LIMIT 1
                FOR UPDATE SKIP LOCKED
            )
            RETURNING id, kind, payload, space_id, attempts, max_attempts, created_by,
                      scheduled_for
            "#,
            self.registry.kinds(),
            self.id,
            self.lease.as_secs_f64(),
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            tx.rollback().await?;
            return Ok(None);
        };
        // Re-checked now: still active, and the current admin flag.
        let acting_as = match row.created_by {
            Some(user) => acting::as_person(&mut tx, user).await?,
            None => None,
        };
        tx.commit().await?;
        Ok(Some(Claimed {
            id: row.id,
            kind: row.kind,
            payload: row.payload,
            space_id: row.space_id,
            attempt: u32::try_from(row.attempts).unwrap_or(1),
            max_attempts: u32::try_from(row.max_attempts).unwrap_or(1),
            scheduled_for: row.scheduled_for,
            acting_as,
        }))
    }

    async fn execute(&self, job: Claimed) -> Result<RunOutcome> {
        let outcome = |status, error| RunOutcome {
            job_id: job.id,
            kind: job.kind.clone(),
            attempt: job.attempt,
            status,
            error,
        };
        let Some(acting_as) = job.acting_as else {
            let reason = "the person who queued this job can no longer act".to_owned();
            let status = self.finish(job.id, Finish::Failed(reason.clone())).await?;
            return Ok(outcome(status, Some(reason)));
        };
        let Some(spec) = self.registry.get(&job.kind).cloned() else {
            // Claimed only kinds we know; keep it for a process that does.
            let status = self.finish(job.id, Finish::Requeue).await?;
            return Ok(outcome(status, None));
        };

        let cancel = self.shutdown.child_token();
        let cx = JobContext {
            id: job.id,
            kind: job.kind.clone(),
            space_id: job.space_id,
            attempt: job.attempt,
            max_attempts: job.max_attempts,
            scheduled_for: job.scheduled_for,
            payload: job.payload.clone(),
            db: self.db.scoped(acting_as),
            clock: self.clock.clone(),
            cancel: cancel.clone(),
        };
        let mut handle = tokio::spawn(spec.call(cx));
        let deadline = Instant::now() + spec.timeout;
        let beat = (self.lease / 3).max(Duration::from_millis(100));
        let mut next_beat = Instant::now() + beat;
        let mut stop: Option<(Stop, Instant)> = None;
        let mut lease_lost = false;

        let joined = loop {
            let grace_until = stop.map(|(_, until)| until);
            tokio::select! {
                joined = &mut handle => break Some(joined),
                () = tokio::time::sleep_until(next_beat) => {
                    next_beat = Instant::now() + beat;
                    match self.heartbeat(job.id).await {
                        Ok(Some(true)) if stop.is_none() => {
                            stop = Some((Stop::Requested, Instant::now() + GRACE));
                            cancel.cancel();
                        }
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            // Recovered by someone else: stop, record nothing.
                            lease_lost = true;
                            cancel.cancel();
                            handle.abort();
                            break None;
                        }
                        Err(err) => tracing::warn!(job = %job.id, error = %err, "job heartbeat failed"),
                    }
                }
                () = tokio::time::sleep_until(deadline), if stop.is_none() => {
                    stop = Some((Stop::TimedOut, Instant::now() + GRACE));
                    cancel.cancel();
                }
                () = self.shutdown.cancelled(), if stop.is_none() => {
                    stop = Some((Stop::Shutdown, Instant::now() + GRACE));
                    cancel.cancel();
                }
                () = tokio::time::sleep_until(grace_until.unwrap_or(deadline)), if grace_until.is_some() => {
                    handle.abort();
                    break None;
                }
            }
        };
        if lease_lost {
            tracing::warn!(job = %job.id, kind = %job.kind, "lost the lease of a running job");
            return Ok(outcome(None, Some("lost the lease".into())));
        }

        let result: std::result::Result<(), (String, bool)> = match joined {
            Some(Ok(Ok(()))) => Ok(()),
            Some(Ok(Err(err))) => Err((describe(&err), is_permanent(&err))),
            Some(Err(join)) if join.is_panic() => Err(("the job panicked".into(), false)),
            Some(Err(_)) | None => Err(("the job was stopped".into(), false)),
        };
        let finish = match (result, stop.map(|(why, _)| why)) {
            (Ok(()), _) => Finish::Succeeded,
            (Err((error, _)), Some(Stop::Requested)) => Finish::Cancelled(error),
            (Err(_), Some(Stop::Shutdown)) => Finish::Requeue,
            (Err(_), Some(Stop::TimedOut)) => {
                self.retry_or_fail(&job, format!("took longer than {:?}", spec.timeout), false)
            }
            (Err((error, permanent)), None) => self.retry_or_fail(&job, error, permanent),
        };
        let error = match &finish {
            Finish::Failed(e) | Finish::Cancelled(e) | Finish::Retry(e, _) => Some(e.clone()),
            Finish::Succeeded | Finish::Requeue => None,
        };
        if let Some(error) = &error {
            tracing::warn!(job = %job.id, kind = %job.kind, attempt = job.attempt, %error, "job attempt failed");
        }
        let status = self.finish(job.id, finish).await?;
        Ok(outcome(status, error))
    }

    fn retry_or_fail(&self, job: &Claimed, error: String, permanent: bool) -> Finish {
        if permanent || job.attempt >= job.max_attempts {
            Finish::Failed(error)
        } else {
            let random = getrandom::u64().unwrap_or_default();
            Finish::Retry(error, backoff(job.attempt, random))
        }
    }

    /// Renews the lease; `Some(cancel requested)`, or `None` when the job is
    /// no longer ours.
    async fn heartbeat(&self, id: Uuid) -> Result<Option<bool>> {
        let mut tx = self.db.system().begin().await?;
        let requested = sqlx::query_scalar!(
            r#"
            UPDATE core.jobs SET locked_until = now() + make_interval(secs => $3)
            WHERE id = $1 AND locked_by = $2 AND status = 'running'
            RETURNING cancel_requested_at IS NOT NULL AS "requested!"
            "#,
            id,
            self.id,
            self.lease.as_secs_f64(),
        )
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(requested)
    }

    /// Records the outcome, only if the job is still ours.
    async fn finish(&self, id: Uuid, finish: Finish) -> Result<Option<JobStatus>> {
        let mut tx = self.db.system().begin().await?;
        let (status, rows) = match finish {
            Finish::Succeeded => (
                JobStatus::Succeeded,
                sqlx::query!(
                    "UPDATE core.jobs SET status = 'succeeded', finished_at = now(), \
                     locked_until = NULL, locked_by = NULL, last_error = NULL \
                     WHERE id = $1 AND locked_by = $2 AND status = 'running'",
                    id,
                    self.id
                )
                .execute(&mut *tx)
                .await?,
            ),
            Finish::Failed(error) => (
                JobStatus::Failed,
                sqlx::query!(
                    "UPDATE core.jobs SET status = 'failed', finished_at = now(), \
                     locked_until = NULL, locked_by = NULL, last_error = $3 \
                     WHERE id = $1 AND locked_by = $2 AND status = 'running'",
                    id,
                    self.id,
                    truncate(&error)
                )
                .execute(&mut *tx)
                .await?,
            ),
            Finish::Cancelled(error) => (
                JobStatus::Cancelled,
                sqlx::query!(
                    "UPDATE core.jobs SET status = 'cancelled', finished_at = now(), \
                     locked_until = NULL, locked_by = NULL, last_error = $3 \
                     WHERE id = $1 AND locked_by = $2 AND status = 'running'",
                    id,
                    self.id,
                    truncate(&error)
                )
                .execute(&mut *tx)
                .await?,
            ),
            Finish::Retry(error, delay) => (
                JobStatus::Queued,
                sqlx::query!(
                    "UPDATE core.jobs SET status = 'queued', \
                     run_at = now() + make_interval(secs => $4), \
                     locked_until = NULL, locked_by = NULL, last_error = $3 \
                     WHERE id = $1 AND locked_by = $2 AND status = 'running'",
                    id,
                    self.id,
                    truncate(&error),
                    delay.as_secs_f64()
                )
                .execute(&mut *tx)
                .await?,
            ),
            Finish::Requeue => (
                JobStatus::Queued,
                sqlx::query!(
                    "UPDATE core.jobs SET status = 'queued', run_at = now(), \
                     attempts = greatest(attempts - 1, 0), \
                     locked_until = NULL, locked_by = NULL \
                     WHERE id = $1 AND locked_by = $2 AND status = 'running'",
                    id,
                    self.id
                )
                .execute(&mut *tx)
                .await?,
            ),
        };
        tx.commit().await?;
        Ok((rows.rows_affected() == 1).then_some(status))
    }
}

/// Errors retrying cannot fix: the job fails at once.
fn is_permanent(err: &Error) -> bool {
    matches!(
        err.base(),
        Error::Invalid(_)
            | Error::Forbidden(_)
            | Error::NotFound(_)
            | Error::Unauthenticated
            | Error::PayloadTooLarge(_)
            | Error::UnsupportedMediaType(_)
            | Error::MethodNotAllowed
    )
}

/// For `last_error` (admin only): the database's message too.
fn describe(err: &Error) -> String {
    match err.base() {
        Error::Database(source) => format!("database error: {source}"),
        other => other.to_string(),
    }
}

fn truncate(text: &str) -> String {
    text.chars().take(ERROR_MAX_CHARS).collect()
}

/// Puts running jobs whose lease expired (their worker crashed or hung) back
/// in the queue, or ends them when they were cancelled or out of attempts.
/// Returns how many.
pub async fn requeue_expired(db: &Database) -> Result<u64> {
    let mut tx = db.system().begin().await?;
    let n = sqlx::query!(
        r#"
        UPDATE core.jobs
        SET status = CASE
                WHEN cancel_requested_at IS NOT NULL THEN 'cancelled'
                WHEN attempts >= max_attempts THEN 'failed'
                ELSE 'queued' END,
            finished_at = CASE
                WHEN cancel_requested_at IS NOT NULL OR attempts >= max_attempts THEN now() END,
            run_at = now(),
            locked_until = NULL,
            locked_by = NULL,
            last_error = 'the worker running it stopped responding'
        WHERE status = 'running' AND locked_until < now()
        "#
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    if n > 0 {
        tracing::warn!(jobs = n, "recovered jobs whose worker stopped responding");
    }
    Ok(n)
}

/// What the scheduler should do for one schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Queued future occurrences that no longer match the schedule (it was
    /// changed): remove them.
    pub(crate) stale: Vec<DateTime<Utc>>,
    /// Occurrences to insert.
    pub(crate) insert: Vec<DateTime<Utc>>,
}

/// The occurrences to queue: the next one (unless it is queued already),
/// plus the latest missed one when it is within `catch_up`. `last_past` is
/// the latest occurrence at or before `now` in the table, whatever became
/// of it; `queued` are the occurrences after `now` that still wait. Any of
/// those that is not the next one is stale: the schedule changed (moved,
/// or made more frequent).
pub(crate) fn plan(
    cron: &Cron,
    last_past: Option<DateTime<Utc>>,
    queued: &[DateTime<Utc>],
    now: DateTime<Utc>,
    catch_up: Duration,
) -> Plan {
    let next = cron.next_after(now, BRUSSELS);
    let stale = queued
        .iter()
        .copied()
        .filter(|at| Some(*at) != next)
        .collect();
    let mut insert = Vec::new();
    if let Some(last) = last_past {
        let window = chrono::Duration::from_std(catch_up).unwrap_or_default();
        let mut from = last.max(now - window);
        let mut missed = None;
        while let Some(at) = cron.next_after(from, BRUSSELS) {
            if at > now {
                break;
            }
            missed = Some(at);
            from = at;
        }
        insert.extend(missed);
    }
    if let Some(next) = next
        && !queued.contains(&next)
    {
        insert.push(next);
    }
    Plan { stale, insert }
}

/// Queues the due and next occurrence of every schedule in `registry`
/// (database time), and removes queued occurrences a changed schedule no
/// longer has. Safe to run in several processes at once: an occurrence is
/// one row, ever. Returns how many rows it added.
pub async fn materialize_schedules(db: &Database, registry: &JobRegistry) -> Result<u64> {
    let mut tx = db.system().begin().await?;
    let now = sqlx::query_scalar!(r#"SELECT now() AS "now!""#)
        .fetch_one(&mut *tx)
        .await?;
    let mut added = 0;
    for (spec, cron) in registry.scheduled() {
        let last_past = sqlx::query_scalar!(
            "SELECT max(scheduled_for) FROM core.jobs WHERE schedule = $1 AND scheduled_for <= $2",
            spec.kind,
            now,
        )
        .fetch_one(&mut *tx)
        .await?;
        let queued = sqlx::query_scalar!(
            r#"SELECT scheduled_for AS "at!" FROM core.jobs
               WHERE schedule = $1 AND scheduled_for > $2 AND status = 'queued'
               ORDER BY scheduled_for"#,
            spec.kind,
            now,
        )
        .fetch_all(&mut *tx)
        .await?;
        let plan = plan(cron, last_past, &queued, now, spec.catch_up);
        if !plan.stale.is_empty() {
            // Deleted, not cancelled: these never ran, and a cancelled row
            // would keep its time taken (jobs_schedule_once) if the schedule
            // moved back to it.
            let removed = sqlx::query!(
                "DELETE FROM core.jobs \
                 WHERE schedule = $1 AND status = 'queued' AND scheduled_for = ANY($2)",
                spec.kind,
                &plan.stale,
            )
            .execute(&mut *tx)
            .await?
            .rows_affected();
            tracing::info!(
                schedule = spec.kind,
                removed,
                "the schedule changed: queued occurrences it no longer has were removed"
            );
        }
        for at in plan.insert {
            let key = format!(
                "{}@{}",
                spec.kind,
                at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            );
            added += sqlx::query!(
                "INSERT INTO core.jobs (id, kind, run_at, max_attempts, created_by, schedule, \
                                        scheduled_for, unique_key) \
                 VALUES ($1, $2, $3, $4, $5, $2, $3, $6) \
                 ON CONFLICT DO NOTHING",
                new_id(),
                spec.kind,
                at,
                i32::try_from(spec.max_attempts).unwrap_or(5),
                acting::SYSTEM_USER_ID,
                key,
            )
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
    }
    tx.commit().await?;
    Ok(added)
}

/// The scheduler task: schedules and lease recovery, every 30 s.
pub(crate) async fn scheduler(db: Database, registry: JobRegistry, cancel: CancellationToken) {
    let mut trouble = Trouble::default();
    loop {
        let result = async {
            materialize_schedules(&db, &registry).await?;
            requeue_expired(&db).await?;
            Ok::<_, Error>(())
        }
        .await;
        match result {
            Ok(()) => trouble.ok("jobs.scheduler"),
            Err(err) => trouble.failed("jobs.scheduler", &err),
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(SCHEDULER_EVERY) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn backoff_doubles_with_jitter_and_a_ceiling() {
        assert_eq!(backoff(1, 0), Duration::from_secs(5));
        assert_eq!(backoff(1, 5), Duration::from_secs(10));
        assert_eq!(backoff(2, 0), Duration::from_secs(10));
        assert_eq!(backoff(3, 0), Duration::from_secs(20));
        for attempt in 1..40 {
            for random in [0, 1, 7, u64::MAX] {
                let d = backoff(attempt, random).as_secs();
                let full = (10u64 << (attempt - 1).min(20)).min(3600);
                assert!(d >= full / 2 && d <= full, "attempt {attempt}: {d}");
            }
        }
    }

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, min, 0).single().unwrap()
    }

    #[test]
    fn plans_queue_the_next_occurrence_and_the_latest_missed_one() {
        let nine: Cron = "0 9 * * *".parse().unwrap();
        let six_h = Duration::from_secs(6 * 3600);
        let now = utc(2026, 12, 13, 7, 0); // 08:00 Brussels
        let yesterday = Some(utc(2026, 12, 12, 8, 0));
        // First start: only the next one.
        assert_eq!(
            plan(&nine, None, &[], now, six_h).insert,
            vec![utc(2026, 12, 13, 8, 0)]
        );
        // Next one already queued: nothing.
        assert_eq!(
            plan(&nine, yesterday, &[utc(2026, 12, 13, 8, 0)], now, six_h),
            Plan {
                stale: vec![],
                insert: vec![]
            }
        );
        // Down from 07:00 to 13:00 Brussels: today's 09:00 is 3 h late (runs),
        let later = utc(2026, 12, 13, 12, 0);
        assert_eq!(
            plan(&nine, yesterday, &[], later, six_h).insert,
            vec![utc(2026, 12, 13, 8, 0), utc(2026, 12, 14, 8, 0)]
        );
        // ... but not after a week away, back at 21:00: only the next one.
        let week = utc(2026, 12, 20, 20, 0);
        assert_eq!(
            plan(&nine, Some(utc(2026, 12, 13, 8, 0)), &[], week, six_h).insert,
            vec![utc(2026, 12, 21, 8, 0)]
        );
    }

    #[test]
    fn a_changed_schedule_replaces_what_was_queued() {
        let six_h = Duration::from_secs(6 * 3600);
        let now = utc(2026, 12, 13, 7, 0); // 08:00 Brussels
        let yesterday = Some(utc(2026, 12, 12, 9, 0));
        // 09:00 becomes 10:00: the queued 09:00 is stale.
        let ten: Cron = "0 10 * * *".parse().unwrap();
        assert_eq!(
            plan(&ten, yesterday, &[utc(2026, 12, 13, 8, 0)], now, six_h),
            Plan {
                stale: vec![utc(2026, 12, 13, 8, 0)],
                insert: vec![utc(2026, 12, 13, 9, 0)]
            }
        );
        // 10:00 becomes 09:00 (earlier): today's 09:00 replaces the 10:00,
        // and the next tick finds it queued and leaves it.
        let nine: Cron = "0 9 * * *".parse().unwrap();
        let first = plan(&nine, yesterday, &[utc(2026, 12, 13, 9, 0)], now, six_h);
        assert_eq!(
            first,
            Plan {
                stale: vec![utc(2026, 12, 13, 9, 0)],
                insert: vec![utc(2026, 12, 13, 8, 0)]
            }
        );
        assert_eq!(
            plan(&nine, yesterday, &first.insert, now, six_h),
            Plan {
                stale: vec![],
                insert: vec![]
            }
        );
        // Moved earlier past the present (10:00 to 07:00 at 08:00): today's
        // 07:00 is caught up, then tomorrow's.
        let seven: Cron = "0 7 * * *".parse().unwrap();
        assert_eq!(
            plan(&seven, yesterday, &[utc(2026, 12, 13, 9, 0)], now, six_h),
            Plan {
                stale: vec![utc(2026, 12, 13, 9, 0)],
                insert: vec![utc(2026, 12, 13, 6, 0), utc(2026, 12, 14, 6, 0)]
            }
        );
        // Yearly becomes daily: the queued New Year's run matches the new
        // schedule too, but it is not the next one, so tomorrow is queued.
        let new_year = utc(2027, 1, 1, 8, 0);
        assert_eq!(
            plan(&nine, None, &[new_year], now, six_h),
            Plan {
                stale: vec![new_year],
                insert: vec![utc(2026, 12, 13, 8, 0)]
            }
        );
    }
}
