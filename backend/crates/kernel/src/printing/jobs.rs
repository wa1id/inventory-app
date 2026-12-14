//! Print jobs, as people (and modules acting for them) see them: submit,
//! read, cancel, and whether the printer is ready.
//!
//! Everything here runs as the person ([`ScopedDb`]): row-level security
//! decides which jobs they see, and the space check happens in Rust first so
//! errors can say why.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thuis_db::{ScopedDb, ScopedTx};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Hub, PRINT, raster, record, zpl};
use crate::access::{Access, Decision};
use crate::actor::Actor;
use crate::authz;
use crate::error::{Error, Result};

/// Where a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Waiting for the print agent (at most two minutes).
    Queued,
    /// The agent took it and is printing.
    Sent,
    /// The label came out.
    Printed,
    /// The agent could not print it.
    Failed,
    /// Nobody picked it up within two minutes; it will never print.
    Expired,
    /// Cancelled before the agent took it.
    Cancelled,
}

impl JobStatus {
    /// The value stored in `printing.print_jobs.status`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Sent => "sent",
            Self::Printed => "printed",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
        }
    }

    /// Whether nothing more will happen to the job.
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Queued | Self::Sent)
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
            "sent" => Self::Sent,
            "printed" => Self::Printed,
            "failed" => Self::Failed,
            "expired" => Self::Expired,
            "cancelled" => Self::Cancelled,
            other => return Err(Error::internal(format!("unknown job status {other:?}"))),
        })
    }
}

/// What kind of source a job was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceType {
    /// The built-in test label.
    Test,
    /// A PNG or JPEG image.
    Image,
    /// Raw ZPL (household admin only).
    Zpl,
}

impl SourceType {
    /// The value stored in `printing.print_jobs.source_type`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Image => "image",
            Self::Zpl => "zpl",
        }
    }
}

impl FromStr for SourceType {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "test" => Self::Test,
            "image" => Self::Image,
            "zpl" => Self::Zpl,
            other => return Err(Error::internal(format!("unknown source type {other:?}"))),
        })
    }
}

/// What to print. More kinds come later (Phase 3: `PdfCrop { file_id, page,
/// rect, rotation }`), so match with a wildcard arm.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Source {
    /// The test label (frame, "Thuis", the date), in the person's language.
    Test,
    /// A PNG or JPEG, scaled to fit the label and made black and white.
    Image(Vec<u8>),
    /// Raw ZPL, `^XA ... ^XZ`. Only the household admin may send it: ZPL
    /// can change printer settings for good.
    Zpl(String),
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Test => f.write_str("Test"),
            Self::Image(bytes) => write!(f, "Image({} bytes)", bytes.len()),
            Self::Zpl(zpl) => write!(f, "Zpl({} bytes)", zpl.len()),
        }
    }
}

impl Source {
    /// Its type.
    pub fn source_type(&self) -> SourceType {
        match self {
            Self::Test => SourceType::Test,
            Self::Image(_) => SourceType::Image,
            Self::Zpl(_) => SourceType::Zpl,
        }
    }

    fn content(&self) -> &[u8] {
        match self {
            Self::Test => &[],
            Self::Image(bytes) => bytes,
            Self::Zpl(zpl) => zpl.as_bytes(),
        }
    }
}

/// A request to print.
#[derive(Debug, Clone)]
pub struct PrintRequest {
    /// The space the job belongs to (the person needs editor there).
    pub space_id: Uuid,
    /// A specific printer, or `None` for the household's printer (the one
    /// seen most recently).
    pub printer_id: Option<Uuid>,
    /// What to print.
    pub source: Source,
    /// 1 to 5.
    pub copies: u8,
    /// From the `Idempotency-Key` header: one per tap. The same person
    /// sending the same key gets the same job back.
    pub idempotency_key: String,
}

