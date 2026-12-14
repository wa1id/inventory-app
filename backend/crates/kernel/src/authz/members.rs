//! Who is in a shared space, with which role, until when.
//!
//! `core.space_members` is written by system and the admin only, and its
//! read policy shows people just their own rows (a policy there may not call
//! `core.can_access`, which reads the same table). So owners manage members
//! through this code:
//!
//! 1. the right is checked as the person, through their own row-level
//!    security (can they see the space, and what is their role);
//! 2. the work runs in one `SystemDb` transaction that first locks the
//!    space's row (`FOR UPDATE`), then re-reads the person's role and decides
//!    again, then writes. Every membership change of a space queues on that
//!    lock, so a check can never be overtaken by another change (two owners
//!    leaving at once: the second sees the first one gone).
//!
//! Rules:
//!
//! * Listing and changing members needs owner (or the admin).
//! * Leaving needs only a current membership.
//! * Personal spaces have no members besides their person.
//! * A shared space always keeps an owner without an expiry date: demoting,
//!   expiring, removing or leaving the last one is a 409, for the admin too.
//!   Make someone else owner first.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thuis_db::{ScopedDb, SystemDb, SystemTx};
use utoipa::ToSchema;
use uuid::Uuid;

use super::people::present;
use super::record::{self, Audit, Event};
use crate::access::{Access, Decision, SpaceKind, SpaceRole, decide};
use crate::actor::Actor;
use crate::error::{Error, Result};
use crate::people::PersonStatus;

/// One membership.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Member {
    /// The person.
    pub user_id: Uuid,
    /// Their name.
    pub display_name: String,
    /// Whether they can sign in.
    pub status: PersonStatus,
    /// Owner, editor or viewer.
    pub role: SpaceRole,
    /// When the membership ends, if it does.
    pub expires_at: Option<DateTime<Utc>>,
    /// The expiry has passed: the membership grants nothing until it is
    /// renewed (change `expires_at`) or removed.
    pub expired: bool,
    /// Row version, for `If-Match`.
    pub version: i32,
    /// When they were added.
    pub created_at: DateTime<Utc>,
}

/// `POST /spaces/{id}/members`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NewMember {
    /// The person to add.
    pub user_id: Uuid,
    /// Their role.
    pub role: SpaceRole,
    /// Until when (in the future), or `null`/absent for no end.
    #[serde(default)]
    pub expires_at: Option<DateTime<Utc>>,
}

/// `PATCH /spaces/{id}/members/{user_id}`: only the fields that are present
/// change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MemberChange {
    /// A new role.
    #[serde(default)]
    pub role: Option<SpaceRole>,
    /// A new end (in the future), or `null` for none. Absent: unchanged.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<DateTime<Utc>>)]
    pub expires_at: Option<Option<DateTime<Utc>>>,
}

/// The members of a space, owners first: its owners and the admin.
pub async fn list(
    scoped: &ScopedDb,
    system: &SystemDb,
    actor: &Actor,
    space: Uuid,
) -> Result<Vec<Member>> {
    check_as_person(scoped, actor, space, Access::Manage).await?;
    let mut tx = system.begin().await?;
    lock_and_decide(&mut tx, actor, space, Access::Manage).await?;
    let members = load(&mut tx, space, None).await?;
    tx.commit().await?;
    Ok(members)
}

