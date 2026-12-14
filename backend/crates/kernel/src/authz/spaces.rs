//! Spaces: whose data it is.
//!
//! * Every person has one personal space, created with them and owned by
//!   them. It never has other members (the sample household: each person is
//!   Owner of their own space and has Nothing in anyone else's), and it
//!   cannot be deleted: it goes with its person.
//! * Shared spaces (Home, "just the two of us") are created by the admin,
//!   who becomes their first owner. Members are added by owners
//!   ([`members`](super::members)).
//! * Owners rename and soft-delete a shared space; the admin restores it or
//!   removes it for good (only after a soft delete). Kind, owner and
//!   authorship never change through the API (the `core.spaces_guard`
//!   trigger refuses it for owners anyway).
//!
//! Everything here runs as the person (`ScopedDb`): the `core.spaces`
//! policies and guard trigger enforce the same rules again. Who may see a
//! space: its unexpired members while it is not deleted, and the admin.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thuis_db::{ScopedDb, ScopedTx};
use utoipa::ToSchema;
use uuid::Uuid;

use super::record::{self, Audit, Event};
use crate::access::{Access, Decision, SpaceKind, SpaceRole, decide};
use crate::actor::Actor;
use crate::error::{Error, Result};
use crate::page::{Page, PageQuery};
use crate::scope::SpaceScope;

/// A space, as the caller sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Space {
    /// Space id.
    pub id: Uuid,
    /// Personal or shared.
    pub kind: SpaceKind,
    /// Name.
    pub name: String,
    /// The person a personal space belongs to (`null` for shared spaces).
    pub owner_id: Option<Uuid>,
    /// The caller's current role (`null` when the admin is not a member).
    pub role: Option<SpaceRole>,
    /// When the caller's membership ends, if it does.
    pub expires_at: Option<DateTime<Utc>>,
    /// When it was created.
    pub created_at: DateTime<Utc>,
    /// Set when it was deleted (only the admin sees deleted spaces).
    pub deleted_at: Option<DateTime<Utc>>,
    /// Row version, for `If-Match`.
    pub version: i32,
}

/// `POST /spaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NewSpace {
    /// 1-80 characters.
    pub name: String,
}

/// `PATCH /spaces/{id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SpaceChange {
    /// 1-80 characters.
    pub name: String,
}

/// Spaces the caller can see, by id. `scope` as everywhere
/// (`core.space_in_scope`): absent = their personal space and the shared
/// ones, `mine`, `shared`, or `all` (for the admin: every person's space
/// too). `include_deleted` is the admin's, to find spaces to restore.
pub async fn list(
    db: &ScopedDb,
    actor: &Actor,
    scope: Option<SpaceScope>,
    include_deleted: bool,
    page: &PageQuery,
) -> Result<Page<Space>> {
    if include_deleted && !actor.is_admin() {
        return Err(Error::forbidden(
            "only the household admin sees deleted spaces",
        ));
    }
    let mut tx = db.begin().await?;
    let rows = load(
        &mut tx,
        actor,
        None,
        SpaceScope::as_sql(scope),
        include_deleted,
        page.after,
        page.fetch_limit(),
    )
    .await?;
    tx.commit().await?;
    Ok(Page::from_rows(rows, page, |s| s.id))
}

/// One space the caller can see (404 otherwise).
pub async fn get(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<Space> {
    let mut tx = db.begin().await?;
    let space = visible(&mut tx, actor, id).await?;
    tx.commit().await?;
    Ok(space)
}

/// Creates a shared space; the admin only. The admin becomes its first
/// owner, so it is never without one.
pub async fn create(db: &ScopedDb, actor: &Actor, new: &NewSpace) -> Result<Space> {
    actor.require_admin()?;
    let name = check_name(&new.name)?;
    let mut tx = db.begin().await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO core.spaces (kind, name) VALUES ('shared', $1) RETURNING id",
        name,
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO core.space_members (space_id, user_id, role, created_by) \
         VALUES ($1, $2, 'owner', $2)",
        id,
        actor.user_id(),
    )
    .execute(&mut *tx)
    .await?;
    record::audit(
        &mut tx,
        Audit {
            actor_id: actor.user_id(),
            action: "space.created",
            space_id: Some(id),
            entity: "space",
            entity_id: id,
            via_admin: true,
            details: json!({ "name": name }),
        },
    )
    .await?;
    record::emit(
        &mut tx,
        Event {
            actor_id: actor.user_id(),
            event_type: "space.created",
            space_id: Some(id),
            entity: "space",
            entity_id: id,
            payload: json!({ "name": name }),
        },
    )
    .await?;
    let space = visible(&mut tx, actor, id).await?;
    tx.commit().await?;
    Ok(space)
}

