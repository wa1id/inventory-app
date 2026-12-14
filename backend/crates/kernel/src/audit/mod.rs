//! Audit log: who changed what (`core.audit_log`).
//!
//! **Owner: platform workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! Every change a person makes gets one audit row, written in the same
//! transaction as the change, so both commit or neither does:
//!
//! ```ignore
//! use thuis_kernel::audit::{self, AuditEntry};
//!
//! let decision = /* access::decide(..) or authz::require(..) */;
//! audit::record(&mut tx, AuditEntry::new("returns.case.dropped_off")
//!     .entity("returns.case", case.id)
//!     .space(case.space_id)
//!     .details(json!({ "dropped_off_at": at }))
//!     .via(&decision)).await?;
//! tx.commit().await?;
//! ```
//!
//! * `action` is `<area or module>.<entity>.<verb>` in lowercase snake case
//!   (`returns.case.dropped_off`, `file.renamed`). `entity` is the record's
//!   kind as entity links name it (`returns.case`, `core.file`).
//! * The row is the acting person's own: in a person's transaction
//!   ([`record`]) `actor_id` comes from the transaction's context (the system
//!   identity for scheduled work), never from the entry. Kernel code that
//!   acts for a person with a `SystemTx` after its own check (membership
//!   changes, sign-in, CLI commands) names that person with
//!   [`AuditEntry::actor`] and writes with [`record_system`].
//! * [`record_in`] takes either transaction, for helpers used from both.
//! * `via_admin` is set when the change was allowed only because the actor is
//!   the admin ([`Decision::AllowedViaAdmin`]); it is ignored when the
//!   transaction is not the admin's.
//! * The insert has no `RETURNING`: members may append but not read the log.
//! * `details` is a small JSON object for the console. Never put secrets,
//!   tokens or file contents in it.
//!
//! Reading the log ([`list`]) is for the admin only; members get no access
//! log, and the log records changes, not reads.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use thuis_db::{ScopedTx, SystemTx};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::access::Decision;
use crate::actor::Actor;
use crate::boot::Boot;
use crate::error::{Error, Result};
use crate::page::{Page, PageQuery};
use crate::permission::is_valid_key;

/// One audit row to write. Build it with [`AuditEntry::new`] and the
/// builder methods.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditEntry {
    /// `<area>.<entity>.<verb>`: `file.renamed`, `returns.case.dropped_off`.
    pub action: String,
    /// The record's kind (`core.file`, `returns.case`), if the action is about one.
    pub entity: Option<String>,
    /// The record's id.
    pub entity_id: Option<Uuid>,
    /// The space the record lives in.
    pub space_id: Option<Uuid>,
    /// Small JSON object with what changed (no secrets).
    pub details: serde_json::Value,
    /// Allowed only because the actor is the admin.
    pub via_admin: bool,
    /// Who acted, for [`record_system`] only (kernel code in system context
    /// after its own check). Ignored by [`record`]: there the transaction's
    /// person is the actor.
    pub actor_id: Option<Uuid>,
}

impl AuditEntry {
    /// An entry for `action`, with empty details.
    pub fn new(action: impl Into<String>) -> Self {
        Self {
            action: action.into(),
            entity: None,
            entity_id: None,
            space_id: None,
            details: serde_json::Value::Object(serde_json::Map::new()),
            via_admin: false,
            actor_id: None,
        }
    }

    /// The person who acted, when kernel code writes in system context
    /// ([`record_system`]). Ignored by [`record`].
    #[must_use]
    pub fn actor(mut self, user_id: Uuid) -> Self {
        self.actor_id = Some(user_id);
        self
    }

    /// [`AuditEntry::actor`] when there is one.
    #[must_use]
    pub fn actor_opt(mut self, user_id: Option<Uuid>) -> Self {
        self.actor_id = user_id;
        self
    }

    /// The record the action is about.
    #[must_use]
    pub fn entity(mut self, kind: impl Into<String>, id: Uuid) -> Self {
        self.entity = Some(kind.into());
        self.entity_id = Some(id);
        self
    }