/// Adds a person to a shared space: its owners and the admin.
pub async fn add(
    scoped: &ScopedDb,
    system: &SystemDb,
    actor: &Actor,
    space: Uuid,
    new: &NewMember,
) -> Result<Member> {
    check_future(new.expires_at)?;
    check_as_person(scoped, actor, space, Access::Manage).await?;
    let mut tx = system.begin().await?;
    let locked = lock_and_decide(&mut tx, actor, space, Access::Manage).await?;
    locked.writable()?;
    let person = sqlx::query_scalar!(
        "SELECT id FROM core.users WHERE id = $1 AND kind = 'person'",
        new.user_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    if person.is_none() {
        return Err(Error::not_found("person"));
    }
    let added = sqlx::query!(
        "INSERT INTO core.space_members (space_id, user_id, role, expires_at, created_by) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (space_id, user_id) DO NOTHING",
        space,
        new.user_id,
        new.role.as_str(),
        new.expires_at,
        actor.user_id(),
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if added == 0 {
        return Err(Error::conflict(
            "they are already a member; change their role or expiry instead",
        ));
    }
    let details = json!({
        "user_id": new.user_id,
        "role": new.role,
        "expires_at": new.expires_at,
    });
    write_record(
        &mut tx,
        actor,
        space,
        new.user_id,
        "space.member_added",
        &locked,
        details,
    )
    .await?;
    let member = load_one(&mut tx, space, new.user_id).await?;
    tx.commit().await?;
    Ok(member)
}

/// Changes a member's role or expiry (`version` from `If-Match`): its
/// owners and the admin.
pub async fn update(
    scoped: &ScopedDb,
    system: &SystemDb,
    actor: &Actor,
    space: Uuid,
    user: Uuid,
    version: i32,
    change: &MemberChange,
) -> Result<Member> {
    if let Some(expires_at) = change.expires_at {
        check_future(expires_at)?;
    }
    check_as_person(scoped, actor, space, Access::Manage).await?;
    let mut tx = system.begin().await?;
    let locked = lock_and_decide(&mut tx, actor, space, Access::Manage).await?;
    locked.writable()?;
    let current = load_one(&mut tx, space, user).await?;
    if current.version != version {
        return Err(Error::PreconditionFailed(
            "someone else changed this membership first".into(),
        ));
    }
    let role = change.role.unwrap_or(current.role);
    let expires_at = change.expires_at.unwrap_or(current.expires_at);
    if is_lasting_owner(current.role, current.expires_at) && !is_lasting_owner(role, expires_at) {
        keep_an_owner(&mut tx, space, user).await?;
    }
    sqlx::query!(
        "UPDATE core.space_members SET role = $3, expires_at = $4 \
         WHERE space_id = $1 AND user_id = $2",
        space,
        user,
        role.as_str(),
        expires_at,
    )
    .execute(&mut *tx)
    .await?;
    let details = json!({ "user_id": user, "role": role, "expires_at": expires_at });
    write_record(
        &mut tx,
        actor,
        space,
        user,
        "space.member_changed",
        &locked,
        details,
    )
    .await?;
    let member = load_one(&mut tx, space, user).await?;
    tx.commit().await?;
    Ok(member)
}

/// Removes someone from a shared space: its owners and the admin.
pub async fn remove(
    scoped: &ScopedDb,
    system: &SystemDb,
    actor: &Actor,
    space: Uuid,
    user: Uuid,
) -> Result<()> {
    check_as_person(scoped, actor, space, Access::Manage).await?;
    let mut tx = system.begin().await?;
    let locked = lock_and_decide(&mut tx, actor, space, Access::Manage).await?;
    locked.writable()?;
    let current = load_one(&mut tx, space, user).await?;
    if is_lasting_owner(current.role, current.expires_at) {
        keep_an_owner(&mut tx, space, user).await?;
    }
    sqlx::query!(
        "DELETE FROM core.space_members WHERE space_id = $1 AND user_id = $2",
        space,
        user,
    )
    .execute(&mut *tx)
    .await?;
    let details = json!({ "user_id": user, "role": current.role });
    write_record(
        &mut tx,
        actor,
        space,
        user,
        "space.member_removed",
        &locked,
        details,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The caller leaves a shared space they are a member of.
pub async fn leave(scoped: &ScopedDb, system: &SystemDb, actor: &Actor, space: Uuid) -> Result<()> {
    check_as_person(scoped, actor, space, Access::Read).await?;
    let mut tx = system.begin().await?;
    let locked = lock_and_decide(&mut tx, actor, space, Access::Read).await?;
    if locked.kind == SpaceKind::Personal {
        return Err(Error::conflict("you cannot leave your own personal space"));
    }
    if locked.deleted {
        return Err(Error::conflict("the space is deleted; restore it first"));
    }
    let Some(role) = locked.role else {
        return Err(Error::conflict("you are not a member of this space"));
    };
    let lasting = sqlx::query_scalar!(
        r#"SELECT expires_at IS NULL AS "lasting!" FROM core.space_members
           WHERE space_id = $1 AND user_id = $2"#,
        space,
        actor.user_id(),
    )
    .fetch_one(&mut *tx)
    .await?;
    if role == SpaceRole::Owner && lasting {
        keep_an_owner(&mut tx, space, actor.user_id()).await?;
    }
    sqlx::query!(
        "DELETE FROM core.space_members WHERE space_id = $1 AND user_id = $2",
        space,
        actor.user_id(),
    )
    .execute(&mut *tx)
    .await?;
    let details = json!({ "user_id": actor.user_id(), "role": role });
    write_record(
        &mut tx,
        actor,
        space,
        actor.user_id(),
        "space.member_left",
        &locked,
        details,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The space, locked, and what the actor may do there, decided again inside
/// the writing transaction.
#[derive(Debug, Clone)]
struct Locked {
    kind: SpaceKind,
    deleted: bool,
    role: Option<SpaceRole>,
    decision: Decision,
}

impl Locked {
    /// Members of personal or deleted spaces do not change.
    fn writable(&self) -> Result<()> {
        if self.kind == SpaceKind::Personal {
            return Err(Error::conflict(
                "a personal space has no members besides its person",
            ));
        }
        if self.deleted {
            return Err(Error::conflict("the space is deleted; restore it first"));
        }
        Ok(())
    }
}

/// Step 1: the person's own view, through row-level security. Not visible
/// (not a current member of a live space, and not the admin): 404.
async fn check_as_person(
    scoped: &ScopedDb,
    actor: &Actor,
    space: Uuid,
    access: Access,
) -> Result<Decision> {
    let mut tx = scoped.begin().await?;
    let row = sqlx::query!(
        r#"
        SELECT s.deleted_at, m.role AS "role?"
        FROM core.spaces s
        LEFT JOIN core.space_members m
               ON m.space_id = s.id AND m.user_id = $2
              AND (m.expires_at IS NULL OR m.expires_at > now())
        WHERE s.id = $1
        "#,
        space,
        actor.user_id(),
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let Some(row) = row else {
        return Err(Error::not_found("space"));
    };
    let role = row.role.map(|r| r.parse::<SpaceRole>()).transpose()?;
    decide_visible(actor, row.deleted_at.is_some(), role, access)
}

/// Step 2: lock the space row, re-read the actor's role, decide again.
async fn lock_and_decide(
    tx: &mut SystemTx,
    actor: &Actor,
    space: Uuid,
    access: Access,
) -> Result<Locked> {
    let row = sqlx::query!(
        "SELECT kind, deleted_at FROM core.spaces WHERE id = $1 FOR UPDATE",
        space
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("space"))?;
    let role = sqlx::query_scalar!(
        "SELECT role FROM core.space_members \
         WHERE space_id = $1 AND user_id = $2 \
           AND (expires_at IS NULL OR expires_at > now())",
        space,
        actor.user_id(),
    )
    .fetch_optional(&mut **tx)
    .await?
    .map(|r| r.parse::<SpaceRole>())
    .transpose()?;
    let deleted = row.deleted_at.is_some();
    let decision = decide_visible(actor, deleted, role, access)?;
    Ok(Locked {
        kind: row.kind.parse()?,
        deleted,
        role,
        decision,
    })
}

/// A space is visible to the admin, and to its current members while it is
/// not deleted; then the access rule decides.
fn decide_visible(
    actor: &Actor,
    deleted: bool,
    role: Option<SpaceRole>,
    access: Access,
) -> Result<Decision> {
    if !actor.is_admin() && (deleted || role.is_none()) {
        return Err(Error::not_found("space"));
    }
    decide(actor, None, role, access).require()
}

/// An owner without an end date: what keeps a space managed.
fn is_lasting_owner(role: SpaceRole, expires_at: Option<DateTime<Utc>>) -> bool {
    role == SpaceRole::Owner && expires_at.is_none()
}

/// 409 unless someone besides `leaving` is a lasting owner. Call with the
/// space row locked.
async fn keep_an_owner(tx: &mut SystemTx, space: Uuid, leaving: Uuid) -> Result<()> {
    let others = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM core.space_members
           WHERE space_id = $1 AND user_id <> $2
             AND role = 'owner' AND expires_at IS NULL"#,
        space,
        leaving,
    )
    .fetch_one(&mut **tx)
    .await?;
    if others == 0 {
        return Err(Error::conflict(
            "a space needs an owner; make someone else owner (without an end date) first",
        ));
    }
    Ok(())
}

fn check_future(expires_at: Option<DateTime<Utc>>) -> Result<()> {
    match expires_at {
        Some(at) if at <= Utc::now() => Err(Error::invalid("an end date must be in the future")),
        _ => Ok(()),
    }
}

async fn write_record(
    tx: &mut SystemTx,
    actor: &Actor,
    space: Uuid,
    user: Uuid,
    action: &str,
    locked: &Locked,
    details: serde_json::Value,
) -> Result<()> {
    record::audit(
        tx,
        Audit {
            actor_id: actor.user_id(),
            action,
            space_id: Some(space),
            entity: "space_member",
            entity_id: user,
            via_admin: locked.decision.via_admin(),
            details: details.clone(),
        },
    )
    .await?;
    record::emit(
        tx,
        Event {
            actor_id: actor.user_id(),
            event_type: action,
            space_id: Some(space),
            entity: "space_member",
            entity_id: user,
            payload: details,
        },
    )
    .await
}

async fn load_one(tx: &mut SystemTx, space: Uuid, user: Uuid) -> Result<Member> {
    load(tx, space, Some(user))
        .await?
        .pop()
        .ok_or_else(|| Error::not_found("member"))
}

async fn load(tx: &mut SystemTx, space: Uuid, user: Option<Uuid>) -> Result<Vec<Member>> {
    let rows = sqlx::query!(
        r#"
        SELECT m.user_id, u.display_name, u.status, m.role, m.expires_at, m.version, m.created_at,
               (m.expires_at IS NOT NULL AND m.expires_at <= now()) AS "expired!"
        FROM core.space_members m
        JOIN core.users u ON u.id = m.user_id
        WHERE m.space_id = $1 AND ($2::uuid IS NULL OR m.user_id = $2)
        ORDER BY CASE m.role WHEN 'owner' THEN 0 WHEN 'editor' THEN 1 ELSE 2 END,
                 u.display_name, m.user_id
        "#,
        space,
        user,
    )
    .fetch_all(&mut **tx)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Member {
                user_id: r.user_id,
                display_name: r.display_name,
                status: r.status.parse()?,
                role: r.role.parse()?,
                expires_at: r.expires_at,
                expired: r.expired,
                version: r.version,
                created_at: r.created_at,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_owners_without_an_end_keep_a_space() {
        assert!(is_lasting_owner(SpaceRole::Owner, None));
        assert!(!is_lasting_owner(SpaceRole::Owner, Some(Utc::now())));
        assert!(!is_lasting_owner(SpaceRole::Editor, None));
    }

    #[test]
    fn end_dates_are_in_the_future() {
        assert!(check_future(None).is_ok());
        assert!(check_future(Some(Utc::now() + chrono::Duration::hours(1))).is_ok());
        assert!(check_future(Some(Utc::now() - chrono::Duration::seconds(1))).is_err());
    }

    #[test]
    fn a_patch_tells_null_from_absent() {
        let absent: MemberChange = serde_json::from_str(r#"{"role": "editor"}"#).unwrap();
        assert_eq!(absent.expires_at, None);
        assert_eq!(absent.role, Some(SpaceRole::Editor));
        let cleared: MemberChange = serde_json::from_str(r#"{"expires_at": null}"#).unwrap();
        assert_eq!(cleared.expires_at, Some(None));
    }
}
