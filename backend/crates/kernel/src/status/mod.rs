//! System status: the health checks on the console's System page
//! (`core.system_status`), admin only.
//!
//! **Owner: platform workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! | Check | Written by | Alerts the admin |
//! |---|---|---|
//! | `backup.dump`, `backup.predump`, `backup.offsite`, `backup.check`, `backup.restore_test` | thuis-backup's reports ([`backup::ingest`]); the watchdog for `offsite` (26 h) and `dump` (7 h) | yes |
//! | `storage.files` | free space under `THUIS_FILES_DIR` (warning under 10 %) | yes |
//! | `storage.database` | database size | no |
//! | `files.gc` | file garbage collection | no |
//! | `render.pdfium` | `thuis serve` at start-up (`bins/thuis/src/render_check.rs`): whether PDF return labels can be rendered | no |
//!
//! **Incidents.** A check with alerts opens an incident when it goes
//! `failed` or `warning` (`incident_at` is set and the admin is notified
//! once), stays in it through further failures (no repeats, not every hour),
//! and closes it on the next `ok` (a recovery notification). See
//! [`notice`] for the notification kinds.
//!
//! **Other areas** record their own checks from kernel code with [`record`]
//! (a `SystemTx`; no alerts) or [`record_with_alerts`].
//!
//! Every 15 minutes (first run a minute after start-up) a background loop
//! measures storage and runs the backup watchdog.

pub mod backup;
pub mod notice;

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use thuis_db::{Database, ScopedTx, SystemTx};
use utoipa::ToSchema;

use self::notice::Notice;
use crate::actor::Actor;
use crate::boot::Boot;
use crate::clock::SharedClock;
use crate::error::{Error, Result};
use crate::permission::Permission;

/// Permissions the platform area checks. Only agent scope so far: the backup
/// container's token (`thuis admin agent-token --scope system.backup_report`).
/// Files, links and settings follow space roles and need none. Listed in
/// `authz::kernel_permissions()`; the sync takes this description over the
/// generic one it gives `AGENT_SCOPES` (it deduplicates by key, kernel lists
/// first).
pub const PERMISSIONS: &[Permission] = &[Permission::new(
    BACKUP_REPORT,
    "Report backup runs (the backup container's agent token)",
)];

/// The agent scope of thuis-backup's token.
pub const BACKUP_REPORT: &str = "system.backup_report";

/// The state of one check.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    /// Healthy.
    Ok,
    /// Not seen yet.
    Unknown,
    /// Needs attention soon.
    Warning,
    /// Broken.
    Failed,
}

impl CheckStatus {
    /// The value stored in `core.system_status.status`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Unknown => "unknown",
            Self::Warning => "warning",
            Self::Failed => "failed",
        }
    }

    /// Whether this status opens (or keeps) an incident.
    pub fn is_bad(self) -> bool {
        matches!(self, Self::Warning | Self::Failed)
    }
}

impl FromStr for CheckStatus {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        match s {
            "ok" => Ok(Self::Ok),
            "unknown" => Ok(Self::Unknown),
            "warning" => Ok(Self::Warning),
            "failed" => Ok(Self::Failed),
            other => Err(Error::internal(format!("unknown check status {other:?}"))),
        }
    }
}

/// The worst status of `statuses` (`failed` > `warning` > `unknown` > `ok`),
/// `unknown` when there are none.
pub fn overall(statuses: impl IntoIterator<Item = CheckStatus>) -> CheckStatus {
    statuses.into_iter().max().unwrap_or(CheckStatus::Unknown)
}

/// What an incident does when a check reports `status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transition {
    /// Healthy, unhealthy, or unknown: nothing to tell.
    Unchanged,
    /// It just went wrong: open an incident and tell the admin.
    Opened,
    /// It is fine again: close the incident and tell the admin.
    Recovered,
}

/// The incident rule: open on the first bad status, close on `ok`, nothing
/// in between (and `unknown` changes nothing).
pub fn transition(incident_open: bool, status: CheckStatus) -> Transition {
    match (incident_open, status) {
        (false, s) if s.is_bad() => Transition::Opened,
        (true, CheckStatus::Ok) => Transition::Recovered,
        _ => Transition::Unchanged,
    }
}

