//! Who background work acts as.
//!
//! Module tables are guarded only by `core.can_access`, which ignores system
//! context, so work on module data always acts as someone through a
//! [`ScopedDb`](crate::db::ScopedDb), exactly like a request. Kernel code
//! (the job runner, the event dispatcher) builds that handle from `boot.db`
//! with one of the contexts below and passes it to the module's handler.
//! Modules never build one themselves, and `SystemDb` stays for kernel tables.
//!
//! * A job a person queued acts as its `created_by`, an event subscriber as
//!   the event's `actor_id`. Both are re-checked when the work runs
//!   ([`as_person`]): the person must still be active, and the admin flag is
//!   the current one, not the one they had when they queued it. When
//!   [`as_person`] returns `None`, the job fails without running.
//! * Scheduled work without a person ("remind refunds due tomorrow, 09:00
//!   Brussels", the soft-delete purge) acts as the system identity
//!   [`SYSTEM_USER_ID`] with admin context ([`system`]). It may touch every
//!   space, `created_by` and audit `actor_id` point at a real row (shown as
//!   "Thuis"), and its audit entries set `via_admin`.

use thuis_db::{SessionContext, SystemTx};
use uuid::Uuid;

use crate::error::Result;

/// `core.users.id` of the system identity (`kind = 'system'`, always
/// disabled, so it can never sign in). Seeded by migration 1004.
pub const SYSTEM_USER_ID: Uuid = Uuid::from_u128(1);

/// The context of scheduled work without a person: the system identity, with
/// admin rights.
pub fn system() -> SessionContext {
    SessionContext {
        user_id: SYSTEM_USER_ID,
        is_admin: true,
    }
}

/// The context to run someone's queued work as, checked now: `None` when the
/// person no longer exists or is not active. The system identity maps to
/// [`system`].
pub async fn as_person(tx: &mut SystemTx, user_id: Uuid) -> Result<Option<SessionContext>> {
    if user_id == SYSTEM_USER_ID {
        return Ok(Some(system()));
    }
    let is_admin = sqlx::query_scalar!(
        "SELECT is_admin FROM core.users \
         WHERE id = $1 AND status = 'active' AND kind = 'person'",
        user_id
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(is_admin.map(|is_admin| SessionContext { user_id, is_admin }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_identity_matches_the_seeded_row() {
        assert_eq!(
            SYSTEM_USER_ID.to_string(),
            "00000000-0000-0000-0000-000000000001"
        );
        assert!(system().is_admin);
    }
}
