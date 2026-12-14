//! The admin's view of the queue: list, inspect, retry, cancel. Callers check
//! `actor.require_admin()` first; these run in system context.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_db::Database;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::page::{Page, PageQuery};

/// Where a job is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Waiting for `run_at` or a worker.
    Queued,
    /// A worker has it.
    Running,
    /// Done.
    Succeeded,
    /// Out of attempts, or it cannot succeed.
    Failed,
    /// Cancelled before or while running.
    Cancelled,
}

impl JobStatus {
    /// As stored.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl fmt::Display for JobStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for JobStatus {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            other => return Err(Error::internal(format!("unknown job status {other:?}"))),
        })
    }
}

/// One job, for the admin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct JobView {
    /// Job id.
    pub id: Uuid,
    /// `<module>.<job>`.
    pub kind: String,
    /// Where it is.
    pub status: JobStatus,
    /// Its input.
    #[schema(value_type = Object)]
    pub payload: serde_json::Value,
    /// The space it concerns.
    pub space_id: Option<Uuid>,
    /// Attempts so far.
    pub attempts: i32,
    /// Attempts it gets.
    pub max_attempts: i32,
    /// Not before.
    pub run_at: DateTime<Utc>,
    /// Why the last attempt failed.
    pub last_error: Option<String>,
    /// Dedupe key.
    pub unique_key: Option<String>,
    /// The schedule (job kind) of a scheduled occurrence.
    pub schedule: Option<String>,
    /// The occurrence it is.
    pub scheduled_for: Option<DateTime<Utc>>,
    /// Who queued it (the system identity for scheduled jobs).
    pub created_by: Option<Uuid>,
    /// Queued at.
    pub created_at: DateTime<Utc>,
    /// Last attempt started at.
    pub started_at: Option<DateTime<Utc>>,
    /// Finished at.
    pub finished_at: Option<DateTime<Utc>>,
    /// When someone asked a running job to stop.
    pub cancel_requested_at: Option<DateTime<Utc>>,
}

struct Row {
    id: Uuid,
    kind: String,
    status: String,
    payload: serde_json::Value,
    space_id: Option<Uuid>,
    attempts: i32,
    max_attempts: i32,
    run_at: DateTime<Utc>,
    last_error: Option<String>,
    unique_key: Option<String>,
    schedule: Option<String>,
    scheduled_for: Option<DateTime<Utc>>,
    created_by: Option<Uuid>,
    created_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
    cancel_requested_at: Option<DateTime<Utc>>,
}

impl TryFrom<Row> for JobView {
    type Error = Error;

    fn try_from(r: Row) -> Result<Self> {
        Ok(Self {
            id: r.id,
            kind: r.kind,
            status: r.status.parse()?,
            payload: r.payload,
            space_id: r.space_id,
            attempts: r.attempts,
            max_attempts: r.max_attempts,
            run_at: r.run_at,
            last_error: r.last_error,
            unique_key: r.unique_key,
            schedule: r.schedule,
            scheduled_for: r.scheduled_for,
            created_by: r.created_by,
            created_at: r.created_at,
            started_at: r.started_at,
            finished_at: r.finished_at,
            cancel_requested_at: r.cancel_requested_at,
        })
    }
}

/// `?status=failed&kind=returns.print_label`.
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JobFilter {
    /// Only jobs in this state.
    pub status: Option<JobStatus>,
    /// Only jobs of this kind.
    pub kind: Option<String>,
}

/// Jobs, newest first.
pub async fn list_jobs(
    db: &Database,
    filter: &JobFilter,
    page: &PageQuery,
) -> Result<Page<JobView>> {
    let mut tx = db.system().begin().await?;
    let rows = sqlx::query_as!(
        Row,
        r#"
        SELECT id, kind, status, payload, space_id, attempts, max_attempts, run_at, last_error,
               unique_key, schedule, scheduled_for, created_by, created_at, started_at,
               finished_at, cancel_requested_at
        FROM core.jobs
        WHERE ($1::text IS NULL OR status = $1)
          AND ($2::text IS NULL OR kind = $2)
          AND ($3::uuid IS NULL OR id < $3)
        ORDER BY id DESC
        LIMIT $4
        "#,
        filter.status.map(JobStatus::as_str),
        filter.kind.as_deref(),
        page.after,
        page.fetch_limit(),
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let views = rows
        .into_iter()
        .map(JobView::try_from)
        .collect::<Result<Vec<_>>>()?;
    Ok(Page::from_rows(views, page, |j| j.id))
}

async fn fetch(conn: &mut thuis_db::PgConnection, id: Uuid) -> Result<JobView> {
    let row = sqlx::query_as!(
        Row,
        r#"
        SELECT id, kind, status, payload, space_id, attempts, max_attempts, run_at, last_error,
               unique_key, schedule, scheduled_for, created_by, created_at, started_at,
               finished_at, cancel_requested_at
        FROM core.jobs WHERE id = $1
        "#,
        id
    )
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| Error::not_found("job"))?;
    row.try_into()
}

/// One job.
pub async fn get_job(db: &Database, id: Uuid) -> Result<JobView> {
    let mut tx = db.system().begin().await?;
    let job = fetch(&mut tx, id).await?;
    tx.commit().await?;
    Ok(job)
}

/// Queues a failed or cancelled job again, with fresh attempts.
/// [`Error::Conflict`] when it is not failed or cancelled, or when a job
/// with the same unique key is already waiting.
pub async fn retry_job(db: &Database, id: Uuid) -> Result<JobView> {
    let mut tx = db.system().begin().await?;
    let current = fetch(&mut tx, id).await?;
    if !matches!(current.status, JobStatus::Failed | JobStatus::Cancelled) {
        return Err(Error::conflict(format!(
            "only failed or cancelled jobs can be retried; this one is {}",
            current.status
        )));
    }
    sqlx::query!(
        "UPDATE core.jobs SET status = 'queued', attempts = 0, run_at = now(), \
         finished_at = NULL, started_at = NULL, cancel_requested_at = NULL, \
         locked_until = NULL, locked_by = NULL \
         WHERE id = $1 AND status IN ('failed', 'cancelled')",
        id
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| match Error::from(e) {
        Error::Conflict(_) => Error::conflict("a job with the same unique key is already waiting"),
        other => other,
    })?;
    let job = fetch(&mut tx, id).await?;
    tx.commit().await?;
    Ok(job)
}

/// Cancels a queued job, or asks a running one to stop.
/// [`Error::Conflict`] when it already finished.
pub async fn cancel_any(db: &Database, id: Uuid) -> Result<JobView> {
    let mut tx = db.system().begin().await?;
    let current = fetch(&mut tx, id).await?;
    match current.status {
        JobStatus::Queued => {
            sqlx::query!(
                "UPDATE core.jobs SET status = 'cancelled', finished_at = now(), \
                 cancel_requested_at = now() WHERE id = $1 AND status = 'queued'",
                id
            )
            .execute(&mut *tx)
            .await?;
        }
        JobStatus::Running => {
            sqlx::query!(
                "UPDATE core.jobs SET cancel_requested_at = coalesce(cancel_requested_at, now()) \
                 WHERE id = $1 AND status = 'running'",
                id
            )
            .execute(&mut *tx)
            .await?;
        }
        done => {
            return Err(Error::conflict(format!("the job already ended ({done})")));
        }
    }
    let job = fetch(&mut tx, id).await?;
    tx.commit().await?;
    Ok(job)
}
