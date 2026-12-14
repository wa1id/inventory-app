//! The admin's people console: list, add, edit, deactivate and reactivate
//! people, grant and revoke extra permissions, make or unmake admins, and
//! show what someone may do.
//!
//! Admin only. Everything runs as the admin (`ScopedDb`, whose policies let
//! the admin write `core.users`, `core.user_permissions` and
//! `core.sessions`), except adding a person, which goes through
//! [`people::create_user`](crate::people::create_user) in system context.
//!
//! * Lists show `kind = 'person'` only: the system identity "Thuis" is a row
//!   in `core.users` too.
//! * Deactivating sets `status = 'disabled'` and revokes every session and
//!   every open invite or sign-in link in the same transaction; the session
//!   lookup and invite redemption refuse disabled people anyway.
//!   Memberships stay, so reactivating restores access (with a new
//!   sign-in). You cannot deactivate yourself.
//! * The household always keeps an active admin: demoting or deactivating
//!   the last one is a 409. The check locks every active admin row first,
//!   so two admins demoting each other at the same moment cannot both
//!   succeed; a trigger (migration 1200) refuses it again in the database.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;
use thuis_db::{ScopedDb, ScopedTx, SystemDb};
use utoipa::ToSchema;
use uuid::Uuid;

use super::record::{self, Audit};
use crate::actor::Actor;
use crate::error::{Error, Result};
use crate::page::{Page, PageQuery};
use crate::people::{self as base, NewUser, PersonStatus};

/// A person, as the console shows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Person {
    /// User id.
    pub id: Uuid,
    /// Display name.
    pub display_name: String,
    /// `nl` or `en`.
    pub locale: String,
    /// Invited, active or disabled.
    pub status: PersonStatus,
    /// The household admin (passes every check).
    pub is_admin: bool,
    /// Their preset, if any.
    pub preset: Option<PresetRef>,
    /// Extra permissions granted on top of the preset.
    pub extra_permissions: Vec<String>,
    /// Their personal space.
    pub personal_space_id: Option<Uuid>,
    /// Last request from any of their sessions.
    pub last_seen_at: Option<DateTime<Utc>>,
    /// When they were added.
    pub created_at: DateTime<Utc>,
    /// Row version, for `If-Match`.
    pub version: i32,
}

/// A preset, by id and name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PresetRef {
    /// Preset id.
    pub id: Uuid,
    /// "Partner".
    pub name: String,
}

/// `POST /people`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NewPerson {
    /// 1-80 characters.
    pub display_name: String,
    /// `nl` (default) or `en`.
    #[serde(default = "default_locale")]
    pub locale: String,
    /// Their preset (Partner, Kid, House-sitter, ...).
    #[serde(default)]
    pub preset_id: Option<Uuid>,
}

fn default_locale() -> String {
    "nl".to_owned()
}

/// `PATCH /people/{id}`: only the fields that are present change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PersonChange {
    /// 1-80 characters. Their personal space is renamed with them while it
    /// still carries their old name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// `nl` or `en`.
    #[serde(default)]
    pub locale: Option<String>,
    /// A preset id, or `null` for none. Absent: unchanged.
    #[serde(default, deserialize_with = "present")]
    #[schema(value_type = Option<Uuid>)]
    pub preset_id: Option<Option<Uuid>>,
}

/// Tells an explicit `null` (`Some(None)`) from an absent field (`None`,
/// with `#[serde(default)]`).
pub(crate) fn present<'de, D, T>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// What a person may do, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EffectivePermissions {
    /// The person.
    pub user_id: Uuid,
    /// The admin passes every check; `effective` then lists every registered
    /// permission.
    pub is_admin: bool,
    /// Their preset, if any.
    pub preset: Option<PresetRef>,
    /// Keys the preset stores.
    pub preset_permissions: Vec<String>,
    /// Keys granted on top of the preset.
    pub extra_permissions: Vec<String>,
    /// Keys from the preset or grants that grant nothing now: not registered,
    /// or retired because their module is switched off.
    pub inactive_permissions: Vec<String>,
    /// What they hold.
    pub effective: Vec<String>,
}

