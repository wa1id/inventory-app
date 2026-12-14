//! Authorization: who may do what, where.
//!
//! **Owner: authz workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! > Allowed = admin, or (permission held AND space role high enough).
//!
//! * [`require`]: the check modules call inside their `ScopedTx` before they
//!   act in a space (permission plus the caller's current role there).
//! * [`sync`]: at start-up, every declared permission (registered modules,
//!   [`kernel_permissions`], [`AGENT_SCOPES`](crate::AGENT_SCOPES)) is
//!   upserted into `core.permissions`; keys nobody declares any more are
//!   marked retired, never deleted, so grants survive a module being
//!   switched off.
//! * [`presets`]: Partner, Kid, House-sitter (seeded by migration 1200) and
//!   whatever the admin makes of them. Presets store key strings; keys that
//!   are not registered (or retired) are ignored until they are declared.
//! * [`people`]: the admin's people console (list, add, edit, deactivate,
//!   grants, the admin flag, effective permissions).
//! * [`spaces`] and [`members`]: shared spaces and who is in them.
//!   Membership writes are kernel business: the person's right is checked
//!   through their own row-level security, then the write runs with a
//!   `SystemDb` in one transaction that holds the space's row lock and
//!   re-checks the right, so there is no check-then-write race.

pub mod members;
pub mod people;
pub mod presets;
mod record;
pub mod spaces;
pub mod sync;

use thuis_db::ScopedTx;
use uuid::Uuid;

use crate::access::{Access, Decision, SpaceRole, decide};
use crate::actor::Actor;
use crate::boot::Boot;
use crate::error::{Error, Result};
use crate::permission::Permission;

pub use sync::{RegisteredPermission, SyncReport, declared_permissions, sync_permissions};

/// Permissions declared by kernel areas (contract 8: each area keeps a `pub
/// const PERMISSIONS: &[Permission]` in its own kernel directory). The
/// start-up sync registers these next to the modules' permissions and the
/// agent scopes.
///
/// Authz itself declares none: everything it guards is either the admin's
/// (people, presets, permissions, creating shared spaces) or a space role
/// (renaming, sharing, leaving). Identity, audit, files, links and settings
/// declare none either (admin checks and space roles only). A kernel area
/// that adds a permission adds its list here.
const KERNEL_PERMISSION_LISTS: &[&[Permission]] = &[
    crate::printing::PERMISSIONS,
    crate::status::PERMISSIONS,
    crate::events::PERMISSIONS,
    crate::jobs::PERMISSIONS,
    crate::notifications::PERMISSIONS,
];

/// Every permission the kernel areas declare.
pub fn kernel_permissions() -> Vec<Permission> {
    KERNEL_PERMISSION_LISTS
        .iter()
        .flat_map(|list| list.iter().copied())
        .collect()
}

/// Start-up hook (see [`boot::start`](crate::boot::start)): syncs the
/// declared permissions into `core.permissions`.
pub(crate) async fn start(boot: &mut Boot<'_>) -> Result<()> {
    let report = sync_permissions(&boot.db.system(), boot.modules).await?;
    tracing::info!(
        declared = report.declared,
        added = report.added,
        retired = report.retired,
        "permissions synced"
    );
    Ok(())
}

/// The check a module makes before it acts in a space: the actor holds
/// `permission` (`None` for actions that only need a space role) and their
/// current role in `space` is high enough for `access`. The admin passes
/// every check ([`Decision::AllowedViaAdmin`]: record it as `via_admin` in
/// the audit row).
///
/// Run it inside the transaction that then does the work, so the role it
/// read is the role the work runs under; row-level security
/// (`core.can_access`) checks the role again on every row.
///
/// ```ignore
/// let mut tx = db.begin().await?;
/// let decision =
///     authz::require(&mut tx, &actor, Some("returns.print"), case.space_id, Access::Write).await?;
/// // ... the change, then the audit row with via_admin = decision.via_admin()
/// ```
///
/// Errors: 403 with a reason that is safe to show ("you do not have the
/// returns.print permission", "you are not a member of this space"). A space
/// that does not exist reads the same as one the actor is not a member of.
pub async fn require(
    tx: &mut ScopedTx,
    actor: &Actor,
    permission: Option<&str>,
    space: Uuid,
    access: Access,
) -> Result<Decision> {
    let role = role_in(tx, actor, space).await?;
    decide(actor, permission, role, access).require()
}

/// The actor's current role in `space`: an unexpired membership of a space
/// that is not deleted, read through their own row-level security.
pub async fn role_in(tx: &mut ScopedTx, actor: &Actor, space: Uuid) -> Result<Option<SpaceRole>> {
    if tx.user_id() != actor.user_id() {
        return Err(Error::internal(
            "authz: the transaction acts for someone other than the actor",
        ));
    }
    let role = sqlx::query_scalar!(
        "SELECT m.role FROM core.space_members m \
         JOIN core.spaces s ON s.id = m.space_id \
         WHERE m.space_id = $1 AND m.user_id = $2 \
           AND (m.expires_at IS NULL OR m.expires_at > now()) \
           AND s.deleted_at IS NULL",
        space,
        actor.user_id(),
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(role.map(|r| r.parse::<SpaceRole>()).transpose()?)
}
