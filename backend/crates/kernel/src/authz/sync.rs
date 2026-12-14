//! Permission sync: what the running binary declares becomes
//! `core.permissions`.
//!
//! Declared = every kernel area's list ([`kernel_permissions`]), the agent
//! scopes ([`AGENT_SCOPES`]) and every registered module's permissions, in
//! that order; the first declaration of a key wins.
//!
//! * A declared key is inserted, or updated (module, description) and
//!   un-retired.
//! * A key that is no longer declared is marked `retired_at`, never deleted:
//!   `core.user_permissions` cascades on delete, so deleting would drop every
//!   grant of a module that is only switched off for a while. Retired keys
//!   grant nothing (`core.effective_permissions` skips them) and come back
//!   with their grants when the module is registered again.
//! * Preset keys are plain strings (`core.presets.permissions`); a key that
//!   is not registered is ignored until something declares it.
//!
//! Runs in the authz start hook, as system, under a transaction-scoped
//! advisory lock so two instances starting at once do not interleave.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use thuis_db::{ScopedDb, SystemDb};
use utoipa::ToSchema;

use super::kernel_permissions;
use crate::actor::{AGENT_SCOPES, Actor};
use crate::error::{Error, Result};
use crate::module::RegistryInfo;
use crate::permission::{Permission, is_valid_key};

/// Serialises concurrent syncs. ASCII "thuis_pm".
const SYNC_LOCK: i64 = 0x7468_7569_735f_706d;

/// What [`sync_permissions`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Keys declared by this binary.
    pub declared: usize,
    /// Keys registered for the first time.
    pub added: u64,
    /// Existing keys whose module or description changed, or that were
    /// retired and are declared again.
    pub updated: u64,
    /// Keys marked retired because nothing declares them any more.
    pub retired: u64,
}

/// A row of `core.permissions`, for the console's permission switches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RegisteredPermission {
    /// `returns.print`.
    pub key: String,
    /// `returns`.
    pub module: String,
    /// Shown next to the switch.
    pub description: String,
    /// Nothing declares it any more (its module is switched off): it grants
    /// nothing, but grants of it are kept.
    pub retired: bool,
    /// An agent token's right (print agent, backup container) rather than a
    /// person's.
    pub agent_scope: bool,
}

/// Every registered permission, by key; the admin only.
pub async fn registered(db: &ScopedDb, actor: &Actor) -> Result<Vec<RegisteredPermission>> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let rows = sqlx::query!(
        r#"SELECT key, module, description, retired_at IS NOT NULL AS "retired!"
           FROM core.permissions ORDER BY key"#
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows
        .into_iter()
        .map(|r| RegisteredPermission {
            agent_scope: AGENT_SCOPES.contains(&r.key.as_str()),
            key: r.key,
            module: r.module,
            description: r.description,
            retired: r.retired,
        })
        .collect())
}

/// Shown in the console for the agent scopes (an agent token's rights).
fn agent_scope_description(key: &str) -> &'static str {
    match key {
        "printing.agent" => "Print agent: fetch print jobs and report them done",
        "system.backup_report" => "Backup container: report backup runs",
        _ => "Agent scope",
    }
}

/// Every permission this binary declares, deduplicated by key (kernel lists
/// first, then the agent scopes, then the modules). An invalid key is a bug
/// in the binary, so start-up fails with it.
pub fn declared_permissions(registry: &RegistryInfo) -> Result<Vec<Permission>> {
    let agent_scopes = AGENT_SCOPES
        .iter()
        .map(|key| Permission::new(key, agent_scope_description(key)));
    let mut seen = HashSet::new();
    let mut declared = Vec::new();
    for permission in kernel_permissions()
        .into_iter()
        .chain(agent_scopes)
        .chain(registry.permissions().copied())
    {
        if !is_valid_key(permission.key) {
            return Err(Error::internal(format!(
                "permission {:?} is not <area>.<action> in lowercase snake_case",
                permission.key
            )));
        }
        if seen.insert(permission.key) {
            declared.push(permission);
        }
    }
    Ok(declared)
}

/// Upserts the declared permissions and retires the rest (see the module
/// docs). Idempotent.
pub async fn sync_permissions(db: &SystemDb, registry: &RegistryInfo) -> Result<SyncReport> {
    let declared = declared_permissions(registry)?;
    let keys: Vec<String> = declared.iter().map(|p| p.key.to_owned()).collect();
    let modules: Vec<String> = declared.iter().map(|p| p.module().to_owned()).collect();
    let descriptions: Vec<String> = declared.iter().map(|p| p.description.to_owned()).collect();

    let mut tx = db.begin().await?;
    // An advisory lock: runtime API (CONVENTIONS §8).
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(SYNC_LOCK)
        .execute(&mut *tx)
        .await?;

    let upserted = sqlx::query!(
        r#"
        WITH declared AS (
            SELECT d.key, d.module, d.description
            FROM unnest($1::text[], $2::text[], $3::text[]) AS d(key, module, description)
        ), upserted AS (
            INSERT INTO core.permissions AS p (key, module, description)
            SELECT key, module, description FROM declared
            ON CONFLICT (key) DO UPDATE
                SET module = EXCLUDED.module,
                    description = EXCLUDED.description,
                    retired_at = NULL
                WHERE (p.module, p.description, p.retired_at)
                      IS DISTINCT FROM (EXCLUDED.module, EXCLUDED.description, NULL::timestamptz)
            RETURNING (xmax = 0) AS inserted
        )
        SELECT count(*) FILTER (WHERE inserted) AS "added!",
               count(*) FILTER (WHERE NOT inserted) AS "updated!"
        FROM upserted
        "#,
        &keys,
        &modules,
        &descriptions,
    )
    .fetch_one(&mut *tx)
    .await?;

    let retired = sqlx::query!(
        "UPDATE core.permissions SET retired_at = now() \
         WHERE retired_at IS NULL AND NOT (key = ANY ($1::text[]))",
        &keys,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;

    Ok(SyncReport {
        declared: declared.len(),
        added: u64::try_from(upserted.added).unwrap_or_default(),
        updated: u64::try_from(upserted.updated).unwrap_or_default(),
        retired,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::ModuleInfo;

    const DEMO: &[Permission] = &[
        Permission::new("demo.read", "Read"),
        Permission::new("demo.write", "Write"),
    ];

    #[test]
    fn declares_agent_scopes_and_module_permissions_once() {
        let registry = RegistryInfo {
            modules: vec![ModuleInfo {
                key: "demo",
                permissions: DEMO,
                jobs: Vec::new(),
                subscriptions: Vec::new(),
            }],
        };
        let declared = declared_permissions(&registry).unwrap();
        let keys: Vec<&str> = declared.iter().map(|p| p.key).collect();
        for scope in AGENT_SCOPES {
            assert!(keys.contains(scope), "{scope} is not declared");
        }
        assert!(keys.contains(&"demo.read") && keys.contains(&"demo.write"));
        let unique: HashSet<&str> = keys.iter().copied().collect();
        assert_eq!(unique.len(), keys.len());
        assert!(
            declared
                .iter()
                .find(|p| p.key == "printing.agent")
                .is_some_and(|p| !p.description.is_empty())
        );
    }

    #[test]
    fn kernel_lists_hold_valid_keys() {
        for permission in kernel_permissions() {
            assert!(is_valid_key(permission.key), "{}", permission.key);
        }
    }
}