/// People (not the system identity), by id.
pub async fn list(db: &ScopedDb, actor: &Actor, page: &PageQuery) -> Result<Page<Person>> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let rows = load(&mut tx, None, page.after, page.fetch_limit()).await?;
    tx.commit().await?;
    Ok(Page::from_rows(rows, page, |p| p.id))
}

/// One person.
pub async fn get(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<Person> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let person = load_one(&mut tx, id).await?;
    tx.commit().await?;
    Ok(person)
}

/// Adds a person with their personal space
/// ([`people::create_user`](crate::people::create_user)) and, optionally, a
/// preset. They sign in later through an invite (identity).
pub async fn create(system: &SystemDb, actor: &Actor, new: &NewPerson) -> Result<Person> {
    actor.require_admin()?;
    let mut tx = system.begin().await?;
    if let Some(preset) = new.preset_id {
        require_preset(&mut tx, preset).await?;
    }
    let created = base::create_user(
        &mut tx,
        &NewUser {
            display_name: &new.display_name,
            is_admin: false,
            locale: &new.locale,
        },
    )
    .await?;
    if new.preset_id.is_some() {
        sqlx::query!(
            "UPDATE core.users SET preset_id = $2 WHERE id = $1",
            created.user_id,
            new.preset_id,
        )
        .execute(&mut *tx)
        .await?;
    }
    record::audit(
        &mut tx,
        Audit {
            actor_id: actor.user_id(),
            action: "person.created",
            space_id: None,
            entity: "person",
            entity_id: created.user_id,
            via_admin: true,
            details: json!({ "preset_id": new.preset_id }),
        },
    )
    .await?;
    let person = load(&mut tx, Some(created.user_id), None, 1)
        .await?
        .pop()
        .ok_or_else(|| Error::internal("a person just created is missing"))?;
    tx.commit().await?;
    Ok(person)
}

/// Changes name, locale and preset (`version` from `If-Match`).
pub async fn update(
    db: &ScopedDb,
    actor: &Actor,
    id: Uuid,
    version: i32,
    change: &PersonChange,
) -> Result<Person> {
    actor.require_admin()?;
    let display_name = change
        .display_name
        .as_deref()
        .map(base::check_display_name)
        .transpose()?;
    if let Some(locale) = &change.locale {
        base::check_locale(locale)?;
    }

    let mut tx = db.begin().await?;
    let current = sqlx::query!(
        "SELECT display_name, version FROM core.users \
         WHERE id = $1 AND kind = 'person' FOR UPDATE",
        id,
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::not_found("person"))?;
    if current.version != version {
        return Err(Error::PreconditionFailed(
            "someone else changed this person first".into(),
        ));
    }
    if let Some(Some(preset)) = change.preset_id {
        require_preset(&mut tx, preset).await?;
    }
    sqlx::query!(
        "UPDATE core.users SET \
             display_name = coalesce($2, display_name), \
             locale = coalesce($3, locale), \
             preset_id = CASE WHEN $4 THEN $5 ELSE preset_id END \
         WHERE id = $1",
        id,
        display_name,
        change.locale,
        change.preset_id.is_some(),
        change.preset_id.flatten(),
    )
    .execute(&mut *tx)
    .await?;
    if let Some(new_name) = display_name {
        // The personal space is named after its person until someone renames it.
        sqlx::query!(
            "UPDATE core.spaces SET name = $3 \
             WHERE kind = 'personal' AND owner_id = $1 AND name = $2",
            id,
            current.display_name,
            new_name,
        )
        .execute(&mut *tx)
        .await?;
    }
    record::audit(
        &mut tx,
        Audit {
            actor_id: actor.user_id(),
            action: "person.updated",
            space_id: None,
            entity: "person",
            entity_id: id,
            via_admin: true,
            details: json!({
                "display_name": display_name,
                "locale": change.locale,
                "preset_id": change.preset_id,
            }),
        },
    )
    .await?;
    let person = load_one(&mut tx, id).await?;
    tx.commit().await?;
    Ok(person)
}

