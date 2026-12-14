//! Backup health without an outside service: thuis-backup reports every run
//! (`POST /api/v1/system/backup-reports`, an agent token with
//! `system.backup_report`), each lands in `core.system_status` as
//! `backup.<job>`, and a watchdog notices when runs stop succeeding.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use thuis_db::SystemDb;
use utoipa::ToSchema;

use super::notice::{self, Notice};
use super::{CheckStatus, Observation, overdue};
use crate::error::{Error, Result};

/// A thuis-backup job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BackupJob {
    /// `pg_dump` every 6 hours.
    Dump,
    /// The dump before a migration.
    Predump,
    /// restic to off-site storage, nightly.
    Offsite,
    /// `restic check`, weekly.
    Check,
    /// Restore of the latest off-site dump plus `thuis verify`, weekly.
    RestoreTest,
}

impl BackupJob {
    /// `dump`, `predump`, `offsite`, `check`, `restore_test`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dump => "dump",
            Self::Predump => "predump",
            Self::Offsite => "offsite",
            Self::Check => "check",
            Self::RestoreTest => "restore_test",
        }
    }

    /// The `core.system_status` check: `backup.<job>`.
    pub fn check(self) -> String {
        format!("backup.{}", self.as_str())
    }

    /// What people call it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Dump => "database backup",
            Self::Predump => "backup before the update",
            Self::Offsite => "off-site backup",
            Self::Check => "backup check",
            Self::RestoreTest => "restore test",
        }
    }

    pub(crate) fn failed_text(self) -> &'static str {
        match self {
            Self::Dump => "The database backup did not finish.",
            Self::Predump => "The backup before the update did not finish.",
            Self::Offsite => "The off-site backup did not finish.",
            Self::Check => "The backup check found a problem.",
            Self::RestoreTest => "The weekly restore test did not pass.",
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// It worked.
    Ok,
    /// It did not.
    Failed,
}

/// One run, as thuis-backup reports it. Unknown fields are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BackupReport {
    /// Which job ran.
    pub job: BackupJob,
    /// How it ended.
    pub status: RunStatus,
    /// When it started (RFC 3339).
    pub started_at: DateTime<Utc>,
    /// When it finished (RFC 3339).
    pub finished_at: DateTime<Utc>,
    /// Size of what it wrote, if it knows.
    pub bytes: Option<i64>,
    /// restic snapshot id or dump file name.
    pub snapshot: Option<String>,
    /// What went wrong, or a short summary. Never secrets.
    pub message: Option<String>,
}

/// Watched jobs and how old their last success may get.
pub const WATCHED: &[(BackupJob, i64)] = &[(BackupJob::Offsite, 26), (BackupJob::Dump, 7)];

/// Longest kept `message`, in characters.
const MAX_MESSAGE: usize = 1000;
/// Longest accepted `snapshot`, in characters.
const MAX_SNAPSHOT: usize = 200;

impl BackupReport {
    fn validate(&self, now: DateTime<Utc>) -> Result<()> {
        if self.finished_at < self.started_at {
            return Err(Error::invalid("finished_at is before started_at"));
        }
        if self.finished_at > now + Duration::minutes(5) {
            return Err(Error::invalid("finished_at is in the future"));
        }
        if self.bytes.is_some_and(|b| b < 0) {
            return Err(Error::invalid("bytes must not be negative"));
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.chars().count() > MAX_SNAPSHOT || s.chars().any(char::is_control))
        {
            return Err(Error::invalid(
                "snapshot must be at most 200 printable characters",
            ));
        }
        Ok(())
    }

    fn message(&self) -> Option<String> {
        self.message
            .as_deref()
            .map(|m| m.trim().chars().take(MAX_MESSAGE).collect::<String>())
            .filter(|m| !m.is_empty())
    }
}

/// Stores a report as `backup.<job>` and tells the admin when this opens an
/// incident (a failure) or ends one (the first success after it). A report
/// older than the last one recorded only moves `last_ok_at` forward.
pub async fn ingest(db: &SystemDb, report: &BackupReport, now: DateTime<Utc>) -> Result<()> {
    report.validate(now)?;
    let check = report.job.check();
    let message = report.message();
    let mut tx = db.begin().await?;
    let row = super::lock_row(&mut tx, &check, now).await?;

    if row
        .last_run_at
        .is_some_and(|last| report.finished_at < last)
    {
        if report.status == RunStatus::Ok {
            sqlx::query!(
                "UPDATE core.system_status SET last_ok_at = greatest(last_ok_at, $2) \
                 WHERE check_name = $1",
                check,
                report.finished_at,
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        tracing::info!(check, "late backup report; status unchanged");
        return Ok(());
    }

    let ok = report.status == RunStatus::Ok;
    let summary = serde_json::json!({
        "status": report.status,
        "started_at": report.started_at,
        "finished_at": report.finished_at,
        "duration_seconds": (report.finished_at - report.started_at).num_seconds(),
        "bytes": report.bytes,
        "snapshot": report.snapshot,
        "message": message,
    });
    let last_ok = if ok {
        summary.clone()
    } else {
        row.details
            .get("last_ok")
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };
    let observation = Observation {
        status: if ok {
            CheckStatus::Ok
        } else {
            CheckStatus::Failed
        },
        error: (!ok).then(|| message.unwrap_or_else(|| "the run failed".to_owned())),
        details: serde_json::json!({ "job": report.job, "last": summary, "last_ok": last_ok }),
        at: report.finished_at,
    };
    let alerts = (
        Notice::BackupFailed(report.job),
        Notice::BackupRecovered(report.job),
    );
    super::apply(&mut tx, &check, &row, &observation, Some(&alerts), now).await?;
    tx.commit().await?;
    Ok(())
}

/// For each [`WATCHED`] job: when its last success (or, if it never
/// succeeded, the moment it was first watched) is older than its limit, the
/// check fails and the admin is told, once per incident.
pub async fn watchdog(db: &SystemDb, now: DateTime<Utc>) -> Result<()> {
    for &(job, hours) in WATCHED {
        let check = job.check();
        let mut tx = db.begin().await?;
        let row = super::lock_row(&mut tx, &check, now).await?;
        if row.incident_at.is_none()
            && overdue(row.last_ok_at, row.created_at, Duration::hours(hours), now)
        {
            let error = format!("No {} has finished in the last {hours} hours.", job.label());
            sqlx::query!(
                "UPDATE core.system_status \
                 SET status = 'failed', last_error = $2, last_error_at = $3, incident_at = $3 \
                 WHERE check_name = $1",
                check,
                error,
                now,
            )
            .execute(&mut *tx)
            .await?;
            notice::notify_admins(&mut tx, &check, &Notice::BackupOverdue(job, hours)).await?;
            tracing::warn!(check, hours, "backup overdue");
        }
        tx.commit().await?;
    }
    Ok(())
}
