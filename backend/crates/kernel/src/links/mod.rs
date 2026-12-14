//! Entity links: joins between any two records of one space
//! (`core.entity_links`): a return to its label file, a return to the photo
//! of its drop-off receipt, an item to its receipt.
//!
//! **Owner: platform workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! **Kinds.** A record is `(kind, id)`, with kind `<module>.<entity>`
//! (`core.file`, `returns.case`). A kind can be linked once its table is
//! registered in `core.entity_kinds`, from the module's own migration:
//!
//! ```sql
//! INSERT INTO core.entity_kinds (kind, table_name, read_permission, write_permission)
//! VALUES ('returns.case', 'returns.cases', 'returns.read', 'returns.write');
//! ```
//!
//! The table needs the standard `id`, `space_id` and `deleted_at` columns.
//!
//! **The same-space rule.** Linking looks both records up in their tables as
//! the acting person (row-level security applies): each must exist, not be
//! deleted, be visible to them, and both must be in the same space, which
//! becomes the link's space. The person needs write access there (RLS checks
//! it again on insert). So a link never reveals or reaches into another
//! space.
//!
//! From module code (the module has checked its own permissions):
//!
//! ```ignore
//! let (link, _created) = links::link(&mut tx, &NewLink {
//!     from: EntityRef::new("returns.case", case.id),
//!     to: EntityRef::new(files::ENTITY, file.id),
//!     relation: "label".into(),
//! }).await?;
//! let all = links::links_of(&mut tx, &EntityRef::new("returns.case", case.id)).await?;
//! links::unlink(&mut tx, link.id).await?;
//! ```
//!
//! The HTTP API (`/api/v1/links`) uses [`create`], [`list`] and [`delete`],
//! which also check the kinds' `read_permission` / `write_permission` and
//! write audit rows. A file that belongs to a module (`core.files.owner_kind`)
//! counts as that kind there: the API needs the kind's read permission to
//! show its links and never links or unlinks it (422); the module does,
//! through its own routes. So a module can trust a link to one of its files:
//! its own code made it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, PgConnection};
use thuis_db::ScopedTx;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::{Access, Decision};
use crate::actor::Actor;
use crate::audit::{self, AuditEntry};
use crate::authz;
use crate::boot::Boot;
use crate::error::{Error, Result};
use crate::files;
use crate::page::{Page, PageQuery};
use crate::permission::is_snake_segment;

/// The kind audit rows use for links.
pub const ENTITY: &str = "core.entity_link";

/// One end of a link.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
pub struct EntityRef {
    /// `<module>.<entity>`: `core.file`, `returns.case`.
    pub kind: String,
    /// The record's id.
    pub id: Uuid,
}

impl EntityRef {
    /// `(kind, id)`.
    pub fn new(kind: impl Into<String>, id: Uuid) -> Self {
        Self {
            kind: kind.into(),
            id,
        }
    }
}

/// A link to create.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NewLink {
    /// The record the link starts at (`returns.case`).
    pub from: EntityRef,
    /// The record it points to (`core.file`).
    pub to: EntityRef,
    /// What the second is to the first: `label`, `receipt`, `proof_of_sending`.
    pub relation: String,
}

/// A link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Link {
    /// Link id.
    pub id: Uuid,
    /// The space both records (and the link) live in.
    pub space_id: Uuid,
    /// From.
    pub from: EntityRef,
    /// To.
    pub to: EntityRef,
    /// The relation.
    pub relation: String,
    /// Who linked them.
    pub created_by: Option<Uuid>,
    /// When.
    pub created_at: DateTime<Utc>,
    /// Row version, for `If-Match` on delete.
    pub version: i32,
}

struct Row {
    id: Uuid,
    space_id: Uuid,
    from_kind: String,
    from_id: Uuid,
    to_kind: String,
    to_id: Uuid,
    relation: String,
    created_by: Option<Uuid>,
    created_at: DateTime<Utc>,
    version: i32,
}

impl From<Row> for Link {
    fn from(r: Row) -> Self {
        Self {
            id: r.id,
            space_id: r.space_id,
            from: EntityRef::new(r.from_kind, r.from_id),
            to: EntityRef::new(r.to_kind, r.to_id),
            relation: r.relation,
            created_by: r.created_by,
            created_at: r.created_at,
            version: r.version,
        }
    }
}

