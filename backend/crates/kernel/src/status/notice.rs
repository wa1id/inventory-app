//! What the admin is told when a check goes wrong and when it is fine again.
//!
//! Notifications carry a stable `kind` plus `data`; the iOS app localizes
//! them (Dutch and English) from those. `title` and `body` are the English
//! fallback, in plain words.
//!
//! | kind | data | when |
//! |---|---|---|
//! | `system.backup_failed` | `check`, `job` | a backup run reported a failure |
//! | `system.backup_overdue` | `check`, `job`, `hours` | no successful run for `hours` |
//! | `system.backup_recovered` | `check`, `job` | the first success after either |
//! | `system.storage_low` | `check`, `free_percent` | under 10 % free for files |
//! | `system.storage_recovered` | `check`, `free_percent` | enough space again |
//!
//! APNs: `loc-key` = the kind, `loc-args` = `data.loc_args` (`[job]` for
//! backups, `[hours]` added for overdue, `[free_percent]` for storage).

use serde_json::{Value, json};
use thuis_db::SystemTx;

use super::backup::BackupJob;
use crate::error::Result;
use crate::notifications::{self, NewNotification};

/// One admin notification.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// A backup run failed.
    BackupFailed(BackupJob),
    /// No successful run for this many hours.
    BackupOverdue(BackupJob, i64),
    /// Successful again.
    BackupRecovered(BackupJob),
    /// Little free space for files (percent free).
    StorageLow(f64),
    /// Enough free space again (percent free).
    StorageRecovered(f64),
}

impl Notice {
    /// The stable kind clients switch on.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::BackupFailed(_) => "system.backup_failed",
            Self::BackupOverdue(..) => "system.backup_overdue",
            Self::BackupRecovered(_) => "system.backup_recovered",
            Self::StorageLow(_) => "system.storage_low",
            Self::StorageRecovered(_) => "system.storage_recovered",
        }
    }

    /// English title.
    pub fn title(&self) -> &'static str {
        match self {
            Self::BackupFailed(_) => "Backup failed",
            Self::BackupOverdue(..) => "Backup overdue",
            Self::BackupRecovered(_) => "Backups are working again",
            Self::StorageLow(_) => "Storage almost full",
            Self::StorageRecovered(_) => "Storage is fine again",
        }
    }

    /// English body.
    pub fn body(&self) -> String {
        match self {
            Self::BackupFailed(job) => job.failed_text().to_owned(),
            Self::BackupOverdue(job, hours) => {
                format!("No {} has finished in the last {hours} hours.", job.label())
            }
            Self::BackupRecovered(job) => format!("The {} worked again.", job.label()),
            Self::StorageLow(_) => "Less than 10% of the space for files is free.".to_owned(),
            Self::StorageRecovered(_) => "There is enough free space for files again.".to_owned(),
        }
    }

    /// Data for the app (and APNs `loc-args`).
    pub fn data(&self, check: &str) -> Value {
        match self {
            Self::BackupFailed(job) | Self::BackupRecovered(job) => json!({
                "check": check, "job": job.as_str(), "loc_args": [job.as_str()],
            }),
            Self::BackupOverdue(job, hours) => json!({
                "check": check, "job": job.as_str(), "hours": hours,
                "loc_args": [job.as_str(), hours.to_string()],
            }),
            Self::StorageLow(free) | Self::StorageRecovered(free) => json!({
                "check": check, "free_percent": free, "loc_args": [format!("{free:.1}")],
            }),
        }
    }

    /// APNs `loc-args`, in order (the same list as `data.loc_args`).
    pub fn loc_args(&self) -> Vec<String> {
        match self {
            Self::BackupFailed(job) | Self::BackupRecovered(job) => vec![job.as_str().to_owned()],
            Self::BackupOverdue(job, hours) => vec![job.as_str().to_owned(), hours.to_string()],
            Self::StorageLow(free) | Self::StorageRecovered(free) => vec![format!("{free:.1}")],
        }
    }
}

/// Tells every active admin through the events area's
/// [`notifications::notify_admins`] (its delivery worker pushes them).
pub(crate) async fn notify_admins(tx: &mut SystemTx, check: &str, notice: &Notice) -> Result<u64> {
    let body = notice.body();
    let admins = notifications::notify_admins(
        tx,
        &NewNotification::new(notice.kind(), notice.title())
            .body(&body)
            .loc_args(notice.loc_args())
            .data(notice.data(check)),
    )
    .await?;
    tracing::info!(check, kind = notice.kind(), admins, "admin notified");
    Ok(admins)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_words_and_stable_kinds() {
        let n = Notice::BackupOverdue(BackupJob::Offsite, 26);
        assert_eq!(n.kind(), "system.backup_overdue");
        assert_eq!(
            n.body(),
            "No off-site backup has finished in the last 26 hours."
        );
        assert_eq!(
            n.data("backup.offsite")["loc_args"],
            json!(["offsite", "26"])
        );
        assert_eq!(
            Notice::BackupFailed(BackupJob::RestoreTest).body(),
            "The weekly restore test did not pass."
        );
        assert_eq!(
            Notice::BackupRecovered(BackupJob::Dump).body(),
            "The database backup worked again."
        );
        assert_eq!(
            Notice::StorageLow(7.34).data("storage.files")["loc_args"],
            json!(["7.3"])
        );
    }
}
