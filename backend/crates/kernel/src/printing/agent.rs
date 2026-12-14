//! The print agent's side: it registers its printer with each heartbeat,
//! receives the jobs queued for it, claims one (atomically, before it
//! expires), prints it and reports the result.
//!
//! The agent is a credential, not a member of any space, so this runs as
//! [`SystemDb`]. The printing tables have narrow system policies for exactly
//! these steps (migration 1500), and a trigger keeps the agent from changing
//! anything but a job's progress. Every function checks first that the actor
//! is an agent session holding `printing.agent`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thuis_db::{SystemDb, SystemTx};
use utoipa::ToSchema;
use uuid::Uuid;

use super::jobs::{JobStatus, QueueState};
use super::{AGENT, record, zpl};
use crate::actor::Actor;
use crate::audit::{self, AuditEntry};
use crate::error::{Error, Result};

/// The printer an agent serves, as configured on its computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrinterRegistration {
    /// The printer's name in Thuis ("Zebra"), 1-60 characters. A printer
    /// with this name is taken over by the agent that registers it last,
    /// if that agent belongs to the same person as the one serving it now,
    /// or to the admin, or the current one's token no longer works;
    /// otherwise the heartbeat is refused (409).
    pub name: String,
    /// The CUPS queue (`ZTC-GK420d`).
    pub queue: String,
    /// Model, lowercase (`gk420d`, the default).
    #[serde(default)]
    pub model: Option<String>,
}

/// `POST /api/v1/printing/agent/heartbeat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Heartbeat {
    /// The printer this agent serves.
    pub printer: PrinterRegistration,
    /// What `lpstat` says about the queue now.
    pub queue_state: QueueState,
    /// `lpstat`'s alerts or message, for the console (at most 300
    /// characters are kept).
    #[serde(default)]
    pub detail: Option<String>,
}

/// The heartbeat's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HeartbeatReply {
    /// The printer's id (jobs name it).
    pub printer_id: Uuid,
    /// The server's clock, so the agent can judge `expires_at` despite skew.
    pub server_time: DateTime<Utc>,
}

/// A job waiting for this agent (the `job` event on the agent stream). It
/// carries no label: the agent gets that by claiming it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AgentJob {
    /// Job id.
    pub id: Uuid,
    /// Printer.
    pub printer_id: Uuid,
    /// Copies (already in the label's `^PQ`).
    pub copies: i16,
    /// When it was queued.
    pub created_at: DateTime<Utc>,
    /// Do not print after this.
    pub expires_at: DateTime<Utc>,
}

/// A claimed job: the label to print now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ClaimedJob {
    /// Job id.
    pub id: Uuid,
    /// Printer.
    pub printer_id: Uuid,
    /// Copies (already in the label's `^PQ`).
    pub copies: i16,
    /// Do not print after this.
    pub expires_at: DateTime<Utc>,
    /// The server's clock at the claim.
    pub server_time: DateTime<Utc>,
    /// The label: one ZPL format, `^XA ... ^XZ`, at most 1 MB. Send it to
    /// the printer raw.
    pub zpl: String,
}

/// How printing went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The printer took the label.
    Printed,
    /// It did not.
    Failed,
}

/// `POST /api/v1/printing/agent/jobs/{id}/result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct JobResult {
    /// Printed or failed.
    pub status: Outcome,
    /// What went wrong (failed only; at most 1000 characters are kept).
    #[serde(default)]
    pub error: Option<String>,
}

/// An agent session holding `printing.agent`, or 403.
pub fn require_agent(agent: &Actor) -> Result<()> {
    if !agent.is_agent() {
        return Err(Error::forbidden("this is for the print agent only"));
    }
    agent.require_permission(AGENT)
}

