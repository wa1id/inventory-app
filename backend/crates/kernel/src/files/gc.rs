//! File garbage collection, hourly, as the system identity
//! ([`acting::system`]: `core.files` has no system policy, and the system
//! identity's admin context sees every space).
//!
//! 1. Rows soft-deleted more than [`RETENTION_DAYS`] days ago, and every row
//!    of a space soft-deleted that long ago, are deleted (one by one, so a
//!    row a module still restricts does not block the rest). The events
//!    area's daily purge (`jobs::purge`) then removes the empty space.
//! 2. Every blob on disk that no row references is deleted. Rows soft-deleted
//!    within the last 30 days still reference their blob, so a delete can be
//!    undone by the admin for that long.
//! 3. Temp files of uploads that died more than a day ago are deleted.
//!
//! **The race with uploads.** An upload of content X stages a temp file, then,
//! in its transaction, takes X's advisory lock, inserts its row and moves the
//! temp file into place; the lock is held until it commits. For each
//! candidate blob, GC opens its own transaction, *tries* X's lock (skipping X
//! when an upload holds it), re-checks the references (now seeing every
//! committed upload), deletes the blob, and commits. Either GC finished
//! first, so the upload finds no blob and moves its own temp file into
//! place, or the upload committed first, so GC sees its row and keeps the
//! blob. The candidate list itself may be stale; only the locked re-check
//! decides.

use std::collections::HashSet;
use std::time::{Duration as StdDuration, SystemTime};

use serde::Serialize;
use thuis_db::Database;

use super::store::{self, ContentHash, FileStore};
use crate::acting;
use crate::boot::Boot;
use crate::clock::SharedClock;
use crate::error::{Error, Result};
use crate::status::{self, CheckStatus, Observation};

/// How long a soft-deleted file keeps its row and blob.
pub const RETENTION_DAYS: i32 = 30;
/// How often garbage collection runs.
pub const INTERVAL: StdDuration = StdDuration::from_secs(60 * 60);
/// Delay before the first run after start-up.
pub const FIRST_RUN_DELAY: StdDuration = StdDuration::from_secs(5 * 60);
/// Temp files older than this are leftovers of crashed uploads.
pub const TEMP_MAX_AGE: StdDuration = StdDuration::from_secs(24 * 60 * 60);

/// What one run did (also stored as the `files.gc` check's details).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GcReport {
    /// Rows deleted for good (soft-deleted more than 30 days ago).
    pub purged_rows: u64,
    /// Rows that could not be deleted (a module still restricts them).
    pub purge_failures: u64,
    /// Blobs on disk before the sweep.
    pub blobs: u64,
    /// Their total size.
    pub bytes: u64,
    /// Blobs deleted.
    pub removed_blobs: u64,
    /// Their total size.
    pub removed_bytes: u64,
    /// Candidates skipped because an upload of the same content was running.
    pub busy: u64,
    /// Candidates kept because a row referenced them after all.
    pub kept: u64,
    /// Temp files of crashed uploads deleted.
    pub removed_temp_files: u64,
}

/// The outcome for one blob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    /// No row references it; deleted.
    Removed,
    /// A row references it; kept.
    Referenced,
    /// An upload of the same content holds its lock; try again next run.
    Busy,
}

/// Deletes `hash`'s blob if no live (or recently deleted) row references it,
/// under the content's lock. Kernel-internal.
pub async fn sweep_blob(db: &Database, store: &FileStore, hash: &ContentHash) -> Result<Sweep> {
    let mut tx = db.scoped(acting::system()).begin().await?;
    if !store::try_lock(&mut tx, hash).await? {
        return Ok(Sweep::Busy);
    }
    let referenced = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM core.files
               WHERE sha256 = $1
                 AND (deleted_at IS NULL OR deleted_at > now() - make_interval(days => $2))
           ) AS "referenced!""#,
        hash.as_bytes().as_slice(),
        RETENTION_DAYS,
    )
    .fetch_one(&mut *tx)
    .await?;
    if referenced {
        tx.commit().await?;
        return Ok(Sweep::Referenced);
    }
    let blob_store = store.clone();
    let target = *hash;
    tokio::task::spawn_blocking(move || blob_store.remove_blob(&target))
        .await
        .map_err(|e| Error::internal(format!("gc task: {e}")))?
        .map_err(|e| Error::internal(format!("file store: could not delete a blob: {e}")))?;
    // Committing releases the lock only after the blob is gone.
    tx.commit().await?;
    Ok(Sweep::Removed)
}