    /// The space the record lives in.
    #[must_use]
    pub fn space(mut self, space_id: Uuid) -> Self {
        self.space_id = Some(space_id);
        self
    }

    /// What changed.
    #[must_use]
    pub fn details(mut self, details: serde_json::Value) -> Self {
        self.details = details;
        self
    }

    /// Marks the entry `via_admin` when `decision` says the admin flag was
    /// what allowed it.
    #[must_use]
    pub fn via(mut self, decision: &Decision) -> Self {
        self.via_admin = matches!(decision, Decision::AllowedViaAdmin);
        self
    }

    /// Sets `via_admin` directly.
    #[must_use]
    pub fn via_admin(mut self, via_admin: bool) -> Self {
        self.via_admin = via_admin;
        self
    }

    /// Checks the action's shape and that `details` is an object
    /// ([`record`] does this too).
    pub fn validate(&self) -> Result<()> {
        if !is_valid_key(&self.action) {
            return Err(Error::internal(format!(
                "audit action {:?} must look like area.entity.verb",
                self.action
            )));
        }
        if !self.details.is_object() {
            return Err(Error::internal("audit details must be a JSON object"));
        }
        Ok(())
    }
}

/// Writes `entry` as the person (or system identity) `tx` acts for, in the
/// same transaction as the change.
pub async fn record(tx: &mut ScopedTx, entry: AuditEntry) -> Result<()> {
    let via_admin = entry.via_admin && tx.is_admin();
    insert(tx, &entry, None, via_admin).await
}

/// Writes `entry` from kernel code in system context. `actor_id` is the
/// entry's [`AuditEntry::actor`] (empty for kernel work without a person),
/// and `via_admin` counts only with an actor. Prefer [`record`] whenever a
/// person or the system identity acts through a `ScopedTx`.
pub async fn record_system(tx: &mut SystemTx, entry: AuditEntry) -> Result<()> {
    let via_admin = entry.via_admin && entry.actor_id.is_some();
    let actor = entry.actor_id;
    insert(tx, &entry, actor, via_admin).await
}

/// A transaction an audit row can be written in: a person's ([`record`]) or
/// the kernel's ([`record_system`]).
pub trait AuditTx: Send {
    /// Writes `entry` in this transaction.
    fn record_entry(&mut self, entry: AuditEntry) -> impl Future<Output = Result<()>> + Send;
}

impl AuditTx for ScopedTx {
    fn record_entry(&mut self, entry: AuditEntry) -> impl Future<Output = Result<()>> + Send {
        record(self, entry)
    }
}

impl AuditTx for SystemTx {
    fn record_entry(&mut self, entry: AuditEntry) -> impl Future<Output = Result<()>> + Send {
        record_system(self, entry)
    }
}

/// [`record`] or [`record_system`], whichever `tx` is.
pub async fn record_in<T: AuditTx>(tx: &mut T, entry: AuditEntry) -> Result<()> {
    tx.record_entry(entry).await
}