/// Whether a check whose last success was `last_ok_at` (or that has never
/// succeeded and was first watched at `since`) is older than `max_age`.
pub fn overdue(
    last_ok_at: Option<DateTime<Utc>>,
    since: DateTime<Utc>,
    max_age: Duration,
    now: DateTime<Utc>,
) -> bool {
    now - last_ok_at.unwrap_or(since) > max_age
}

/// One measurement of a check.
#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    /// The result.
    pub status: CheckStatus,
    /// Why it is not ok (kept as `last_error`).
    pub error: Option<String>,
    /// Facts for the System page (a JSON object; no secrets).
    pub details: serde_json::Value,
    /// When it was measured or the run finished.
    pub at: DateTime<Utc>,
}

/// A locked `core.system_status` row.
#[derive(Debug, Clone)]
pub(crate) struct CheckRow {
    pub(crate) last_run_at: Option<DateTime<Utc>>,
    pub(crate) last_ok_at: Option<DateTime<Utc>>,
    pub(crate) details: serde_json::Value,
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) incident_at: Option<DateTime<Utc>>,
}

/// Creates the row if needed (first seen at `now`) and locks it.
pub(crate) async fn lock_row(
    tx: &mut SystemTx,
    check: &str,
    now: DateTime<Utc>,
) -> Result<CheckRow> {
    sqlx::query!(
        "INSERT INTO core.system_status (check_name, created_at) VALUES ($1, $2) \
         ON CONFLICT (check_name) DO NOTHING",
        check,
        now,
    )
    .execute(&mut **tx)
    .await?;
    let row = sqlx::query_as!(
        CheckRow,
        "SELECT last_run_at, last_ok_at, details, created_at, incident_at \
         FROM core.system_status WHERE check_name = $1 FOR UPDATE",
        check,
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(row)
}

/// Writes `observation` to a locked row; with `alerts` (on open, on
/// recovery), runs the incident rule and notifies the admins.
pub(crate) async fn apply(
    tx: &mut SystemTx,
    check: &str,
    row: &CheckRow,
    observation: &Observation,
    alerts: Option<&(Notice, Notice)>,
    now: DateTime<Utc>,
) -> Result<Transition> {
    let change = match alerts {
        Some(_) => transition(row.incident_at.is_some(), observation.status),
        None => Transition::Unchanged,
    };
    let incident_at = match change {
        Transition::Opened => Some(now),
        Transition::Recovered => None,
        Transition::Unchanged => row.incident_at,
    };
    let ok = observation.status == CheckStatus::Ok;
    sqlx::query!(
        "UPDATE core.system_status \
         SET status = $2, last_run_at = $3, \
             last_ok_at = CASE WHEN $4 THEN $3 ELSE last_ok_at END, \
             last_error = coalesce($5, last_error), \
             last_error_at = CASE WHEN $5::text IS NULL THEN last_error_at ELSE $3 END, \
             details = $6, incident_at = $7 \
         WHERE check_name = $1",
        check,
        observation.status.as_str(),
        observation.at,
        ok,
        observation.error,
        observation.details,
        incident_at,
    )
    .execute(&mut **tx)
    .await?;
    if let Some((opened, recovered)) = alerts {
        match change {
            Transition::Opened => {
                notice::notify_admins(tx, check, opened).await?;
            }
            Transition::Recovered => {
                notice::notify_admins(tx, check, recovered).await?;
            }
            Transition::Unchanged => {}
        }
    }
    Ok(change)
}

/// Records a check result from kernel code (no admin alerts).
pub async fn record(tx: &mut SystemTx, check: &str, observation: &Observation) -> Result<()> {
    let row = lock_row(tx, check, observation.at).await?;
    apply(tx, check, &row, observation, None, observation.at).await?;
    Ok(())
}

/// Records a check result and alerts the admin once per incident:
/// `alerts.0` when it goes wrong, `alerts.1` when it is fine again.
pub async fn record_with_alerts(
    tx: &mut SystemTx,
    check: &str,
    observation: &Observation,
    alerts: &(Notice, Notice),
    now: DateTime<Utc>,
) -> Result<Transition> {
    let row = lock_row(tx, check, now).await?;
    apply(tx, check, &row, observation, Some(alerts), now).await
}

/// One check on the System page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct CheckReport {
    /// `backup.offsite`, `storage.files`, ...
    pub check: String,
    /// Current state.
    pub status: CheckStatus,
    /// Last time it ran or reported.
    pub last_run_at: Option<DateTime<Utc>>,
    /// Last time it was ok.
    pub last_ok_at: Option<DateTime<Utc>>,
    /// The most recent error (kept after a recovery).
    pub last_error: Option<String>,
    /// When that error was seen.
    pub last_error_at: Option<DateTime<Utc>>,
    /// Since when the admin has been told it is not ok (`null` when fine).
    pub incident_since: Option<DateTime<Utc>>,
    /// Facts: sizes, snapshot ids, free space.
    pub details: serde_json::Value,
    /// Last change of this row.
    pub updated_at: DateTime<Utc>,
}

