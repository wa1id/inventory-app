//! Audit rows, outbox events and notifications for print jobs, written in
//! the caller's transaction through the platform area's [`audit`], the
//! events area's [`events::emit`] and its [`notifications::notify`].

use serde_json::{Value, json};
use sqlx::PgConnection;
use thuis_db::ScopedTx;
use uuid::Uuid;

use super::jobs::JobStatus;
use crate::audit::{self, AuditEntry};
use crate::error::Result;
use crate::events::{self, NewEvent};
use crate::notifications::{self, NewNotification};

/// The event type the app's live view listens for.
pub const JOB_UPDATED: &str = "printing.job_updated";
/// The entity kind of a print job (audit rows, events).
pub const ENTITY: &str = "printing.job";

/// Records a person's action on a job ([`audit::record`]: no `RETURNING`,
/// members cannot read the audit log back).
pub(crate) async fn audit(
    tx: &mut ScopedTx,
    action: &str,
    space_id: Uuid,
    job_id: Uuid,
    via_admin: bool,
    details: Value,
) -> Result<()> {
    audit::record(
        tx,
        AuditEntry::new(action)
            .entity(ENTITY, job_id)
            .space(space_id)
            .details(details)
            .via_admin(via_admin),
    )
    .await
}

/// Announces a job's new status (`printing.job_updated`, payload
/// `{"status": ...}`), so open apps update live over SSE. Works as a person
/// (who must be able to write the space) and as system (the agent, the
/// sweep; the event then has no actor).
pub(crate) async fn event(
    conn: &mut PgConnection,
    space_id: Uuid,
    job_id: Uuid,
    status: JobStatus,
) -> Result<()> {
    events::emit(
        conn,
        &NewEvent::new(JOB_UPDATED)
            .in_space(space_id)
            .about(ENTITY, job_id)
            .payload(json!({ "status": status })),
    )
    .await?;
    Ok(())
}

/// What a person is told about their job. `kind` is the stable key the
/// app and APNs (`loc-key`) localize; title and body are the English
/// fallback.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Notice {
    pub(crate) kind: &'static str,
    pub(crate) title: &'static str,
    pub(crate) body: &'static str,
}

/// "Label printed".
pub(crate) const PRINTED: Notice = Notice {
    kind: "printing.job_printed",
    title: "Label printed",
    body: "Your label is ready at the printer.",
};

/// "The label didn't print".
pub(crate) const FAILED: Notice = Notice {
    kind: "printing.job_failed",
    title: "The label didn't print",
    body: "Check the printer and try again.",
};

/// "Not printed: the printer was off".
pub(crate) const EXPIRED: Notice = Notice {
    kind: "printing.job_expired",
    title: "Not printed",
    body: "The printer was off. Print again when it's on.",
};

/// Tells the job's creator (system context: `core.notifications` takes
/// inserts from system and admin only) through [`notifications::notify`],
/// which skips people who left the space or were deactivated. The kind is
/// the APNs loc-key; there are no loc-args.
pub(crate) async fn notify(
    conn: &mut PgConnection,
    notice: Notice,
    user_id: Uuid,
    space_id: Uuid,
    job_id: Uuid,
) -> Result<()> {
    notifications::notify(
        conn,
        user_id,
        &NewNotification::new(notice.kind, notice.title)
            .body(notice.body)
            .in_space(space_id)
            .data(json!({ "job_id": job_id, "space_id": space_id })),
    )
    .await?;
    Ok(())
}