/// Deactivates a person and revokes every session and open invite they have.
pub async fn deactivate(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<Person> {
    actor.require_admin()?;
    if id == actor.user_id() {
        return Err(Error::conflict(
            "you cannot deactivate yourself; ask another admin",
        ));
    }
    let mut tx = db.begin().await?;
    let admins = lock_active_admins(&mut tx).await?;
    let target = target(&mut tx, id).await?;
    if target.status == PersonStatus::Disabled {
        let person = load_one(&mut tx, id).await?;
        tx.commit().await?;
        return Ok(person);
    }
    keep_an_admin(&admins, id, target.is_active_admin())?;
    sqlx::query!(
        "UPDATE core.users SET status = 'disabled' WHERE id = $1",
        id
    )
    .execute(&mut *tx)
    .await?;
    let revoked = sqlx::query!(
        "UPDATE core.sessions SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
        id,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // Their open invites and sign-in links could not be used any more; end
    // them, so no screen offers a QR code that cannot work.
    let invites_revoked = sqlx::query!(
        "UPDATE core.invites SET revoked_at = now() \
         WHERE user_id = $1 AND used_at IS NULL AND revoked_at IS NULL",
        id,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    record::audit(
        &mut tx,
        Audit {
            actor_id: actor.user_id(),
            action: "person.deactivated",
            space_id: None,
            entity: "person",
            entity_id: id,
            via_admin: true,
            details: json!({ "sessions_revoked": revoked, "invites_revoked": invites_revoked }),
        },
    )
    .await?;
    access_changed(&mut tx, actor, "person.deactivated", id).await?;
    let person = load_one(&mut tx, id).await?;
    tx.commit().await?;
    Ok(person)
}

/// Announces a change to what a person may see (`person.deactivated`,
/// `person.admin_granted`, `person.admin_revoked`; admin only, no space):
/// every open event stream re-reads its access when such an event passes,
/// so a deactivated person's streams end and a former admin's narrow at
/// once.
async fn access_changed(
    tx: &mut ScopedTx,
    actor: &Actor,
    event_type: &str,
    person: Uuid,
) -> Result<()> {
    record::emit(
        tx,
        record::Event {
            actor_id: actor.user_id(),
            event_type,
            space_id: None,
            entity: "person",
            entity_id: person,
            payload: json!({}),
        },
    )
    .await
}

/// Lets a deactivated person sign in again (their old sessions stay
/// revoked).
pub async fn reactivate(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<Person> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let target = target(&mut tx, id).await?;
    if target.status == PersonStatus::Disabled {
        sqlx::query!("UPDATE core.users SET status = 'active' WHERE id = $1", id)
            .execute(&mut *tx)
            .await?;
        record::audit(
            &mut tx,
            Audit {
                actor_id: actor.user_id(),
                action: "person.reactivated",
                space_id: None,
                entity: "person",
                entity_id: id,
                via_admin: true,
                details: json!({}),
            },
        )
        .await?;
    }
    let person = load_one(&mut tx, id).await?;
    tx.commit().await?;
    Ok(person)
}

/// Makes a person the household admin, or takes it away (never from the
/// last active admin). Takes effect on their next request.
pub async fn set_admin(db: &ScopedDb, actor: &Actor, id: Uuid, is_admin: bool) -> Result<Person> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let admins = lock_active_admins(&mut tx).await?;
    let target = target(&mut tx, id).await?;
    if target.is_admin != is_admin {
        if !is_admin {
            keep_an_admin(&admins, id, target.is_active_admin())?;
        }
        sqlx::query!(
            "UPDATE core.users SET is_admin = $2 WHERE id = $1",
            id,
            is_admin
        )
        .execute(&mut *tx)
        .await?;
        record::audit(
            &mut tx,
            Audit {
                actor_id: actor.user_id(),
                action: if is_admin {
                    "person.admin_granted"
                } else {
                    "person.admin_revoked"
                },
                space_id: None,
                entity: "person",
                entity_id: id,
                via_admin: true,
                details: json!({}),
            },
        )
        .await?;
        let event = if is_admin {
            "person.admin_granted"
        } else {
            "person.admin_revoked"
        };
        access_changed(&mut tx, actor, event, id).await?;
    }
    let person = load_one(&mut tx, id).await?;
    tx.commit().await?;
    Ok(person)
}

/// What a person holds: preset, extra grants, and the effective set.
pub async fn effective_permissions(
    db: &ScopedDb,
    actor: &Actor,
    id: Uuid,
) -> Result<EffectivePermissions> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let effective = load_effective(&mut tx, id).await?;
    tx.commit().await?;
    Ok(effective)
}

/// Grants an extra permission (idempotent). The key must be registered and
/// not retired.
pub async fn grant(
    db: &ScopedDb,
    actor: &Actor,
    id: Uuid,
    key: &str,
) -> Result<EffectivePermissions> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    target(&mut tx, id).await?;
    let retired = sqlx::query_scalar!(
        r#"SELECT retired_at IS NOT NULL AS "retired!" FROM core.permissions WHERE key = $1"#,
        key,
    )
    .fetch_optional(&mut *tx)
    .await?;
    match retired {
        None => return Err(Error::invalid(format!("{key:?} is not a known permission"))),
        Some(true) => {
            return Err(Error::invalid(format!(
                "{key} belongs to a module that is switched off"
            )));
        }
        Some(false) => {}
    }
    let granted = sqlx::query!(
        "INSERT INTO core.user_permissions (user_id, permission, granted_by) \
         VALUES ($1, $2, $3) ON CONFLICT (user_id, permission) DO NOTHING",
        id,
        key,
        actor.user_id(),
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if granted > 0 {
        record::audit(
            &mut tx,
            Audit {
                actor_id: actor.user_id(),
                action: "person.permission_granted",
                space_id: None,
                entity: "person",
                entity_id: id,
                via_admin: true,
                details: json!({ "permission": key }),
            },
        )
        .await?;
    }
    let effective = load_effective(&mut tx, id).await?;
    tx.commit().await?;
    Ok(effective)
}

/// Revokes an extra permission (idempotent). Permissions from the preset
/// stay: change the preset or give the person another one.
pub async fn revoke(
    db: &ScopedDb,
    actor: &Actor,
    id: Uuid,
    key: &str,
) -> Result<EffectivePermissions> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    target(&mut tx, id).await?;
    let revoked = sqlx::query!(
        "DELETE FROM core.user_permissions WHERE user_id = $1 AND permission = $2",
        id,
        key,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if revoked > 0 {
        record::audit(
            &mut tx,
            Audit {
                actor_id: actor.user_id(),
                action: "person.permission_revoked",
                space_id: None,
                entity: "person",
                entity_id: id,
                via_admin: true,
                details: json!({ "permission": key }),
            },
        )
        .await?;
    }
    let effective = load_effective(&mut tx, id).await?;
    tx.commit().await?;
    Ok(effective)
}

/// The admin flag and status of a person (not the system identity).
struct Target {
    is_admin: bool,
    status: PersonStatus,
}

impl Target {
    fn is_active_admin(&self) -> bool {
        self.is_admin && self.status == PersonStatus::Active
    }
}

async fn target(tx: &mut ScopedTx, id: Uuid) -> Result<Target> {
    let row = sqlx::query!(
        "SELECT is_admin, status FROM core.users WHERE id = $1 AND kind = 'person'",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("person"))?;
    Ok(Target {
        is_admin: row.is_admin,
        status: row.status.parse()?,
    })
}

/// Locks every active admin's row (in id order, so concurrent callers queue
/// instead of deadlocking) and returns their ids. A concurrent demotion that
/// committed first is seen here: `FOR UPDATE` re-reads rows it waited for.
async fn lock_active_admins(tx: &mut ScopedTx) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM core.users \
         WHERE kind = 'person' AND is_admin AND status = 'active' \
         ORDER BY id FOR UPDATE",
    )
    .fetch_all(&mut **tx)
    .await?)
}