/// A print job, as the apps see it (never the label data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrintJob {
    /// Job id.
    pub id: Uuid,
    /// The space it belongs to.
    pub space_id: Uuid,
    /// The printer it goes to.
    pub printer_id: Uuid,
    /// Where it is. A queued job past `expires_at` reads as `expired`.
    pub status: JobStatus,
    /// What it was made from.
    pub source_type: SourceType,
    /// Copies.
    pub copies: i16,
    /// What went wrong, for the console. Apps show plain words by `status`.
    pub error: Option<String>,
    /// Who asked for it.
    pub created_by: Uuid,
    /// When.
    pub created_at: DateTime<Utc>,
    /// After this a queued job never prints (two minutes after creation).
    pub expires_at: DateTime<Utc>,
    /// When the agent took it.
    pub sent_at: Option<DateTime<Utc>>,
    /// When it was printed, failed, expired or was cancelled.
    pub finished_at: Option<DateTime<Utc>>,
    /// Row version (the `ETag`).
    pub version: i32,
}

/// The outcome of [`submit`].
#[derive(Debug, Clone)]
pub struct Submitted {
    /// The job.
    pub job: PrintJob,
    /// True when the idempotency key matched an earlier request: nothing new
    /// was queued.
    pub replayed: bool,
}

/// Is a label printer ready? What the app shows on its Print button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrinterState {
    /// The agent is connected and the printer is fine: show "Print".
    Ready,
    /// The agent has not been heard from for 30 seconds: the computer the
    /// printer hangs on is off or offline.
    ComputerOff,
    /// The agent is there, but the printer is unplugged, off or paused.
    PrinterOff,
    /// No printer has ever been set up.
    NotSetUp,
}

/// What the agent last said about the printer's queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum QueueState {
    /// Ready and waiting.
    Idle,
    /// Printing something.
    Printing,
    /// The queue is stopped.
    Disabled,
    /// The printer is unplugged or switched off.
    Offline,
    /// The queue does not exist on that computer.
    NotFound,
    /// Not known (yet).
    Unknown,
}

impl QueueState {
    /// The value stored in `printing.printers.queue_state`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Printing => "printing",
            Self::Disabled => "disabled",
            Self::Offline => "offline",
            Self::NotFound => "not_found",
            Self::Unknown => "unknown",
        }
    }

    /// Whether a label sent now would print.
    pub fn is_ok(self) -> bool {
        matches!(self, Self::Idle | Self::Printing)
    }
}

impl FromStr for QueueState {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "idle" => Self::Idle,
            "printing" => Self::Printing,
            "disabled" => Self::Disabled,
            "offline" => Self::Offline,
            "not_found" => Self::NotFound,
            "unknown" => Self::Unknown,
            other => return Err(Error::internal(format!("unknown queue state {other:?}"))),
        })
    }
}

/// A printer, for the status line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrinterInfo {
    /// Printer id.
    pub id: Uuid,
    /// The name it was set up with ("Zebra").
    pub name: String,
    /// Model (`gk420d`).
    pub model: String,
    /// When its agent was last heard from.
    pub last_seen_at: Option<DateTime<Utc>>,
    /// What the agent last said about the queue.
    pub queue_state: QueueState,
}

/// `GET /api/v1/printing/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrinterStatus {
    /// Whether a label sent now prints.
    pub ready: bool,
    /// Why (stable code; the app turns it into plain words).
    pub state: PrinterState,
    /// The household's printer, if one is set up.
    pub printer: Option<PrinterInfo>,
}

/// The agent counts as connected for this long after its last heartbeat or
/// keep-alive (it sends one every 20 seconds).
pub const ONLINE_WINDOW_SECONDS: i32 = 30;

/// How many images are rendered at once, process-wide.
pub const IMAGE_RENDERS: usize = 2;
static RENDERING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(IMAGE_RENDERS);

