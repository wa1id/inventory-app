//! Audit rows and notifications written by the identity area, in the
//! caller's transaction, through the platform area's [`audit`] and the
//! events area's [`notifications`].

use serde_json::{Value, json};
use thuis_db::{ScopedTx, SystemTx};
use uuid::Uuid;

use crate::audit::{self, AuditEntry};
use crate::error::Result;
use crate::notifications::{self, NewNotification};

/// One audit entry (`core.audit_log`).
#[derive(Debug, Clone)]
pub(crate) struct Entry<'a> {
    /// Who did it (`None` for nobody in particular).
    pub actor_id: Option<Uuid>,
    /// `identity.invite.created`, ...
    pub action: &'a str,
    /// `invite`, `session`, `user`.
    pub entity: &'a str,
    /// The row it is about.
    pub entity_id: Option<Uuid>,
    /// Allowed only because the actor is the admin.
    pub via_admin: bool,
    /// Small, never secret.
    pub details: Value,
}

impl Entry<'_> {
    fn into_audit(self) -> AuditEntry {
        let mut row = AuditEntry::new(self.action)
            .details(self.details)
            .via_admin(self.via_admin)
            .actor_opt(self.actor_id);
        if let Some(id) = self.entity_id {
            row = row.entity(self.entity, id);
        } else {
            row.entity = Some(self.entity.to_owned());
        }
        row
    }
}

/// Writes an audit row in a system transaction, naming the actor
/// ([`audit::record_system`]).
pub(crate) async fn audit_system(tx: &mut SystemTx, entry: Entry<'_>) -> Result<()> {
    audit::record_system(tx, entry.into_audit()).await
}

/// Writes an audit row as the acting person ([`audit::record`]; no
/// RETURNING: members may not read the audit log). `actor_id` is that
/// person: the transaction's context decides it.
pub(crate) async fn audit_scoped(tx: &mut ScopedTx, entry: Entry<'_>) -> Result<()> {
    audit::record(tx, entry.into_audit()).await
}

/// Tells every active admin (except `user_id` themselves) that a person
/// joined through an invite: kind `identity.person_joined`, loc-args
/// `[name]`, data `{user_id, name}`; the title is the English fallback.
pub(crate) async fn notify_admins_person_joined(
    tx: &mut SystemTx,
    user_id: Uuid,
    name: &str,
) -> Result<()> {
    let title = format!("{name} joined Thuis");
    let notification = NewNotification::new("identity.person_joined", &title)
        .loc_args([name])
        .data(json!({ "user_id": user_id, "name": name }));
    let admins = sqlx::query_scalar!(
        "SELECT id FROM core.users \
         WHERE is_admin AND status = 'active' AND kind = 'person' AND id <> $1 \
         ORDER BY id",
        user_id,
    )
    .fetch_all(&mut **tx)
    .await?;
    for admin in admins {
        notifications::notify(tx, admin, &notification).await?;
    }
    Ok(())
}