fn keep_an_admin(active_admins: &[Uuid], target: Uuid, target_is_active_admin: bool) -> Result<()> {
    if target_is_active_admin && !active_admins.iter().any(|a| *a != target) {
        return Err(Error::conflict(
            "the household needs at least one admin; make someone else admin first",
        ));
    }
    Ok(())
}

async fn require_preset(conn: &mut sqlx::PgConnection, id: Uuid) -> Result<()> {
    let exists = sqlx::query_scalar!("SELECT id FROM core.presets WHERE id = $1", id)
        .fetch_optional(conn)
        .await?;
    match exists {
        Some(_) => Ok(()),
        None => Err(Error::invalid("there is no such preset")),
    }
}

async fn load_one(tx: &mut ScopedTx, id: Uuid) -> Result<Person> {
    load(tx, Some(id), None, 1)
        .await?
        .pop()
        .ok_or_else(|| Error::not_found("person"))
}

async fn load(
    conn: &mut sqlx::PgConnection,
    id: Option<Uuid>,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Person>> {
    let rows = sqlx::query!(
        r#"
        SELECT u.id, u.display_name, u.locale, u.status, u.is_admin, u.created_at, u.version,
               u.preset_id, pr.name AS "preset_name?",
               ARRAY(SELECT up.permission FROM core.user_permissions up
                     WHERE up.user_id = u.id ORDER BY up.permission)
                   AS "extra_permissions!: Vec<String>",
               (SELECT s.id FROM core.spaces s
                WHERE s.kind = 'personal' AND s.owner_id = u.id) AS "personal_space_id?",
               (SELECT max(se.last_seen_at) FROM core.sessions se
                WHERE se.user_id = u.id) AS "last_seen_at?"
        FROM core.users u
        LEFT JOIN core.presets pr ON pr.id = u.preset_id
        WHERE u.kind = 'person'
          AND ($1::uuid IS NULL OR u.id = $1)
          AND ($2::uuid IS NULL OR u.id > $2)
        ORDER BY u.id
        LIMIT $3
        "#,
        id,
        after,
        limit,
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Person {
                id: r.id,
                display_name: r.display_name,
                locale: r.locale,
                status: r.status.parse()?,
                is_admin: r.is_admin,
                preset: r
                    .preset_id
                    .zip(r.preset_name)
                    .map(|(id, name)| PresetRef { id, name }),
                extra_permissions: r.extra_permissions,
                personal_space_id: r.personal_space_id,
                last_seen_at: r.last_seen_at,
                created_at: r.created_at,
                version: r.version,
            })
        })
        .collect()
}