async fn insert(
    conn: &mut PgConnection,
    entry: &AuditEntry,
    actor: Option<Uuid>,
    via_admin: bool,
) -> Result<()> {
    entry.validate()?;
    // No RETURNING: the read policy is admin/system only. actor_id defaults to
    // core.current_user_id(), and for people the insert policy pins it there;
    // only system context may name someone else.
    sqlx::query!(
        "INSERT INTO core.audit_log (actor_id, action, entity, entity_id, space_id, via_admin, details) \
         VALUES (coalesce($7, core.current_user_id()), $1, $2, $3, $4, $5, $6)",
        entry.action,
        entry.entity,
        entry.entity_id,
        entry.space_id,
        via_admin,
        entry.details,
        actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Filters of `GET /api/v1/audit` (all optional, combined with AND).
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditFilter {
    /// Only changes by this person.
    pub actor_id: Option<Uuid>,
    /// Only changes in this space.
    pub space_id: Option<Uuid>,
    /// Only changes to records of this kind (`core.file`, `returns.case`).
    pub entity: Option<String>,
    /// Only changes to this record.
    pub entity_id: Option<Uuid>,
    /// Only this action (`file.renamed`).
    pub action: Option<String>,
    /// From this moment (inclusive, RFC 3339).
    pub from: Option<DateTime<Utc>>,
    /// Until this moment (exclusive, RFC 3339).
    pub to: Option<DateTime<Utc>>,
}

/// One audit row, as the console shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct AuditRecord {
    /// Row id (UUIDv7, so newer ids sort later).
    pub id: Uuid,
    /// When the change was committed.
    pub at: DateTime<Utc>,
    /// Who made it (`null` for kernel work without a person).
    pub actor_id: Option<Uuid>,
    /// Their display name ("Thuis" for scheduled work).
    pub actor_name: Option<String>,
    /// What happened: `file.renamed`.
    pub action: String,
    /// The space it happened in.
    pub space_id: Option<Uuid>,
    /// That space's name.
    pub space_name: Option<String>,
    /// The record's kind.
    pub entity: Option<String>,
    /// The record's id.
    pub entity_id: Option<Uuid>,
    /// Allowed only because the actor is the admin.
    pub via_admin: bool,
    /// What changed.
    pub details: serde_json::Value,
}

/// The audit log, newest first, for the admin. `page.after` is the previous
/// page's `next_after`: each page continues further back in time.
pub async fn list(
    tx: &mut ScopedTx,
    actor: &Actor,
    filter: &AuditFilter,
    page: &PageQuery,
) -> Result<Page<AuditRecord>> {
    actor.require_admin()?;
    if let (Some(from), Some(to)) = (filter.from, filter.to)
        && from >= to
    {
        return Err(Error::invalid("from must be before to"));
    }
    let rows = sqlx::query_as!(
        AuditRecord,
        r#"
        SELECT a.id, a.at, a.actor_id, u.display_name AS "actor_name?", a.action,
               a.space_id, s.name AS "space_name?", a.entity, a.entity_id, a.via_admin,
               a.details
        FROM core.audit_log a
        LEFT JOIN core.users u ON u.id = a.actor_id
        LEFT JOIN core.spaces s ON s.id = a.space_id
        WHERE ($1::uuid IS NULL OR a.actor_id = $1)
          AND ($2::uuid IS NULL OR a.space_id = $2)
          AND ($3::text IS NULL OR a.entity = $3)
          AND ($4::uuid IS NULL OR a.entity_id = $4)
          AND ($5::text IS NULL OR a.action = $5)
          AND ($6::timestamptz IS NULL OR a.at >= $6)
          AND ($7::timestamptz IS NULL OR a.at < $7)
          AND ($8::uuid IS NULL OR a.id < $8)
        ORDER BY a.id DESC
        LIMIT $9
        "#,
        filter.actor_id,
        filter.space_id,
        filter.entity,
        filter.entity_id,
        filter.action,
        filter.from,
        filter.to,
        page.after,
        page.fetch_limit(),
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(Page::from_rows(rows, page, |r| r.id))
}

/// Start-up hook (see [`boot::start`](crate::boot::start)). Nothing to start.
pub(crate) async fn start(_boot: &mut Boot<'_>) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_entries_and_rejects_bad_actions() {
        let space = Uuid::now_v7();
        let id = Uuid::now_v7();
        let entry = AuditEntry::new("file.renamed")
            .entity("core.file", id)
            .space(space)
            .details(serde_json::json!({ "name": "a.pdf" }))
            .via(&Decision::AllowedViaAdmin);
        assert_eq!(entry.entity.as_deref(), Some("core.file"));
        assert_eq!(entry.entity_id, Some(id));
        assert_eq!(entry.space_id, Some(space));
        assert!(entry.via_admin);
        assert!(entry.validate().is_ok());
        assert!(!AuditEntry::new("x").via(&Decision::Allowed).via_admin);

        for bad in ["renamed", "File.renamed", "file..renamed", ""] {
            assert!(AuditEntry::new(bad).validate().is_err(), "{bad}");
        }
        assert!(
            AuditEntry::new("file.renamed")
                .details(serde_json::json!([1]))
                .validate()
                .is_err()
        );
    }
}
