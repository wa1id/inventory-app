//! Audit rows and outbox events for authz changes, written in the same
//! transaction as the change, through the platform area's
//! [`audit`](crate::audit) and the events area's [`events::emit`].
//!
//! The helpers work inside a `ScopedTx` (the person's own context: the
//! database pins the actor to them) and a `SystemTx` (kernel context after a
//! Rust-side check: the actor is named explicitly). Neither reads anything
//! back: members may write audit rows but not read them.

use serde_json::Value;
use uuid::Uuid;

use crate::audit::{self, AuditEntry, AuditTx};
use crate::error::Result;
use crate::events::{self, NewEvent};

/// One audit row.
#[derive(Debug, Clone)]
pub(crate) struct Audit<'a> {
    /// The person acting.
    pub actor_id: Uuid,
    /// `space.renamed`, `person.deactivated`, ...
    pub action: &'a str,
    /// The space the change happened in, if any.
    pub space_id: Option<Uuid>,
    /// `space`, `space_member`, `person`, `preset`.
    pub entity: &'a str,
    /// The changed record.
    pub entity_id: Uuid,
    /// Allowed only because the actor is the admin.
    pub via_admin: bool,
    /// Small, never secret.
    pub details: Value,
}

/// Writes the audit row ([`audit::record`] or [`audit::record_system`]).
pub(crate) async fn audit<T: AuditTx>(tx: &mut T, entry: Audit<'_>) -> Result<()> {
    let mut row = AuditEntry::new(entry.action)
        .entity(entry.entity, entry.entity_id)
        .details(entry.details)
        .via_admin(entry.via_admin)
        .actor(entry.actor_id);
    if let Some(space) = entry.space_id {
        row = row.space(space);
    }
    audit::record_in(tx, row).await
}

/// One outbox event. Events with a space reach that space's members (SSE);
/// without a space only the admin receives them (the `person.*` events
/// that make open streams re-check their access).
#[derive(Debug, Clone)]
pub(crate) struct Event<'a> {
    /// The person acting.
    pub actor_id: Uuid,
    /// `space.renamed`, `space.member_added`, ...
    pub event_type: &'a str,
    /// The space; `None` for `space.purged` (the row is about to go, and
    /// the outbox row would go with it) and for `person.*`.
    pub space_id: Option<Uuid>,
    /// `space`, `space_member`, `person`.
    pub entity: &'a str,
    /// The changed record.
    pub entity_id: Uuid,
    /// Small, never secret.
    pub payload: Value,
}

/// Writes the outbox event ([`events::emit`]), naming the actor.
pub(crate) async fn emit<T>(tx: &mut T, event: Event<'_>) -> Result<()>
where
    T: std::ops::DerefMut<Target = sqlx::PgConnection>,
{
    let mut new = NewEvent::new(event.event_type)
        .about(event.entity, event.entity_id)
        .payload(event.payload)
        .by(event.actor_id);
    if let Some(space) = event.space_id {
        new = new.in_space(space);
    }
    events::emit(tx, &new).await?;
    Ok(())
}