/// `GET /api/v1/system/status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SystemStatus {
    /// The worst status of all checks (`unknown` when there are none).
    pub overall: CheckStatus,
    /// Every check, by name.
    pub checks: Vec<CheckReport>,
}

/// Every check, for the admin.
pub async fn read(tx: &mut ScopedTx, actor: &Actor) -> Result<SystemStatus> {
    actor.require_admin()?;
    let rows = sqlx::query!(
        "SELECT check_name, status, last_run_at, last_ok_at, last_error, last_error_at, \
                incident_at, details, updated_at \
         FROM core.system_status ORDER BY check_name"
    )
    .fetch_all(&mut **tx)
    .await?;
    let checks = rows
        .into_iter()
        .map(|r| {
            Ok(CheckReport {
                check: r.check_name,
                status: r.status.parse()?,
                last_run_at: r.last_run_at,
                last_ok_at: r.last_ok_at,
                last_error: r.last_error,
                last_error_at: r.last_error_at,
                incident_since: r.incident_at,
                details: r.details,
                updated_at: r.updated_at,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(SystemStatus {
        overall: overall(checks.iter().map(|c| c.status)),
        checks,
    })
}

/// Below this share of free space the files check warns.
pub const DISK_WARN_PERCENT: f64 = 10.0;

/// Free space on the filesystem holding `path` (`storage.files`).
pub fn disk_observation(path: &Path, now: DateTime<Utc>) -> Observation {
    match rustix::fs::statvfs(path) {
        Ok(s) => {
            let total = s.f_blocks.saturating_mul(s.f_frsize);
            let free = s.f_bavail.saturating_mul(s.f_frsize);
            disk_status(total, free, now)
        }
        Err(e) => Observation {
            status: CheckStatus::Failed,
            error: Some(format!("cannot read free space: {e}")),
            details: serde_json::json!({}),
            at: now,
        },
    }
}

/// The disk rule, for given totals.
pub fn disk_status(total_bytes: u64, free_bytes: u64, now: DateTime<Utc>) -> Observation {
    #[allow(clippy::cast_precision_loss)] // a percentage; precision far beyond need
    let percent = if total_bytes == 0 {
        0.0
    } else {
        free_bytes as f64 * 100.0 / total_bytes as f64
    };
    let percent = (percent * 10.0).round() / 10.0;
    let low = percent < DISK_WARN_PERCENT;
    Observation {
        status: if low {
            CheckStatus::Warning
        } else {
            CheckStatus::Ok
        },
        error: low.then(|| format!("only {percent:.1}% of the space for files is free")),
        details: serde_json::json!({
            "total_bytes": total_bytes,
            "free_bytes": free_bytes,
            "free_percent": percent,
        }),
        at: now,
    }
}

/// Measures storage and runs the backup watchdog once (what the loop does
/// every 15 minutes).
pub async fn run_checks(db: &Database, files_dir: &Path, now: DateTime<Utc>) -> Result<()> {
    let system = db.system();

    let disk = {
        let dir = files_dir.to_path_buf();
        tokio::task::spawn_blocking(move || disk_observation(&dir, now))
            .await
            .map_err(|e| Error::internal(format!("disk check task: {e}")))?
    };
    let free = disk.details["free_percent"].as_f64().unwrap_or_default();
    let mut tx = system.begin().await?;
    record_with_alerts(
        &mut tx,
        "storage.files",
        &disk,
        &(Notice::StorageLow(free), Notice::StorageRecovered(free)),
        now,
    )
    .await?;
    tx.commit().await?;

    let mut tx = system.begin().await?;
    let size = sqlx::query_scalar!(r#"SELECT pg_database_size(current_database()) AS "bytes!""#)
        .fetch_one(&mut *tx)
        .await;
    let observation = match size {
        Ok(bytes) => Observation {
            status: CheckStatus::Ok,
            error: None,
            details: serde_json::json!({ "bytes": bytes }),
            at: now,
        },
        Err(e) => Observation {
            status: CheckStatus::Failed,
            error: Some(format!("cannot read the database size: {e}")),
            details: serde_json::json!({}),
            at: now,
        },
    };
    record(&mut tx, "storage.database", &observation).await?;
    tx.commit().await?;

    backup::watchdog(&system, now).await
}

/// How often the checks run.
pub const CHECK_INTERVAL: StdDuration = StdDuration::from_secs(15 * 60);
/// Delay before the first run after start-up.
pub const FIRST_CHECK_DELAY: StdDuration = StdDuration::from_secs(60);

/// Start-up hook: the check loop.
pub(crate) async fn start(boot: &mut Boot<'_>) -> Result<()> {
    let db = boot.db.clone();
    let clock: SharedClock = boot.clock.clone();
    let files_dir: PathBuf = boot.config.storage.files_dir.clone();
    let cancel = boot.tasks.cancellation();
    boot.tasks.spawn("status.checks", async move {
        let mut delay = FIRST_CHECK_DELAY;
        loop {
            tokio::select! {
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(delay) => {}
            }
            delay = CHECK_INTERVAL;
            if let Err(err) = run_checks(&db, &files_dir, clock.now()).await {
                tracing::warn!(error = %err, "system checks failed");
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn at(h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 13, h, 0, 0)
            .single()
            .unwrap()
    }

    #[test]
    fn incidents_open_once_and_close_on_ok() {
        use CheckStatus::{Failed, Ok, Unknown, Warning};
        assert_eq!(transition(false, Failed), Transition::Opened);
        assert_eq!(transition(false, Warning), Transition::Opened);
        assert_eq!(transition(true, Failed), Transition::Unchanged);
        assert_eq!(transition(true, Warning), Transition::Unchanged);
        assert_eq!(transition(true, Ok), Transition::Recovered);
        assert_eq!(transition(false, Ok), Transition::Unchanged);
        assert_eq!(transition(false, Unknown), Transition::Unchanged);
        assert_eq!(transition(true, Unknown), Transition::Unchanged);
    }

    #[test]
    fn overdue_counts_from_the_last_success_or_first_sight() {
        let limit = Duration::hours(26);
        assert!(!overdue(
            Some(at(0)),
            at(0),
            limit,
            at(0) + Duration::hours(26)
        ));
        assert!(overdue(
            Some(at(0)),
            at(0),
            limit,
            at(0) + Duration::hours(26) + Duration::seconds(1)
        ));
        // Never succeeded: from when it was first watched.
        assert!(!overdue(None, at(5), limit, at(5) + Duration::hours(25)));
        assert!(overdue(None, at(5), limit, at(5) + Duration::hours(27)));
    }

    #[test]
    fn overall_is_the_worst() {
        use CheckStatus::{Failed, Ok, Unknown, Warning};
        assert_eq!(overall([]), Unknown);
        assert_eq!(overall([Ok, Ok]), Ok);
        assert_eq!(overall([Ok, Unknown]), Unknown);
        assert_eq!(overall([Ok, Warning, Unknown]), Warning);
        assert_eq!(overall([Warning, Failed, Ok]), Failed);
        assert_eq!("warning".parse::<CheckStatus>().unwrap(), Warning);
    }

    #[test]
    fn warns_under_ten_percent_free() {
        let ok = disk_status(1000, 100, at(1));
        assert_eq!(ok.status, CheckStatus::Ok);
        let low = disk_status(1000, 99, at(1));
        assert_eq!(low.status, CheckStatus::Warning);
        assert_eq!(low.details["free_percent"], 9.9);
        assert!(low.error.unwrap().contains("9.9%"));
        assert_eq!(disk_status(0, 0, at(1)).status, CheckStatus::Warning);
        let real = disk_observation(&std::env::temp_dir(), at(1));
        assert_ne!(real.status, CheckStatus::Failed, "{:?}", real.error);
    }
}