async fn load_effective(tx: &mut ScopedTx, id: Uuid) -> Result<EffectivePermissions> {
    let row = sqlx::query!(
        r#"
        SELECT u.is_admin, u.preset_id, pr.name AS "preset_name?",
               ARRAY(SELECT k FROM unnest(coalesce(pr.permissions, '{}')) AS k ORDER BY k)
                   AS "preset_permissions!: Vec<String>",
               ARRAY(SELECT up.permission FROM core.user_permissions up
                     WHERE up.user_id = u.id ORDER BY up.permission)
                   AS "extra_permissions!: Vec<String>",
               core.effective_permissions(u.id) AS "held!: Vec<String>",
               ARRAY(SELECT p.key FROM core.permissions p
                     WHERE p.retired_at IS NULL ORDER BY p.key) AS "registered!: Vec<String>"
        FROM core.users u
        LEFT JOIN core.presets pr ON pr.id = u.preset_id
        WHERE u.id = $1 AND u.kind = 'person'
        "#,
        id,
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("person"))?;
    let held: BTreeSet<&String> = row.held.iter().collect();
    let inactive_permissions = row
        .preset_permissions
        .iter()
        .chain(&row.extra_permissions)
        .filter(|k| !held.contains(k))
        .cloned()
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect();
    Ok(EffectivePermissions {
        user_id: id,
        is_admin: row.is_admin,
        preset: row
            .preset_id
            .zip(row.preset_name)
            .map(|(id, name)| PresetRef { id, name }),
        preset_permissions: row.preset_permissions,
        extra_permissions: row.extra_permissions,
        inactive_permissions,
        effective: if row.is_admin {
            row.registered
        } else {
            row.held
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_active_admin_stays() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        assert!(keep_an_admin(&[a], a, true).is_err());
        assert!(keep_an_admin(&[a, b], a, true).is_ok());
        // A disabled or non-admin target does not count.
        assert!(keep_an_admin(&[a], b, false).is_ok());
    }

    #[test]
    fn a_patch_tells_null_from_absent() {
        let absent: PersonChange = serde_json::from_str("{}").unwrap();
        assert_eq!(absent.preset_id, None);
        let cleared: PersonChange = serde_json::from_str(r#"{"preset_id": null}"#).unwrap();
        assert_eq!(cleared.preset_id, Some(None));
        let id = Uuid::now_v7();
        let set: PersonChange =
            serde_json::from_str(&format!(r#"{{"preset_id": "{id}"}}"#)).unwrap();
        assert_eq!(set.preset_id, Some(Some(id)));
    }
}