/// Renames a space: its owners and the admin (`version` from `If-Match`).
pub async fn rename(
    db: &ScopedDb,
    actor: &Actor,
    id: Uuid,
    version: i32,
    change: &SpaceChange,
) -> Result<Space> {
    let name = check_name(&change.name)?;
    let mut tx = db.begin().await?;
    let space = visible(&mut tx, actor, id).await?;
    let decision = manage(actor, &space)?;
    let updated = sqlx::query_scalar!(
        "UPDATE core.spaces SET name = $3 \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL RETURNING id",
        id,
        version,
        name,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(changed_first());
    }
    record::audit(
        &mut tx,
        Audit {
            actor_id: actor.user_id(),
            action: "space.renamed",
            space_id: Some(id),
            entity: "space",
            entity_id: id,
            via_admin: decision.via_admin(),
            details: json!({ "from": space.name, "to": name }),
        },
    )
    .await?;
    record::emit(
        &mut tx,
        Event {
            actor_id: actor.user_id(),
            event_type: "space.renamed",
            space_id: Some(id),
            entity: "space",
            entity_id: id,
            payload: json!({ "name": name }),
        },
    )
    .await?;
    let space = visible(&mut tx, actor, id).await?;
    tx.commit().await?;
    Ok(space)
}

/// Soft-deletes a shared space: its owners and the admin (`version` from
/// `If-Match`). Its rows stay until the admin restores or removes it; until
/// then it grants nothing to anyone but the admin.
pub async fn delete(db: &ScopedDb, actor: &Actor, id: Uuid, version: i32) -> Result<()> {
    let mut tx = db.begin().await?;
    let space = visible(&mut tx, actor, id).await?;
    if space.kind == SpaceKind::Personal {
        return Err(Error::conflict(
            "a personal space belongs to its person and cannot be deleted",
        ));
    }
    let decision = manage(actor, &space)?;
    if space.version != version {
        return Err(changed_first());
    }
    // The audit row and the event go first: once deleted_at is set, the
    // space grants nothing, and those inserts would be refused (§6).
    record::audit(
        &mut tx,
        Audit {
            actor_id: actor.user_id(),
            action: "space.deleted",
            space_id: Some(id),
            entity: "space",
            entity_id: id,
            via_admin: decision.via_admin(),
            details: json!({ "name": space.name }),
        },
    )
    .await?;
    record::emit(
        &mut tx,
        Event {
            actor_id: actor.user_id(),
            event_type: "space.deleted",
            space_id: Some(id),
            entity: "space",
            entity_id: id,
            payload: json!({}),
        },
    )
    .await?;
    let deleted = sqlx::query!(
        "UPDATE core.spaces SET deleted_at = now() \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL",
        id,
        version,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if deleted == 0 {
        return Err(changed_first());
    }
    tx.commit().await?;
    Ok(())
}

/// Brings back a soft-deleted space with its members and rows; the admin
/// only. Restoring a space that is not deleted changes nothing.
pub async fn restore(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<Space> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let space = visible(&mut tx, actor, id).await?;
    if space.deleted_at.is_some() {
        sqlx::query!("UPDATE core.spaces SET deleted_at = NULL WHERE id = $1", id)
            .execute(&mut *tx)
            .await?;
        record::audit(
            &mut tx,
            Audit {
                actor_id: actor.user_id(),
                action: "space.restored",
                space_id: Some(id),
                entity: "space",
                entity_id: id,
                via_admin: true,
                details: json!({ "name": space.name }),
            },
        )
        .await?;
        record::emit(
            &mut tx,
            Event {
                actor_id: actor.user_id(),
                event_type: "space.restored",
                space_id: Some(id),
                entity: "space",
                entity_id: id,
                payload: json!({ "name": space.name }),
            },
        )
        .await?;
    }
    let space = visible(&mut tx, actor, id).await?;
    tx.commit().await?;
    Ok(space)
}

/// Removes a soft-deleted shared space for good, with everything in it
/// (every module row cascades); the admin only.
pub async fn purge(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<()> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let space = visible(&mut tx, actor, id).await?;
    if space.kind == SpaceKind::Personal {
        return Err(Error::conflict(
            "a personal space belongs to its person and cannot be removed",
        ));
    }
    if space.deleted_at.is_none() {
        return Err(Error::conflict(
            "delete the space first; only a deleted space can be removed for good",
        ));
    }
    record::audit(
        &mut tx,
        Audit {
            actor_id: actor.user_id(),
            action: "space.purged",
            // Becomes NULL with the space (ON DELETE SET NULL); entity_id keeps it.
            space_id: Some(id),
            entity: "space",
            entity_id: id,
            via_admin: true,
            details: json!({ "name": space.name }),
        },
    )
    .await?;
    record::emit(
        &mut tx,
        Event {
            actor_id: actor.user_id(),
            event_type: "space.purged",
            // A space-bound outbox row would be deleted with the space.
            space_id: None,
            entity: "space",
            entity_id: id,
            payload: json!({}),
        },
    )
    .await?;
    sqlx::query!("DELETE FROM core.spaces WHERE id = $1", id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

fn check_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(Error::invalid("a space name needs 1 to 80 characters"));
    }
    Ok(name)
}

fn changed_first() -> Error {
    Error::PreconditionFailed("someone else changed this space first".into())
}

/// Owner or admin, on a space that is not deleted.
fn manage(actor: &Actor, space: &Space) -> Result<Decision> {
    if space.deleted_at.is_some() {
        return Err(Error::conflict("the space is deleted; restore it first"));
    }
    decide(actor, None, space.role, Access::Manage).require()
}

/// The space if the caller may see it: the admin always, others while they
/// hold an unexpired membership and it is not deleted. 404 otherwise.
async fn visible(tx: &mut ScopedTx, actor: &Actor, id: Uuid) -> Result<Space> {
    load(tx, actor, Some(id), Some("all"), actor.is_admin(), None, 1)
        .await?
        .into_iter()
        .find(|s| actor.is_admin() || s.role.is_some())
        .ok_or_else(|| Error::not_found("space"))
}

async fn load(
    tx: &mut ScopedTx,
    actor: &Actor,
    id: Option<Uuid>,
    scope: Option<&str>,
    include_deleted: bool,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Space>> {
    let rows = sqlx::query!(
        r#"
        SELECT s.id, s.kind, s.name, s.owner_id, s.created_at, s.deleted_at, s.version,
               m.role AS "role?", m.expires_at AS "expires_at?"
        FROM core.spaces s
        LEFT JOIN core.space_members m
               ON m.space_id = s.id AND m.user_id = $1
              AND (m.expires_at IS NULL OR m.expires_at > now())
        WHERE ($2::uuid IS NULL OR s.id = $2)
          AND core.space_in_scope(s.id, $3)
          AND (s.deleted_at IS NULL OR $4)
          AND ($5::uuid IS NULL OR s.id > $5)
        ORDER BY s.id
        LIMIT $6
        "#,
        actor.user_id(),
        id,
        scope,
        include_deleted,
        after,
        limit,
    )
    .fetch_all(&mut **tx)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Space {
                id: r.id,
                kind: r.kind.parse()?,
                name: r.name,
                owner_id: r.owner_id,
                role: r.role.map(|role| role.parse()).transpose()?,
                expires_at: r.expires_at,
                created_at: r.created_at,
                deleted_at: r.deleted_at,
                version: r.version,
            })
        })
        .collect()
}