/// A registered kind.
#[derive(Debug, Clone)]
struct Kind {
    schema: String,
    table: String,
    read_permission: Option<String>,
    write_permission: Option<String>,
}

async fn kind(conn: &mut PgConnection, kind: &str) -> Result<Kind> {
    let row = sqlx::query!(
        "SELECT table_name, read_permission, write_permission \
         FROM core.entity_kinds WHERE kind = $1",
        kind
    )
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| Error::invalid(format!("{kind:?} cannot be linked")))?;
    // The table name is checked by the column's CHECK; check again before it
    // becomes part of a statement.
    let (schema, table) = row
        .table_name
        .split_once('.')
        .filter(|(s, t)| is_snake_segment(s) && is_snake_segment(t))
        .ok_or_else(|| Error::internal(format!("entity kind {kind} has a bad table name")))?;
    Ok(Kind {
        schema: schema.to_owned(),
        table: table.to_owned(),
        read_permission: row.read_permission,
        write_permission: row.write_permission,
    })
}

/// The record's space, as the acting person sees it (`None`: missing,
/// deleted, or not visible to them).
async fn space_of(conn: &mut PgConnection, kind: &Kind, id: Uuid) -> Result<Option<Uuid>> {
    let sql = format!(
        "SELECT space_id FROM \"{}\".\"{}\" WHERE id = $1 AND deleted_at IS NULL",
        kind.schema, kind.table
    );
    // Runtime API: the table comes from core.entity_kinds (validated
    // identifiers, quoted), so the macros cannot check it.
    let space: Option<Uuid> = sqlx::query_scalar(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(conn)
        .await?;
    Ok(space)
}

fn check_relation(relation: &str) -> Result<()> {
    if is_snake_segment(relation) && relation.len() <= 64 {
        Ok(())
    } else {
        Err(Error::invalid(
            "relation must be lowercase letters, digits and underscores, like receipt",
        ))
    }
}

/// Resolves both ends: their kinds, and the one space they share.
async fn resolve(conn: &mut PgConnection, new: &NewLink) -> Result<(Kind, Kind, Uuid)> {
    check_relation(&new.relation)?;
    if new.from == new.to {
        return Err(Error::invalid("a record cannot be linked to itself"));
    }
    let from_kind = kind(conn, &new.from.kind).await?;
    let to_kind = kind(conn, &new.to.kind).await?;
    let from_space = space_of(conn, &from_kind, new.from.id)
        .await?
        .ok_or_else(|| Error::not_found(new.from.kind.clone()))?;
    let to_space = space_of(conn, &to_kind, new.to.id)
        .await?
        .ok_or_else(|| Error::not_found(new.to.kind.clone()))?;
    if from_space != to_space {
        return Err(Error::invalid("both records must be in the same space"));
    }
    Ok((from_kind, to_kind, from_space))
}

async fn insert(conn: &mut PgConnection, space_id: Uuid, new: &NewLink) -> Result<(Link, bool)> {
    let inserted = sqlx::query_as!(
        Row,
        "INSERT INTO core.entity_links (space_id, from_kind, from_id, to_kind, to_id, relation) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (space_id, from_kind, from_id, to_kind, to_id, relation) \
             WHERE deleted_at IS NULL DO NOTHING \
         RETURNING id, space_id, from_kind, from_id, to_kind, to_id, relation, \
                   created_by, created_at, version",
        space_id,
        new.from.kind,
        new.from.id,
        new.to.kind,
        new.to.id,
        new.relation,
    )
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(row) = inserted {
        return Ok((row.into(), true));
    }
    let existing = sqlx::query_as!(
        Row,
        "SELECT id, space_id, from_kind, from_id, to_kind, to_id, relation, \
                created_by, created_at, version \
         FROM core.entity_links \
         WHERE space_id = $1 AND from_kind = $2 AND from_id = $3 AND to_kind = $4 \
           AND to_id = $5 AND relation = $6 AND deleted_at IS NULL",
        space_id,
        new.from.kind,
        new.from.id,
        new.to.kind,
        new.to.id,
        new.relation,
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok((existing.into(), false))
}

/// Links two records of one space as the person `tx` acts for. Idempotent:
/// the same live link again returns it with `false`. Errors: 422 for an
/// unregistered kind, a bad relation, a self-link or records in different
/// spaces; 404 when a record is missing or not visible; 403 without write
/// access to the space.
pub async fn link(tx: &mut ScopedTx, new: &NewLink) -> Result<(Link, bool)> {
    let (_, _, space_id) = resolve(tx, new).await?;
    insert(tx, space_id, new).await
}

/// Soft-deletes a link. `false` when it was not there (or not visible).
pub async fn unlink(tx: &mut ScopedTx, id: Uuid) -> Result<bool> {
    let done = sqlx::query!(
        "UPDATE core.entity_links SET deleted_at = now() WHERE id = $1 AND deleted_at IS NULL",
        id
    )
    .execute(&mut **tx)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Every live link from or to `entity` that the person can see.
pub async fn links_of(tx: &mut ScopedTx, entity: &EntityRef) -> Result<Vec<Link>> {
    let rows = sqlx::query_as!(
        Row,
        "SELECT id, space_id, from_kind, from_id, to_kind, to_id, relation, \
                created_by, created_at, version \
         FROM core.entity_links \
         WHERE deleted_at IS NULL \
           AND ((from_kind = $1 AND from_id = $2) OR (to_kind = $1 AND to_id = $2)) \
         ORDER BY id",
        entity.kind,
        entity.id,
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

fn require_kind_permission(actor: &Actor, permission: Option<&String>) -> Result<()> {
    match permission {
        Some(p) => actor.require_permission(p),
        None => Ok(()),
    }
}

/// The API's rule for a file that belongs to a module (`owner_kind`, a
/// return's label or receipt, an item photo): it is that kind's, so the
/// links API neither links nor unlinks it. Its module does, through its own
/// routes and rules (a receipt through `PUT /returns/cases/{id}/receipt`).
/// 404 for someone who may not see the kind (as `/files` answers), 422 for
/// the others. A plain file and every other record pass.
async fn refuse_module_file(tx: &mut ScopedTx, actor: &Actor, end: &EntityRef) -> Result<()> {
    if end.kind != files::ENTITY {
        return Ok(());
    }
    let Some(owner) = files::owner_of(tx, end.id).await? else {
        return Ok(());
    };
    if owner
        .read_permission
        .as_deref()
        .is_some_and(|p| !actor.has_permission(p))
    {
        return Err(Error::not_found(files::ENTITY));
    }
    Err(Error::invalid(format!(
        "this file belongs to {}: link or unlink it through that module",
        owner.kind
    )))
}

/// `POST /api/v1/links`: [`link`] plus the kinds' write permissions, a
/// Rust-side write check on the space, and an audit row (`link.created`).
/// A file that belongs to a module is refused ([`refuse_module_file`]).
pub async fn create(tx: &mut ScopedTx, actor: &Actor, new: &NewLink) -> Result<(Link, bool)> {
    let (from_kind, to_kind, space_id) = resolve(tx, new).await?;
    refuse_module_file(tx, actor, &new.from).await?;
    refuse_module_file(tx, actor, &new.to).await?;
    require_kind_permission(actor, from_kind.write_permission.as_ref())?;
    require_kind_permission(actor, to_kind.write_permission.as_ref())?;
    let decision = authz::require(tx, actor, None, space_id, Access::Write).await?;
    let (link, created) = insert(tx, space_id, new).await?;
    if created {
        audit_link(tx, "link.created", &link, &decision).await?;
    }
    Ok((link, created))
}

async fn audit_link(
    tx: &mut ScopedTx,
    action: &str,
    link: &Link,
    decision: &Decision,
) -> Result<()> {
    audit::record(
        tx,
        AuditEntry::new(action)
            .entity(ENTITY, link.id)
            .space(link.space_id)
            .details(serde_json::json!({
                "from": link.from, "to": link.to, "relation": link.relation,
            }))
            .via(decision),
    )
    .await
}

/// `GET /api/v1/links?kind=&id=`.
#[derive(Debug, Clone, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LinksQuery {
    /// The record's kind (`returns.case`).
    pub kind: String,
    /// The record's id.
    pub id: Uuid,
}

/// `GET /api/v1/links`: the record must be visible (404) and the person must
/// hold its kind's read permission; links whose other end needs a read
/// permission they lack are left out. A file that belongs to a module needs
/// its kind's read permission, at either end (as on `/files`).
pub async fn list(
    tx: &mut ScopedTx,
    actor: &Actor,
    query: &LinksQuery,
    page: &PageQuery,
) -> Result<Page<Link>> {
    let k = kind(tx, &query.kind).await?;
    require_kind_permission(actor, k.read_permission.as_ref())?;
    if space_of(tx, &k, query.id).await?.is_none() {
        return Err(Error::not_found(query.kind.clone()));
    }
    if query.kind == files::ENTITY
        && let Some(owner) = files::owner_of(tx, query.id).await?
        && owner
            .read_permission
            .as_deref()
            .is_some_and(|p| !actor.has_permission(p))
    {
        return Err(Error::not_found(files::ENTITY));
    }
    let permissions: Vec<String> = actor.permissions().iter().cloned().collect();
    let rows = sqlx::query_as!(
        Row,
        "SELECT l.id, l.space_id, l.from_kind, l.from_id, l.to_kind, l.to_id, l.relation, \
                l.created_by, l.created_at, l.version \
         FROM core.entity_links l \
         JOIN core.entity_kinds other \
           ON other.kind = CASE WHEN l.from_kind = $1 AND l.from_id = $2 \
                                THEN l.to_kind ELSE l.from_kind END \
         LEFT JOIN core.files other_file \
           ON other.kind = 'core.file' \
          AND other_file.id = CASE WHEN l.from_kind = $1 AND l.from_id = $2 \
                                   THEN l.to_id ELSE l.from_id END \
         LEFT JOIN core.entity_kinds file_owner ON file_owner.kind = other_file.owner_kind \
         WHERE l.deleted_at IS NULL \
           AND ((l.from_kind = $1 AND l.from_id = $2) OR (l.to_kind = $1 AND l.to_id = $2)) \
           AND ($3 OR other.read_permission IS NULL OR other.read_permission = ANY($4)) \
           AND ($3 OR file_owner.read_permission IS NULL \
                OR file_owner.read_permission = ANY($4)) \
           AND ($5::uuid IS NULL OR l.id > $5) \
         ORDER BY l.id LIMIT $6",
        query.kind,
        query.id,
        actor.is_admin(),
        &permissions,
        page.after,
        page.fetch_limit(),
    )
    .fetch_all(&mut **tx)
    .await?;
    let links: Vec<Link> = rows.into_iter().map(Into::into).collect();
    Ok(Page::from_rows(links, page, |l| l.id))
}

/// `DELETE /api/v1/links/{id}`: the kinds' write permissions, write access to
/// the space, and the version (`If-Match`). Audited as `link.deleted`. A
/// link of a file that belongs to a module is its module's to remove
/// ([`refuse_module_file`]).
pub async fn delete(tx: &mut ScopedTx, actor: &Actor, id: Uuid, version: i32) -> Result<()> {
    let row = sqlx::query_as!(
        Row,
        "SELECT id, space_id, from_kind, from_id, to_kind, to_id, relation, \
                created_by, created_at, version \
         FROM core.entity_links WHERE id = $1 AND deleted_at IS NULL",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| Error::not_found("link"))?;
    let link: Link = row.into();
    refuse_module_file(tx, actor, &link.from).await?;
    refuse_module_file(tx, actor, &link.to).await?;
    for end in [&link.from, &link.to] {
        // A kind unregistered since the link was made still unlinks.
        if let Ok(k) = kind(tx, &end.kind).await {
            require_kind_permission(actor, k.write_permission.as_ref())?;
        }
    }
    let decision = authz::require(tx, actor, None, link.space_id, Access::Write).await?;
    let done = sqlx::query!(
        "UPDATE core.entity_links SET deleted_at = now() \
         WHERE id = $1 AND version = $2 AND deleted_at IS NULL",
        id,
        version
    )
    .execute(&mut **tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(Error::PreconditionFailed(
            "someone else changed this link first".into(),
        ));
    }
    audit_link(tx, "link.deleted", &link, &decision).await
}

/// Start-up hook (see [`boot::start`](crate::boot::start)). Nothing to start.
pub(crate) async fn start(_boot: &mut Boot<'_>) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relations_are_snake_case() {
        assert!(check_relation("receipt").is_ok());
        assert!(check_relation("proof_of_sending").is_ok());
        assert!(check_relation("Receipt").is_err());
        assert!(check_relation("a b").is_err());
        assert!(check_relation("").is_err());
        assert!(check_relation(&"x".repeat(65)).is_err());
    }
}