/// Registers (or takes over) the agent's printer and records the queue
/// state; the printer counts as seen now.
pub async fn heartbeat(db: &SystemDb, agent: &Actor, beat: &Heartbeat) -> Result<HeartbeatReply> {
    require_agent(agent)?;
    let name = beat.printer.name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err(Error::invalid(
            "the printer name must be 1 to 60 characters",
        ));
    }
    let queue = beat.printer.queue.as_str();
    if queue.is_empty()
        || queue.len() > 127
        || !queue
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'@' | b'-'))
    {
        return Err(Error::invalid(
            "the queue name is not a valid CUPS queue name",
        ));
    }
    let model = beat.printer.model.as_deref().unwrap_or("gk420d");
    if model.is_empty()
        || model.len() > 40
        || !model
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return Err(Error::invalid(
            "the model must be lowercase letters and digits",
        ));
    }
    let detail = beat.detail.as_deref().map(|d| clean(d, 300));

    let mut tx = db.begin().await?;
    let previous = sqlx::query_scalar!(
        "SELECT agent_session_id FROM printing.printers WHERE name = $1 FOR UPDATE",
        name
    )
    .fetch_optional(&mut *tx)
    .await?
    .flatten()
    .filter(|p| *p != agent.session_id());
    if let Some(previous) = previous {
        may_take_over(&mut tx, agent, previous, name).await?;
    }
    let row = sqlx::query!(
        r#"
        INSERT INTO printing.printers
            (name, model, queue, agent_session_id, queue_state, queue_detail, last_seen_at)
        VALUES ($1, $2, $3, $4, $5, $6, now())
        ON CONFLICT (name) DO UPDATE
        SET model = EXCLUDED.model,
            queue = EXCLUDED.queue,
            agent_session_id = EXCLUDED.agent_session_id,
            queue_state = EXCLUDED.queue_state,
            queue_detail = EXCLUDED.queue_detail,
            last_seen_at = now()
        RETURNING id, now() AS "server_time!"
        "#,
        name,
        model,
        queue,
        agent.session_id(),
        beat.queue_state.as_str(),
        detail,
    )
    .fetch_one(&mut *tx)
    .await?;
    if let Some(previous) = previous {
        audit::record_system(
            &mut tx,
            AuditEntry::new("printing.printer_taken_over")
                .actor(agent.user_id())
                .entity(PRINTER_ENTITY, row.id)
                .details(json!({
                    "name": name,
                    "previous_session_id": previous,
                    "session_id": agent.session_id(),
                })),
        )
        .await?;
    }
    tx.commit().await?;
    if previous.is_some() {
        tracing::warn!(
            printer = %row.id,
            session = %agent.session_id(),
            "another print agent took over this printer"
        );
    }
    Ok(HeartbeatReply {
        printer_id: row.id,
        server_time: row.server_time,
    })
}

/// The entity kind of a printer (audit rows).
pub const PRINTER_ENTITY: &str = "printing.printer";

/// Whether `agent` may take over the printer `previous` serves now: when
/// `previous` no longer works (revoked, expired, or its person is switched
/// off), belongs to the same person, or the agent belongs to the admin.
/// Otherwise any agent token could redirect another person's printer, and
/// with it every space's labels, to itself.
async fn may_take_over(tx: &mut SystemTx, agent: &Actor, previous: Uuid, name: &str) -> Result<()> {
    let allowed = sqlx::query_scalar!(
        r#"
        SELECT NOT EXISTS (
                   SELECT 1 FROM core.sessions s JOIN core.users u ON u.id = s.user_id
                   WHERE s.id = $1 AND s.revoked_at IS NULL
                     AND (s.expires_at IS NULL OR s.expires_at > now())
                     AND u.status = 'active'
               )
            OR EXISTS (SELECT 1 FROM core.sessions WHERE id = $1 AND user_id = $2)
            OR EXISTS (
                   SELECT 1 FROM core.users
                   WHERE id = $2 AND is_admin AND status = 'active'
               ) AS "allowed!"
        "#,
        previous,
        agent.user_id(),
    )
    .fetch_one(&mut **tx)
    .await?;
    if allowed {
        Ok(())
    } else {
        tracing::warn!(
            session = %agent.session_id(),
            printer = name,
            "a print agent of another person tried to take over a printer; refused"
        );
        Err(Error::conflict(format!(
            "the printer \"{name}\" is served by another person's print agent; \
             revoke that agent's token first, or give this printer another name"
        )))
    }
}

/// Marks the printers this agent session serves as seen now; returns them.
pub async fn mark_seen(db: &SystemDb, session_id: Uuid) -> Result<Vec<Uuid>> {
    let mut tx = db.begin().await?;
    let ids = sqlx::query_scalar!(
        "UPDATE printing.printers SET last_seen_at = now() \
         WHERE agent_session_id = $1 RETURNING id",
        session_id
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ids)
}

/// Whether the session may still be used (not revoked or expired, person
/// active). An open stream ends when this turns false.
pub async fn session_active(db: &SystemDb, session_id: Uuid) -> Result<bool> {
    let mut tx = db.begin().await?;
    let active = sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT 1 FROM core.sessions s JOIN core.users u ON u.id = s.user_id
            WHERE s.id = $1 AND s.kind = 'agent' AND s.revoked_at IS NULL
              AND (s.expires_at IS NULL OR s.expires_at > now())
              AND u.status = 'active'
        ) AS "active!"
        "#,
        session_id
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(active)
}

