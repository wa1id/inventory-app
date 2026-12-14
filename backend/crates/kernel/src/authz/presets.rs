//! Presets: named permission bundles a person gets (Partner, Kid,
//! House-sitter), plus any extra permissions the admin grants them.
//!
//! * Seeded by migration 1200 with the sample household's keys
//!   (`inventory.*`, `returns.*`, `printing.print`).
//! * A preset stores key strings. Keys that are not registered, or are
//!   retired, are kept but grant nothing until something declares them
//!   (`active_permissions` vs `inactive_permissions`).
//! * A change takes effect on each holder's next request: the session
//!   lookup reads the preset every time.
//!
//! Admin only. Reads and writes run as the admin (`ScopedDb`; the
//! `core.presets` policies allow the admin to write).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thuis_db::ScopedDb;
use utoipa::ToSchema;
use uuid::Uuid;

use super::record::{self, Audit};
use crate::actor::Actor;
use crate::error::{Error, Result};
use crate::permission::is_valid_key;

/// Most keys one preset may hold.
pub const MAX_KEYS: usize = 200;

/// A preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Preset {
    /// Preset id.
    pub id: Uuid,
    /// "Partner".
    pub name: String,
    /// What it is for, shown in the console.
    pub description: String,
    /// The keys it stores, sorted.
    pub permissions: Vec<String>,
    /// The keys that currently grant something (registered, not retired).
    pub active_permissions: Vec<String>,
    /// Stored keys nothing declares at the moment: ignored until a module
    /// (or kernel area) declares them.
    pub inactive_permissions: Vec<String>,
    /// How many people have this preset.
    pub people: i64,
    /// Row version, for `If-Match`.
    pub version: i32,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// `PUT /presets/{id}`: the whole preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PresetUpdate {
    /// 1-60 characters, unique.
    pub name: String,
    /// Up to 200 characters.
    #[serde(default)]
    pub description: String,
    /// Permission keys (`returns.print`). Keys of modules that are not
    /// registered are accepted and ignored until they are.
    pub permissions: Vec<String>,
}

/// Every preset, by name.
pub async fn list(db: &ScopedDb, actor: &Actor) -> Result<Vec<Preset>> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let presets = load(&mut tx, None).await?;
    tx.commit().await?;
    Ok(presets)
}

/// One preset.
pub async fn get(db: &ScopedDb, actor: &Actor, id: Uuid) -> Result<Preset> {
    actor.require_admin()?;
    let mut tx = db.begin().await?;
    let preset = load(&mut tx, Some(id))
        .await?
        .pop()
        .ok_or_else(|| Error::not_found("preset"))?;
    tx.commit().await?;
    Ok(preset)
}

/// Replaces a preset's name, description and keys (`version` from
/// `If-Match`).
pub async fn update(
    db: &ScopedDb,
    actor: &Actor,
    id: Uuid,
    version: i32,
    change: &PresetUpdate,
) -> Result<Preset> {
    actor.require_admin()?;
    let name = change.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(Error::invalid("a preset name needs 1 to 60 characters"));
    }
    let description = change.description.trim();
    if description.chars().count() > 200 {
        return Err(Error::invalid("a description has at most 200 characters"));
    }
    let keys = normalise_keys(&change.permissions)?;

    let mut tx = db.begin().await?;
    let taken = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM core.presets WHERE name = $1 AND id <> $2) AS "taken!""#,
        name,
        id,
    )
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(Error::conflict("another preset already has this name"));
    }
    let updated = sqlx::query_scalar!(
        "UPDATE core.presets SET name = $3, description = $4, permissions = $5 \
         WHERE id = $1 AND version = $2 RETURNING id",
        id,
        version,
        name,
        description,
        &keys,
    )
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        let exists = sqlx::query_scalar!("SELECT id FROM core.presets WHERE id = $1", id)
            .fetch_optional(&mut *tx)
            .await?;
        return Err(match exists {
            Some(_) => Error::PreconditionFailed("someone else changed this preset first".into()),
            None => Error::not_found("preset"),
        });
    }
    record::audit(
        &mut tx,
        Audit {
            actor_id: actor.user_id(),
            action: "preset.updated",
            space_id: None,
            entity: "preset",
            entity_id: id,
            via_admin: true,
            details: json!({ "name": name, "permissions": keys }),
        },
    )
    .await?;
    let preset = load(&mut tx, Some(id))
        .await?
        .pop()
        .ok_or_else(|| Error::not_found("preset"))?;
    tx.commit().await?;
    Ok(preset)
}

/// Checks, deduplicates and sorts permission keys.
pub fn normalise_keys(keys: &[String]) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    for key in keys {
        let key = key.trim();
        if !is_valid_key(key) {
            return Err(Error::invalid(format!(
                "{key:?} is not a permission key (like returns.print)"
            )));
        }
        out.insert(key.to_owned());
    }
    if out.len() > MAX_KEYS {
        return Err(Error::invalid(format!(
            "a preset holds at most {MAX_KEYS} permissions"
        )));
    }
    Ok(out.into_iter().collect())
}

async fn load(tx: &mut thuis_db::ScopedTx, id: Option<Uuid>) -> Result<Vec<Preset>> {
    let rows = sqlx::query!(
        r#"
        SELECT pr.id, pr.name, pr.description, pr.version, pr.updated_at,
               ARRAY(SELECT k FROM unnest(pr.permissions) AS k ORDER BY k) AS "permissions!: Vec<String>",
               ARRAY(
                   SELECT k FROM unnest(pr.permissions) AS k
                   WHERE EXISTS (SELECT 1 FROM core.permissions p
                                 WHERE p.key = k AND p.retired_at IS NULL)
                   ORDER BY k
               ) AS "active!: Vec<String>",
               (SELECT count(*) FROM core.users u
                WHERE u.preset_id = pr.id AND u.kind = 'person') AS "people!"
        FROM core.presets pr
        WHERE ($1::uuid IS NULL OR pr.id = $1)
        ORDER BY pr.name, pr.id
        "#,
        id,
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let inactive_permissions = r
                .permissions
                .iter()
                .filter(|k| !r.active.contains(k))
                .cloned()
                .collect();
            Preset {
                id: r.id,
                name: r.name,
                description: r.description,
                permissions: r.permissions,
                active_permissions: r.active,
                inactive_permissions,
                people: r.people,
                version: r.version,
                updated_at: r.updated_at,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_checked_deduplicated_and_sorted() {
        let keys = ["returns.print", " inventory.read", "returns.print"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(
            normalise_keys(&keys).unwrap(),
            vec!["inventory.read".to_owned(), "returns.print".to_owned()]
        );
        assert!(normalise_keys(&["Returns".to_owned()]).is_err());
        let many: Vec<String> = (0..=MAX_KEYS).map(|i| format!("m.k{i}")).collect();
        assert!(normalise_keys(&many).is_err());
    }
}
