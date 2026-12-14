//! Housekeeping (a loop on `BackgroundTasks`, every 30 seconds):
//!
//! * queued jobs past `expires_at` become `expired` for good, with a
//!   `printing.job_updated` event (open apps update) and a notification to
//!   whoever asked ("Not printed: the printer was off"). Reads already show
//!   them as expired and the agent can no longer claim them; this only makes
//!   it final and tells people.
//! * jobs sent to the agent that got no result within ten minutes (the
//!   agent's computer went away mid-print) become `failed`, so they do not
//!   look in progress forever; their creator is told;
//! * labels of finished jobs older than seven days are cleared (the job row
//!   stays, the ZPL goes).

use std::time::Duration;

use thuis_db::SystemDb;
use tokio_util::sync::CancellationToken;

use super::jobs::JobStatus;
use super::record;
use crate::error::Result;

/// How often the sweep runs.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(30);

/// What one sweep did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    /// Jobs marked expired.
    pub expired: usize,
    /// Sent jobs marked failed for lack of a result.
    pub unanswered: usize,
    /// Labels cleared.
    pub cleared: u64,
}

/// Runs [`sweep`] every [`SWEEP_INTERVAL`] until `cancel` fires.
pub(crate) async fn run(db: SystemDb, cancel: CancellationToken) {
    let mut tick =
        tokio::time::interval_at(tokio::time::Instant::now() + SWEEP_INTERVAL, SWEEP_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            _ = tick.tick() => match sweep(&db).await {
                Ok(swept) if swept != Swept::default() => {
                    tracing::info!(
                        expired = swept.expired,
                        unanswered = swept.unanswered,
                        cleared = swept.cleared,
                        "print jobs swept"
                    );
                }
                Ok(_) => {}
                Err(err) => tracing::warn!(error = %err, "print job sweep failed"),
            },
        }
    }
}

/// One sweep (system context), in one transaction.
pub async fn sweep(db: &SystemDb) -> Result<Swept> {
    let mut tx = db.begin().await?;
    let expired = sqlx::query!(
        "UPDATE printing.print_jobs SET status = 'expired', finished_at = now() \
         WHERE status = 'queued' AND expires_at <= now() \
         RETURNING id, space_id, created_by"
    )
    .fetch_all(&mut *tx)
    .await?;
    for job in &expired {
        record::event(&mut tx, job.space_id, job.id, JobStatus::Expired).await?;
        record::notify(
            &mut tx,
            record::EXPIRED,
            job.created_by,
            job.space_id,
            job.id,
        )
        .await?;
    }
    let unanswered = sqlx::query!(
        "UPDATE printing.print_jobs \
         SET status = 'failed', finished_at = now(), \
             error = 'The print agent did not report back.' \
         WHERE status = 'sent' AND sent_at < now() - interval '10 minutes' \
         RETURNING id, space_id, created_by"
    )
    .fetch_all(&mut *tx)
    .await?;
    for job in &unanswered {
        record::event(&mut tx, job.space_id, job.id, JobStatus::Failed).await?;
        record::notify(
            &mut tx,
            record::FAILED,
            job.created_by,
            job.space_id,
            job.id,
        )
        .await?;
    }
    let cleared = sqlx::query!(
        "UPDATE printing.print_jobs SET payload = NULL \
         WHERE payload IS NOT NULL \
           AND status IN ('printed', 'failed', 'expired', 'cancelled') \
           AND created_at < now() - interval '7 days'"
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(Swept {
        expired: expired.len(),
        unanswered: unanswered.len(),
        cleared,
    })
}