/// Queued, unexpired jobs for the printers this agent session serves,
/// oldest first.
pub async fn pending(db: &SystemDb, session_id: Uuid) -> Result<Vec<AgentJob>> {
    let mut tx = db.begin().await?;
    let jobs = sqlx::query_as!(
        AgentJob,
        r#"
        SELECT j.id, j.printer_id, j.copies, j.created_at, j.expires_at
        FROM printing.print_jobs j
        JOIN printing.printers p ON p.id = j.printer_id
        WHERE p.agent_session_id = $1 AND j.status = 'queued' AND j.expires_at > now()
        ORDER BY j.id
        LIMIT 50
        "#,
        session_id
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(jobs)
}

/// Takes a job: queued becomes sent, atomically, so of two claims exactly
/// one wins. Refused (409) once it expired or was taken, cancelled or
/// finished; 403 when the job's printer is served by another agent session.
pub async fn claim(db: &SystemDb, agent: &Actor, job_id: Uuid) -> Result<ClaimedJob> {
    require_agent(agent)?;
    let mut tx = db.begin().await?;
    let claimed = sqlx::query!(
        r#"
        UPDATE printing.print_jobs j
        SET status = 'sent', sent_at = now(), claimed_session_id = $2
        FROM printing.printers p
        WHERE j.id = $1 AND p.id = j.printer_id AND p.agent_session_id = $2
          AND j.status = 'queued' AND j.expires_at > now()
        RETURNING j.id, j.space_id, j.printer_id, j.copies, j.expires_at, j.payload,
                  now() AS "server_time!"
        "#,
        job_id,
        agent.session_id(),
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = claimed else {
        let found = sqlx::query!(
            r#"
            SELECT j.status, j.expires_at <= now() AS "expired!", p.agent_session_id
            FROM printing.print_jobs j JOIN printing.printers p ON p.id = j.printer_id
            WHERE j.id = $1
            "#,
            job_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        let Some(found) = found else {
            return Err(Error::not_found("print job"));
        };
        if found.agent_session_id != Some(agent.session_id()) {
            return Err(Error::forbidden(
                "this job is for a printer this agent does not serve",
            ));
        }
        return Err(Error::conflict(
            if found.status == "queued" && found.expired {
                "this job expired; do not print it".to_owned()
            } else {
                format!("this job is {}; do not print it", found.status)
            },
        ));
    };
    let zpl = row
        .payload
        .ok_or_else(|| Error::internal("a queued print job has no label"))
        .and_then(|bytes| {
            String::from_utf8(bytes).map_err(|_| Error::internal("a print job's label is not text"))
        })?;
    zpl::validate(zpl.as_bytes())?;
    record::event(&mut tx, row.space_id, row.id, JobStatus::Sent).await?;
    tx.commit().await?;
    tracing::info!(job = %row.id, session = %agent.session_id(), "print job claimed");
    Ok(ClaimedJob {
        id: row.id,
        printer_id: row.printer_id,
        copies: row.copies,
        expires_at: row.expires_at,
        server_time: row.server_time,
        zpl,
    })
}

/// Records how a claimed job went and tells the person who asked for it.
/// Repeating the same report is fine (the agent retries); only the session
/// that claimed the job may report it.
pub async fn report(db: &SystemDb, agent: &Actor, job_id: Uuid, result: &JobResult) -> Result<()> {
    require_agent(agent)?;
    let (status, error, notice) = match result.status {
        Outcome::Printed => (JobStatus::Printed, None, record::PRINTED),
        Outcome::Failed => (
            JobStatus::Failed,
            Some(clean(
                result
                    .error
                    .as_deref()
                    .unwrap_or("the printer did not take the label"),
                1000,
            )),
            record::FAILED,
        ),
    };
    let mut tx = db.begin().await?;
    let updated = sqlx::query!(
        "UPDATE printing.print_jobs SET status = $3, error = $4, finished_at = now() \
         WHERE id = $1 AND claimed_session_id = $2 AND status = 'sent' \
         RETURNING space_id, created_by",
        job_id,
        agent.session_id(),
        status.as_str(),
        error,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = updated else {
        let found = sqlx::query!(
            "SELECT status, claimed_session_id FROM printing.print_jobs WHERE id = $1",
            job_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        return match found {
            None => Err(Error::not_found("print job")),
            Some(f) if f.claimed_session_id != Some(agent.session_id()) => Err(Error::forbidden(
                "only the agent that took this job can report on it",
            )),
            Some(f) if f.status == status.as_str() => Ok(()),
            Some(f) => Err(Error::conflict(format!("this job is already {}", f.status))),
        };
    };
    record::event(&mut tx, row.space_id, job_id, status).await?;
    record::notify(&mut tx, notice, row.created_by, row.space_id, job_id).await?;
    tx.commit().await?;
    tracing::info!(job = %job_id, status = status.as_str(), "print job finished");
    Ok(())
}

/// Text from the agent, made safe to store and show: control characters
/// become spaces, at most `max` characters.
fn clean(text: &str, max: usize) -> String {
    text.trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_text_is_cleaned_and_capped() {
        assert_eq!(
            clean("  lp: error\n\tdetail \u{7} ", 100),
            "lp: error  detail  "
        );
        assert_eq!(clean(&"é".repeat(2000), 1000).chars().count(), 1000);
    }

    #[test]
    fn heartbeats_parse_with_defaults() {
        let beat: Heartbeat = serde_json::from_str(
            r#"{"printer":{"name":"Zebra","queue":"ZTC-GK420d"},"queue_state":"idle"}"#,
        )
        .unwrap();
        assert_eq!(beat.printer.model, None);
        assert_eq!(beat.queue_state, QueueState::Idle);
        assert!(
            serde_json::from_str::<Heartbeat>(
                r#"{"printer":{"name":"Z","queue":"q"},"queue_state":"bogus"}"#
            )
            .is_err()
        );
    }
}