async fn purge_rows(db: &Database, report: &mut GcReport) -> Result<()> {
    let scoped = db.scoped(acting::system());
    let mut tx = scoped.begin().await?;
    let ids = sqlx::query_scalar!(
        "SELECT f.id FROM core.files f \
         WHERE f.deleted_at < now() - make_interval(days => $1) \
            OR EXISTS (SELECT 1 FROM core.spaces s \
                       WHERE s.id = f.space_id AND s.deleted_at < now() - make_interval(days => $1))",
        RETENTION_DAYS,
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    for id in ids {
        let mut tx = scoped.begin().await?;
        let deleted = sqlx::query!(
            "DELETE FROM core.files f WHERE f.id = $1 \
               AND (f.deleted_at < now() - make_interval(days => $2) \
                    OR EXISTS (SELECT 1 FROM core.spaces s \
                               WHERE s.id = f.space_id \
                                 AND s.deleted_at < now() - make_interval(days => $2)))",
            id,
            RETENTION_DAYS,
        )
        .execute(&mut *tx)
        .await;
        match deleted {
            Ok(done) => {
                tx.commit().await?;
                report.purged_rows += done.rows_affected();
            }
            Err(err) => {
                tracing::warn!(file = %id, error = %err, "could not purge a deleted file");
                report.purge_failures += 1;
            }
        }
    }
    Ok(())
}

async fn referenced(db: &Database) -> Result<HashSet<ContentHash>> {
    let mut tx = db.scoped(acting::system()).begin().await?;
    let rows = sqlx::query_scalar!(
        "SELECT DISTINCT sha256 FROM core.files \
         WHERE deleted_at IS NULL OR deleted_at > now() - make_interval(days => $1)",
        RETENTION_DAYS,
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows
        .iter()
        .filter_map(|bytes| ContentHash::from_slice(bytes))
        .collect())
}

/// One full run: purge, sweep, temp clean-up. Kernel-internal (the loop and
/// tests call it).
pub async fn run_once(db: &Database, store: &FileStore) -> Result<GcReport> {
    let mut report = GcReport::default();
    purge_rows(db, &mut report).await?;
    let referenced = referenced(db).await?;

    let blob_store = store.clone();
    let blobs = tokio::task::spawn_blocking(move || blob_store.list_blobs())
        .await
        .map_err(|e| Error::internal(format!("gc task: {e}")))?
        .map_err(|e| Error::internal(format!("file store: could not list blobs: {e}")))?;
    report.blobs = u64::try_from(blobs.len()).unwrap_or(u64::MAX);
    report.bytes = blobs.iter().map(|(_, size)| size).sum();

    for (hash, size) in blobs {
        if referenced.contains(&hash) {
            continue;
        }
        match sweep_blob(db, store, &hash).await? {
            Sweep::Removed => {
                report.removed_blobs += 1;
                report.removed_bytes += size;
            }
            Sweep::Referenced => report.kept += 1,
            Sweep::Busy => report.busy += 1,
        }
    }

    let cutoff = SystemTime::now()
        .checked_sub(TEMP_MAX_AGE)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let blob_store = store.clone();
    report.removed_temp_files =
        tokio::task::spawn_blocking(move || blob_store.remove_stale_temp_files(cutoff))
            .await
            .map_err(|e| Error::internal(format!("gc task: {e}")))?
            .map_err(|e| Error::internal(format!("file store: could not clean temp files: {e}")))?;
    Ok(report)
}

async fn run_and_record(db: &Database, store: &FileStore, clock: &SharedClock) {
    let result = run_once(db, store).await;
    let now = clock.now();
    let observation = match &result {
        Ok(report) => {
            tracing::info!(?report, "file garbage collection done");
            Observation {
                status: CheckStatus::Ok,
                error: None,
                details: serde_json::to_value(report).unwrap_or_default(),
                at: now,
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "file garbage collection failed");
            Observation {
                status: CheckStatus::Failed,
                error: Some("file clean-up did not finish".to_owned()),
                details: serde_json::json!({}),
                at: now,
            }
        }
    };
    let recorded = async {
        let mut tx = db.system().begin().await?;
        status::record(&mut tx, "files.gc", &observation).await?;
        tx.commit().await?;
        Ok::<(), Error>(())
    };
    if let Err(err) = recorded.await {
        tracing::warn!(error = %err, "could not record the files.gc check");
    }
}

/// Spawns the hourly loop.
pub(crate) fn spawn(boot: &mut Boot<'_>, store: FileStore) {
    let db = boot.db.clone();
    let clock = boot.clock.clone();
    let cancel = boot.tasks.cancellation();
    boot.tasks.spawn("files.gc", async move {
        let mut delay = FIRST_RUN_DELAY;
        loop {
            tokio::select! {
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(delay) => {}
            }
            delay = INTERVAL;
            run_and_record(&db, &store, &clock).await;
        }
    });
}