/// Submits a print job for `actor` (the person or the module acting for
/// them): checks `printing.print` and editor rights in the space, renders the
/// label, queues it, records the audit entry and the event, and wakes the
/// print agent. Idempotent per person and key.
///
/// Access is checked before the label is rendered. Image rendering runs on
/// the blocking pool, [`IMAGE_RENDERS`] at a time.
pub async fn submit(
    db: &ScopedDb,
    actor: &Actor,
    hub: &Hub,
    now: DateTime<Utc>,
    request: PrintRequest,
) -> Result<Submitted> {
    actor.require_permission(PRINT)?;
    check_key(&request.idempotency_key)?;
    zpl::check_copies(request.copies)?;
    if matches!(request.source, Source::Zpl(_)) && !actor.is_admin() {
        return Err(Error::forbidden(
            "only the household admin can send printer commands",
        ));
    }
    let fingerprint = fingerprint(&request);

    // Same key again: the same job, without rendering anything.
    let mut tx = db.begin().await?;
    let earlier = by_key(&mut tx, actor.user_id(), &request.idempotency_key).await?;
    tx.commit().await?;
    if let Some(earlier) = earlier {
        return replay(earlier, &fingerprint);
    }

    // Who may print where comes before any rendering: someone who cannot
    // write the space (or names one that does not exist) costs no image
    // decoding.
    let mut tx = db.begin().await?;
    space_decision(&mut tx, actor, request.space_id, Access::Write).await?;
    choose_printer(&mut tx, request.printer_id).await?;
    tx.commit().await?;

    let payload = render(request.source.clone(), request.copies, actor.locale(), now).await?;

    // Checked again with the insert: access may have changed meanwhile.
    let mut tx = db.begin().await?;
    let decision = space_decision(&mut tx, actor, request.space_id, Access::Write).await?;
    let printer_id = choose_printer(&mut tx, request.printer_id).await?;
    let inserted = sqlx::query_as!(
        JobRow,
        r#"
        INSERT INTO printing.print_jobs
            (space_id, printer_id, source_type, copies, payload, idempotency_key, request_sha256)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        ON CONFLICT ON CONSTRAINT print_jobs_idempotency DO NOTHING
        RETURNING id, space_id, printer_id, status, source_type, copies, error, created_by,
                  created_at, expires_at, sent_at, finished_at, version, request_sha256
        "#,
        request.space_id,
        printer_id,
        request.source.source_type().as_str(),
        i16::from(request.copies),
        payload.as_bytes(),
        request.idempotency_key,
        &fingerprint[..],
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = inserted else {
        // A concurrent request with the same key won the race.
        let earlier = by_key(&mut tx, actor.user_id(), &request.idempotency_key).await?;
        tx.commit().await?;
        return match earlier {
            Some(earlier) => replay(earlier, &fingerprint),
            None => Err(Error::conflict(
                "this Idempotency-Key was already used for a print you can no longer see",
            )
            .reason("printing.key_reused")),
        };
    };
    let job = row.into_job()?;
    record::audit(
        &mut tx,
        "printing.job_created",
        job.space_id,
        job.id,
        decision == Decision::AllowedViaAdmin,
        serde_json::json!({
            "source_type": job.source_type,
            "copies": job.copies,
            "printer_id": job.printer_id,
        }),
    )
    .await?;
    record::event(&mut tx, job.space_id, job.id, JobStatus::Queued).await?;
    tx.commit().await?;
    hub.job_queued();
    tracing::info!(job = %job.id, space = %job.space_id, source = job.source_type.as_str(), "print job queued");
    Ok(Submitted {
        job,
        replayed: false,
    })
}

/// One job, if `actor` may see it (`printing.print` and viewer in its
/// space). Invisible and missing jobs are both 404.
pub async fn get(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<PrintJob> {
    actor.require_permission(PRINT)?;
    let mut tx = db.begin().await?;
    let row = by_id(&mut tx, id).await?;
    tx.commit().await?;
    row.ok_or_else(|| Error::not_found("print job"))?.into_job()
}

/// Cancels a job that is still queued (`printing.print` and editor in its
/// space). A job the agent already took cannot be called back: 409.
pub async fn cancel(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<PrintJob> {
    actor.require_permission(PRINT)?;
    let mut tx = db.begin().await?;
    let job = by_id(&mut tx, id)
        .await?
        .ok_or_else(|| Error::not_found("print job"))?
        .into_job()?;
    let decision = space_decision(&mut tx, actor, job.space_id, Access::Write).await?;
    let updated = sqlx::query_as!(
        JobRow,
        r#"
        UPDATE printing.print_jobs
        SET status = 'cancelled', finished_at = now()
        WHERE id = $1 AND status = 'queued' AND expires_at > now()
        RETURNING id, space_id, printer_id, status, source_type, copies, error, created_by,
                  created_at, expires_at, sent_at, finished_at, version, request_sha256
        "#,
        id,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = updated else {
        // Say where the job is now, not where it was when read above: the
        // agent may have taken it in between (READ COMMITTED sees that, and
        // by_id calls a queued job past its two minutes expired).
        let status = match by_id(&mut tx, id).await? {
            Some(now) => now.into_job()?.status,
            None => job.status,
        };
        return Err(Error::conflict(match status {
            JobStatus::Expired => "this label was not printed in time and will not print",
            JobStatus::Cancelled => "this label was already cancelled",
            _ => "this label already went to the printer",
        })
        .reason("printing.not_cancellable")
        .param("status", status.as_str()));
    };
    let job = row.into_job()?;
    record::audit(
        &mut tx,
        "printing.job_cancelled",
        job.space_id,
        job.id,
        decision == Decision::AllowedViaAdmin,
        serde_json::json!({}),
    )
    .await?;
    record::event(&mut tx, job.space_id, job.id, JobStatus::Cancelled).await?;
    tx.commit().await?;
    Ok(job)
}

/// Whether the household's printer (the one seen most recently) is ready.
pub async fn status(db: &ScopedDb, actor: &Actor) -> Result<PrinterStatus> {
    actor.require_permission(PRINT)?;
    let mut tx = db.begin().await?;
    let row = sqlx::query!(
        r#"
        SELECT id, name, model, last_seen_at, queue_state,
               coalesce(last_seen_at > now() - make_interval(secs => $1), false) AS "online!"
        FROM printing.printers
        ORDER BY last_seen_at DESC NULLS LAST, created_at
        LIMIT 1
        "#,
        f64::from(ONLINE_WINDOW_SECONDS),
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let Some(row) = row else {
        return Ok(PrinterStatus {
            ready: false,
            state: PrinterState::NotSetUp,
            printer: None,
        });
    };
    let queue_state: QueueState = row.queue_state.parse()?;
    let state = match (row.online, queue_state.is_ok()) {
        (false, _) => PrinterState::ComputerOff,
        (true, false) => PrinterState::PrinterOff,
        (true, true) => PrinterState::Ready,
    };
    Ok(PrinterStatus {
        ready: state == PrinterState::Ready,
        state,
        printer: Some(PrinterInfo {
            id: row.id,
            name: row.name,
            model: row.model,
            last_seen_at: row.last_seen_at,
            queue_state,
        }),
    })
}

/// A recent print job with the names the console shows next to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentJob {
    /// The job.
    pub job: PrintJob,
    /// Who asked for it (`None` when the reader may not see that person).
    pub created_by_name: Option<String>,
    /// The space it was printed for (`None` when not visible).
    pub space_name: Option<String>,
}

/// The newest print jobs `actor` may see (`printing.print`; row-level
/// security limits them to the spaces they can read, the admin sees all),
/// newest first. A queued job past its two minutes reads as expired.
pub async fn recent(db: &ScopedDb, actor: &Actor, limit: i64) -> Result<Vec<RecentJob>> {
    actor.require_permission(PRINT)?;
    let mut tx = db.begin().await?;
    let rows = sqlx::query!(
        r#"
        SELECT j.id, j.space_id, j.printer_id,
               CASE WHEN j.status = 'queued' AND j.expires_at <= now() THEN 'expired' ELSE j.status END AS "status!",
               j.source_type, j.copies, j.error, j.created_by, j.created_at, j.expires_at, j.sent_at,
               j.finished_at, j.version, j.request_sha256,
               u.display_name AS "created_by_name?", s.name AS "space_name?"
        FROM printing.print_jobs j
        LEFT JOIN core.users u ON u.id = j.created_by
        LEFT JOIN core.spaces s ON s.id = j.space_id
        ORDER BY j.id DESC
        LIMIT $1
        "#,
        limit.clamp(1, 200),
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    rows.into_iter()
        .map(|r| {
            let job = JobRow {
                id: r.id,
                space_id: r.space_id,
                printer_id: r.printer_id,
                status: r.status,
                source_type: r.source_type,
                copies: r.copies,
                error: r.error,
                created_by: r.created_by,
                created_at: r.created_at,
                expires_at: r.expires_at,
                sent_at: r.sent_at,
                finished_at: r.finished_at,
                version: r.version,
                request_sha256: r.request_sha256,
            }
            .into_job()?;
            Ok(RecentJob {
                job,
                created_by_name: r.created_by_name,
                space_name: r.space_name,
            })
        })
        .collect()
}

/// A printer and the print computer (agent session) that serves it, for
/// the console's Printing page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrinterConnection {
    /// The printer.
    pub printer: PrinterInfo,
    /// Its agent was heard from in the last [`ONLINE_WINDOW_SECONDS`].
    pub online: bool,
    /// The name the agent's credential was made with
    /// (`thuis admin agent-token --name ...`), if it still exists.
    pub computer_name: Option<String>,
    /// That credential is still valid (not signed out or expired).
    pub computer_signed_in: bool,
}

/// Every registered printer with its print computer, most recently seen
/// first (the admin only: it names agent credentials).
pub async fn connections(db: &ScopedDb, actor: &Actor) -> Result<Vec<PrinterConnection>> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let rows = sqlx::query!(
        r#"
        SELECT p.id, p.name, p.model, p.last_seen_at, p.queue_state,
               coalesce(p.last_seen_at > now() - make_interval(secs => $1), false) AS "online!",
               s.device_name AS "computer_name?",
               coalesce(s.revoked_at IS NULL AND (s.expires_at IS NULL OR s.expires_at > now()), false)
                   AS "computer_signed_in!"
        FROM printing.printers p
        LEFT JOIN core.sessions s ON s.id = p.agent_session_id
        ORDER BY p.last_seen_at DESC NULLS LAST, p.created_at
        "#,
        f64::from(ONLINE_WINDOW_SECONDS),
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    rows.into_iter()
        .map(|r| {
            Ok(PrinterConnection {
                printer: PrinterInfo {
                    id: r.id,
                    name: r.name,
                    model: r.model,
                    last_seen_at: r.last_seen_at,
                    queue_state: r.queue_state.parse()?,
                },
                online: r.online,
                computer_name: r.computer_name,
                computer_signed_in: r.computer_signed_in,
            })
        })
        .collect()
}

/// Renders `source` to ZPL (images on the blocking pool).
pub async fn render(
    source: Source,
    copies: u8,
    locale: &str,
    now: DateTime<Utc>,
) -> Result<String> {
    let zpl = match source {
        Source::Test => zpl::test_label(now, locale, copies)?,
        Source::Zpl(zpl) => zpl,
        Source::Image(bytes) => {
            // Decoding takes up to 256 MB and a CPU for a while; a few at a
            // time keep a burst of photos inside the container's memory.
            let _permit = RENDERING
                .acquire()
                .await
                .map_err(|e| Error::internal(format!("label rendering stopped: {e}")))?;
            tokio::task::spawn_blocking(move || {
                let bitmap = raster::image_to_bitmap(&bytes)?;
                zpl::graphic_label(&bitmap, copies)
            })
            .await
            .map_err(|e| Error::internal(format!("label rendering stopped: {e}")))??
        }
    };
    zpl::validate(zpl.as_bytes())?;
    Ok(zpl)
}

/// The Rust side of the access rule for `space`: admin, or `printing.print`
/// plus a high enough role ([`authz::require`]). Non-members and missing
/// spaces read the same; for the admin a missing (or deleted) space is 404.
async fn space_decision(
    tx: &mut ScopedTx,
    actor: &Actor,
    space_id: Uuid,
    needed: Access,
) -> Result<Decision> {
    let decision = authz::require(tx, actor, Some(PRINT), space_id, needed).await?;
    if decision == Decision::AllowedViaAdmin {
        let exists = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM core.spaces WHERE id = $1 AND deleted_at IS NULL) AS "exists!""#,
            space_id
        )
        .fetch_one(&mut **tx)
        .await?;
        if !exists {
            return Err(Error::not_found("space"));
        }
    }
    Ok(decision)
}

async fn choose_printer(tx: &mut ScopedTx, wanted: Option<Uuid>) -> Result<Uuid> {
    let found = match wanted {
        Some(id) => {
            sqlx::query_scalar!("SELECT id FROM printing.printers WHERE id = $1", id)
                .fetch_optional(&mut **tx)
                .await?
        }
        None => {
            sqlx::query_scalar!(
                "SELECT id FROM printing.printers \
                 ORDER BY last_seen_at DESC NULLS LAST, created_at LIMIT 1"
            )
            .fetch_optional(&mut **tx)
            .await?
        }
    };
    match (found, wanted) {
        (Some(id), _) => Ok(id),
        (None, Some(_)) => Err(Error::not_found("printer")),
        (None, None) => {
            Err(Error::conflict("no printer has been set up yet").reason("printing.no_printer"))
        }
    }
}

async fn by_key(tx: &mut ScopedTx, user_id: Uuid, key: &str) -> Result<Option<JobRow>> {
    Ok(sqlx::query_as!(
        JobRow,
        r#"
        SELECT id, space_id, printer_id,
               CASE WHEN status = 'queued' AND expires_at <= now() THEN 'expired' ELSE status END AS "status!",
               source_type, copies, error, created_by, created_at, expires_at, sent_at,
               finished_at, version, request_sha256
        FROM printing.print_jobs
        WHERE created_by = $1 AND idempotency_key = $2
        "#,
        user_id,
        key,
    )
    .fetch_optional(&mut **tx)
    .await?)
}

async fn by_id(tx: &mut ScopedTx, id: Uuid) -> Result<Option<JobRow>> {
    Ok(sqlx::query_as!(
        JobRow,
        r#"
        SELECT id, space_id, printer_id,
               CASE WHEN status = 'queued' AND expires_at <= now() THEN 'expired' ELSE status END AS "status!",
               source_type, copies, error, created_by, created_at, expires_at, sent_at,
               finished_at, version, request_sha256
        FROM printing.print_jobs
        WHERE id = $1
        "#,
        id,
    )
    .fetch_optional(&mut **tx)
    .await?)
}

fn replay(earlier: JobRow, fingerprint: &[u8; 32]) -> Result<Submitted> {
    if earlier.request_sha256 != fingerprint {
        return Err(Error::invalid(
            "this Idempotency-Key was already used for a different print; send a new key",
        )
        .reason("printing.key_reused"));
    }
    Ok(Submitted {
        job: earlier.into_job()?,
        replayed: true,
    })
}

/// 1-200 visible ASCII characters (a UUID per tap is typical).
fn check_key(key: &str) -> Result<()> {
    if (1..=200).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic()) {
        Ok(())
    } else {
        Err(Error::invalid(
            "the Idempotency-Key must be 1 to 200 visible ASCII characters",
        ))
    }
}

/// sha256 of what was asked for, so a reused key with another request is
/// refused rather than answered with the wrong job.
fn fingerprint(request: &PrintRequest) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"thuis.print.v1\n");
    hasher.update(request.space_id.as_bytes());
    hasher.update(request.printer_id.unwrap_or_default().as_bytes());
    hasher.update(request.source.source_type().as_str().as_bytes());
    hasher.update([request.copies]);
    hasher.update(Sha256::digest(request.source.content()));
    hasher.finalize().into()
}

/// A `printing.print_jobs` row as the queries above select it.
pub(crate) struct JobRow {
    pub(crate) id: Uuid,
    pub(crate) space_id: Uuid,
    pub(crate) printer_id: Uuid,
    pub(crate) status: String,
    pub(crate) source_type: String,
    pub(crate) copies: i16,
    pub(crate) error: Option<String>,
    pub(crate) created_by: Uuid,
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) expires_at: DateTime<Utc>,
    pub(crate) sent_at: Option<DateTime<Utc>>,
    pub(crate) finished_at: Option<DateTime<Utc>>,
    pub(crate) version: i32,
    pub(crate) request_sha256: Vec<u8>,
}

impl JobRow {
    pub(crate) fn into_job(self) -> Result<PrintJob> {
        Ok(PrintJob {
            id: self.id,
            space_id: self.space_id,
            printer_id: self.printer_id,
            status: self.status.parse()?,
            source_type: self.source_type.parse()?,
            copies: self.copies,
            error: self.error,
            created_by: self.created_by,
            created_at: self.created_at,
            expires_at: self.expires_at,
            sent_at: self.sent_at,
            finished_at: self.finished_at,
            version: self.version,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(source: Source, copies: u8) -> PrintRequest {
        PrintRequest {
            space_id: Uuid::from_u128(7),
            printer_id: None,
            source,
            copies,
            idempotency_key: "k".into(),
        }
    }

    #[test]
    fn the_fingerprint_covers_the_whole_request() {
        let a = fingerprint(&request(Source::Image(vec![1, 2, 3]), 1));
        assert_eq!(a, fingerprint(&request(Source::Image(vec![1, 2, 3]), 1)));
        assert_ne!(a, fingerprint(&request(Source::Image(vec![1, 2, 4]), 1)));
        assert_ne!(a, fingerprint(&request(Source::Image(vec![1, 2, 3]), 2)));
        assert_ne!(a, fingerprint(&request(Source::Test, 1)));
        let mut other_space = request(Source::Image(vec![1, 2, 3]), 1);
        other_space.space_id = Uuid::from_u128(8);
        assert_ne!(a, fingerprint(&other_space));
        // The key itself is not part of it.
        let mut other_key = request(Source::Image(vec![1, 2, 3]), 1);
        other_key.idempotency_key = "other".into();
        assert_eq!(a, fingerprint(&other_key));
    }

    #[test]
    fn keys_are_short_visible_ascii() {
        assert!(check_key("0193b4a0-7c2e-7d3e-9f00-1234567890ab").is_ok());
        assert!(check_key("").is_err());
        assert!(check_key("has space").is_err());
        assert!(check_key("ünïcode").is_err());
        assert!(check_key(&"x".repeat(201)).is_err());
    }

    #[test]
    fn statuses_and_states_round_trip() {
        for s in [
            "queued",
            "sent",
            "printed",
            "failed",
            "expired",
            "cancelled",
        ] {
            assert_eq!(s.parse::<JobStatus>().unwrap().as_str(), s);
        }
        for s in [
            "idle",
            "printing",
            "disabled",
            "offline",
            "not_found",
            "unknown",
        ] {
            assert_eq!(s.parse::<QueueState>().unwrap().as_str(), s);
        }
        assert!(JobStatus::Printed.is_final() && !JobStatus::Sent.is_final());
        assert!(QueueState::Idle.is_ok() && !QueueState::Offline.is_ok());
        assert_eq!(format!("{:?}", Source::Image(vec![0; 9])), "Image(9 bytes)");
    }

    #[tokio::test]
    async fn rendering_validates_and_runs_images_off_the_runtime() {
        let now = Utc::now();
        let test = render(Source::Test, 2, "nl", now).await.unwrap();
        assert!(test.ends_with("^PQ2\n^XZ\n"));
        assert!(matches!(
            render(Source::Zpl("hello".into()), 1, "nl", now).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            render(Source::Image(b"nope".to_vec()), 1, "nl", now).await,
            Err(Error::Invalid(_))
        ));
    }
}
