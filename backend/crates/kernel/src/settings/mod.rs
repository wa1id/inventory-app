//! Settings: household, per-space and per-person values (`core.settings`).
//!
//! **Owner: platform workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! Only registered keys exist. Each [`SettingDef`] names its key, the scopes
//! it can be set at, its default (JSON) and a validator; a key nobody set
//! reads as its default. Secrets never go here (see `secrets`).
//!
//! | Scope | Read by | Changed by |
//! |---|---|---|
//! | global (household) | every signed-in person | the admin |
//! | a space | its members (viewer and up) | its owners, the admin |
//! | a person | that person | that person |
//!
//! Changes are optimistic: `PUT` carries `If-Match` with the version read
//! (`"0"` when the key is still at its default), so two people editing at
//! once cannot overwrite each other silently (412).
//!
//! **Adding a setting** (kernel): add a [`SettingDef`] to a
//! `pub const SETTINGS: &[SettingDef]` list in [`SOURCES`]. Module settings
//! need a `Module::settings()` hook first (see [`SOURCES`]). Reading one
//! from code, as the person it is for:
//!
//! ```ignore
//! let name: String = settings::effective_as(&mut tx, "household.name", None, None).await?;
//! let color: String = settings::effective_as(&mut tx, "space.color", Some(space_id), None).await?;
//! ```

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use thuis_db::ScopedTx;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::access::{Access, Decision};
use crate::actor::Actor;
use crate::audit::{self, AuditEntry};
use crate::authz;
use crate::boot::Boot;
use crate::error::{Error, Result};

/// Where a setting can be set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SettingScope {
    /// The whole household.
    Global,
    /// One space.
    Space,
    /// One person.
    Person,
}

impl SettingScope {
    /// `global`, `space`, `person`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Space => "space",
            Self::Person => "person",
        }
    }
}

/// A registered setting.
#[derive(Debug, Clone, Copy)]
pub struct SettingDef {
    /// `<area or module>.<name>`: `household.name`.
    pub key: &'static str,
    /// What it does, for the console.
    pub description: &'static str,
    /// Where it can be set. A narrower scope wins over a wider one in
    /// [`effective`] (person > space > global > default).
    pub scopes: &'static [SettingScope],
    /// The value when nobody set it, as JSON text.
    pub default: &'static str,
    /// Checks a new value; the message is shown to the person.
    pub validate: fn(&Value) -> std::result::Result<(), String>,
}

impl SettingDef {
    /// The default as JSON.
    pub fn default_value(&self) -> Result<Value> {
        serde_json::from_str(self.default)
            .map_err(|e| Error::internal(format!("setting {} has a bad default: {e}", self.key)))
    }

    /// Whether it can be set at `scope`.
    pub fn allows(&self, scope: SettingScope) -> bool {
        self.scopes.contains(&scope)
    }
}

fn household_name(v: &Value) -> std::result::Result<(), String> {
    match v.as_str().map(str::trim) {
        Some(s) if (1..=80).contains(&s.chars().count()) => Ok(()),
        _ => Err("the household name must be 1 to 80 characters".into()),
    }
}

/// Colours a space can have in the apps.
pub const SPACE_COLORS: &[&str] = &[
    "blue", "green", "orange", "red", "purple", "pink", "yellow", "teal", "gray",
];

fn space_color(v: &Value) -> std::result::Result<(), String> {
    match v.as_str() {
        Some(s) if SPACE_COLORS.contains(&s) => Ok(()),
        _ => Err(format!(
            "the colour must be one of {}",
            SPACE_COLORS.join(", ")
        )),
    }
}

fn home_space(v: &Value) -> std::result::Result<(), String> {
    match v {
        Value::Null => Ok(()),
        Value::String(s) if Uuid::parse_str(s).is_ok() => Ok(()),
        _ => Err("the home space must be a space id or null".into()),
    }
}

/// The kernel's settings.
pub const KERNEL_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "household.name",
        description: "The household's name, shown in the apps.",
        scopes: &[SettingScope::Global],
        default: r#""Thuis""#,
        validate: household_name,
    },
    SettingDef {
        key: "space.color",
        description: "The colour a space has in the apps.",
        scopes: &[SettingScope::Space],
        default: r#""blue""#,
        validate: space_color,
    },
    SettingDef {
        key: "person.home_space",
        description: "The space the apps open on (null: the personal space).",
        scopes: &[SettingScope::Person],
        default: "null",
        validate: home_space,
    },
];

/// Every settings list.
///
/// TODO(integration): modules are crates that depend on the kernel, so their
/// `SETTINGS` lists cannot be named in this const. When the first module has
/// settings, add a `Module::settings()` hook and build the registry from the
/// module registry at start-up.
pub const SOURCES: &[&[SettingDef]] = &[KERNEL_SETTINGS];

/// Every registered setting.
pub fn registry() -> impl Iterator<Item = &'static SettingDef> {
    SOURCES.iter().flat_map(|list| list.iter())
}

/// The setting `key`, if registered.
pub fn find(key: &str) -> Option<&'static SettingDef> {
    registry().find(|d| d.key == key)
}

/// Largest stored value, as JSON text.
pub const MAX_VALUE_BYTES: usize = 16 * 1024;

/// Which row a setting lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// The household's.
    Global,
    /// A space's.
    Space(Uuid),
    /// A person's.
    Person(Uuid),
}

impl Target {
    /// The scope.
    pub fn scope(self) -> SettingScope {
        match self {
            Self::Global => SettingScope::Global,
            Self::Space(_) => SettingScope::Space,
            Self::Person(_) => SettingScope::Person,
        }
    }

    fn space_id(self) -> Option<Uuid> {
        match self {
            Self::Space(id) => Some(id),
            _ => None,
        }
    }

    fn user_id(self) -> Option<Uuid> {
        match self {
            Self::Person(id) => Some(id),
            _ => None,
        }
    }
}

/// A setting as the API shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SettingValue {
    /// `household.name`.
    pub key: String,
    /// Where this value is set.
    pub scope: SettingScope,
    /// What it does.
    pub description: String,
    /// The value (the default when nobody set it).
    pub value: Value,
    /// Nobody set it here.
    pub is_default: bool,
    /// Version for `If-Match`; `0` while it is the default.
    pub version: i32,
    /// Who changed it last.
    pub updated_by: Option<Uuid>,
    /// When.
    pub updated_at: Option<DateTime<Utc>>,
}

/// `PUT` body.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingWrite {
    /// The new value (JSON; its shape depends on the key).
    pub value: Value,
}

struct Row {
    key: String,
    value: Value,
    version: i32,
    updated_by: Option<Uuid>,
    updated_at: DateTime<Utc>,
}

fn present(def: &SettingDef, scope: SettingScope, row: Option<Row>) -> Result<SettingValue> {
    Ok(match row {
        Some(r) => SettingValue {
            key: r.key,
            scope,
            description: def.description.to_owned(),
            value: r.value,
            is_default: false,
            version: r.version,
            updated_by: r.updated_by,
            updated_at: Some(r.updated_at),
        },
        None => SettingValue {
            key: def.key.to_owned(),
            scope,
            description: def.description.to_owned(),
            value: def.default_value()?,
            is_default: true,
            version: 0,
            updated_by: None,
            updated_at: None,
        },
    })
}

/// The Rust-side check; RLS checks the same again. The decision is `None`
/// when the check is not about a space.
async fn check(
    tx: &mut ScopedTx,
    actor: &Actor,
    target: Target,
    write: bool,
) -> Result<Option<Decision>> {
    match target {
        Target::Global if write => actor.require_admin().map(|()| None),
        Target::Global => Ok(None),
        Target::Space(space) => {
            let access = if write { Access::Manage } else { Access::Read };
            authz::require(tx, actor, None, space, access)
                .await
                .map(Some)
        }
        Target::Person(user) if user == actor.user_id() => Ok(None),
        Target::Person(_) => Err(Error::forbidden("these are someone else's settings")),
    }
}

fn def_for(key: &str, target: Target) -> Result<&'static SettingDef> {
    find(key)
        .filter(|d| d.allows(target.scope()))
        .ok_or_else(|| Error::not_found("setting"))
}

async fn stored(conn: &mut PgConnection, target: Target, key: Option<&str>) -> Result<Vec<Row>> {
    let rows = sqlx::query_as!(
        Row,
        "SELECT key, value, version, updated_by, updated_at FROM core.settings \
         WHERE space_id IS NOT DISTINCT FROM $1 AND user_id IS NOT DISTINCT FROM $2 \
           AND ($3::text IS NULL OR key = $3)",
        target.space_id(),
        target.user_id(),
        key,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows)
}

/// Every setting of `target`'s scope, set or default, by key.
pub async fn list(tx: &mut ScopedTx, actor: &Actor, target: Target) -> Result<Vec<SettingValue>> {
    check(tx, actor, target, false).await?;
    let mut rows = stored(tx, target, None).await?;
    let mut out = Vec::new();
    for def in registry().filter(|d| d.allows(target.scope())) {
        let row = rows
            .iter()
            .position(|r| r.key == def.key)
            .map(|i| rows.swap_remove(i));
        out.push(present(def, target.scope(), row)?);
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

/// One setting of `target` (404 for a key that does not exist at that scope).
pub async fn get(
    tx: &mut ScopedTx,
    actor: &Actor,
    target: Target,
    key: &str,
) -> Result<SettingValue> {
    let def = def_for(key, target)?;
    check(tx, actor, target, false).await?;
    let row = stored(tx, target, Some(key)).await?.pop();
    present(def, target.scope(), row)
}

/// Sets a value if it is still at `version` (`0`: still the default).
/// Validated by the key's rule (422), 412 when someone changed it first.
/// Audited as `setting.updated`.
pub async fn put(
    tx: &mut ScopedTx,
    actor: &Actor,
    target: Target,
    key: &str,
    version: i32,
    value: Value,
) -> Result<SettingValue> {
    let def = def_for(key, target)?;
    let decision = check(tx, actor, target, true).await?;
    if serde_json::to_vec(&value).map_or(usize::MAX, |v| v.len()) > MAX_VALUE_BYTES {
        return Err(Error::invalid("the value is too large"));
    }
    (def.validate)(&value).map_err(Error::invalid)?;
    let row = if version == 0 {
        sqlx::query_as!(
            Row,
            "INSERT INTO core.settings (key, space_id, user_id, value) VALUES ($1, $2, $3, $4) \
             ON CONFLICT ON CONSTRAINT settings_unique DO NOTHING \
             RETURNING key, value, version, updated_by, updated_at",
            key,
            target.space_id(),
            target.user_id(),
            value,
        )
        .fetch_optional(&mut **tx)
        .await?
    } else {
        sqlx::query_as!(
            Row,
            "UPDATE core.settings SET value = $5 \
             WHERE key = $1 AND space_id IS NOT DISTINCT FROM $2 \
               AND user_id IS NOT DISTINCT FROM $3 AND version = $4 \
             RETURNING key, value, version, updated_by, updated_at",
            key,
            target.space_id(),
            target.user_id(),
            version,
            value,
        )
        .fetch_optional(&mut **tx)
        .await?
    };
    let Some(row) = row else {
        return Err(Error::PreconditionFailed(
            "someone else changed this setting first".into(),
        ));
    };
    let saved = present(def, target.scope(), Some(row))?;
    audit_change(
        tx,
        "setting.updated",
        target,
        key,
        Some(&saved.value),
        decision,
    )
    .await?;
    Ok(saved)
}

/// Back to the default, if still at `version`. Nothing to do when it is
/// already the default. Audited as `setting.reset`.
pub async fn reset(
    tx: &mut ScopedTx,
    actor: &Actor,
    target: Target,
    key: &str,
    version: i32,
) -> Result<SettingValue> {
    let def = def_for(key, target)?;
    let decision = check(tx, actor, target, true).await?;
    let deleted = sqlx::query_scalar!(
        "DELETE FROM core.settings \
         WHERE key = $1 AND space_id IS NOT DISTINCT FROM $2 \
           AND user_id IS NOT DISTINCT FROM $3 AND version = $4 RETURNING id",
        key,
        target.space_id(),
        target.user_id(),
        version,
    )
    .fetch_optional(&mut **tx)
    .await?;
    if deleted.is_some() {
        audit_change(tx, "setting.reset", target, key, None, decision).await?;
    } else if !stored(tx, target, Some(key)).await?.is_empty() {
        return Err(Error::PreconditionFailed(
            "someone else changed this setting first".into(),
        ));
    }
    present(def, target.scope(), None)
}

async fn audit_change(
    tx: &mut ScopedTx,
    action: &str,
    target: Target,
    key: &str,
    value: Option<&Value>,
    decision: Option<Decision>,
) -> Result<()> {
    let mut entry = AuditEntry::new(action).details(serde_json::json!({
        "key": key,
        "scope": target.scope().as_str(),
        "value": value,
    }));
    if let Some(space) = target.space_id() {
        entry = entry.space(space);
    }
    if let Some(decision) = decision {
        entry = entry.via(&decision);
    }
    audit::record(tx, entry).await
}

/// The value that applies: the person's, else the space's, else the
/// household's, else the default (only scopes the key allows count). Reads
/// as the person `conn` acts for, without a Rust-side check: callers decide
/// whether the person may see it. Errors for an unregistered key.
pub async fn effective(
    conn: &mut PgConnection,
    key: &str,
    space_id: Option<Uuid>,
    user_id: Option<Uuid>,
) -> Result<Value> {
    let def = find(key).ok_or_else(|| Error::internal(format!("unknown setting {key}")))?;
    let space_id = space_id.filter(|_| def.allows(SettingScope::Space));
    let user_id = user_id.filter(|_| def.allows(SettingScope::Person));
    let global = def.allows(SettingScope::Global);
    let value = sqlx::query_scalar!(
        "SELECT value FROM core.settings \
         WHERE key = $1 \
           AND ((user_id = $3) \
                OR (space_id = $2) \
                OR ($4 AND space_id IS NULL AND user_id IS NULL)) \
         ORDER BY (user_id IS NOT NULL) DESC, (space_id IS NOT NULL) DESC \
         LIMIT 1",
        key,
        space_id,
        user_id,
        global,
    )
    .fetch_optional(conn)
    .await?;
    match value {
        Some(v) => Ok(v),
        None => def.default_value(),
    }
}

/// [`effective`], deserialized.
pub async fn effective_as<T: DeserializeOwned>(
    conn: &mut PgConnection,
    key: &str,
    space_id: Option<Uuid>,
    user_id: Option<Uuid>,
) -> Result<T> {
    let value = effective(conn, key, space_id, user_id).await?;
    serde_json::from_value(value)
        .map_err(|e| Error::internal(format!("setting {key} has an unexpected shape: {e}")))
}

/// Start-up hook: checks the registry (unique keys, valid defaults).
pub(crate) async fn start(_boot: &mut Boot<'_>) -> Result<()> {
    check_registry()
}

fn check_registry() -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for def in registry() {
        if !crate::permission::is_valid_key(def.key) || !seen.insert(def.key) {
            return Err(Error::internal(format!(
                "setting key {:?} is invalid or registered twice",
                def.key
            )));
        }
        if def.scopes.is_empty() {
            return Err(Error::internal(format!("setting {} has no scope", def.key)));
        }
        let default = def.default_value()?;
        (def.validate)(&default).map_err(|e| {
            Error::internal(format!("setting {} has an invalid default: {e}", def.key))
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_registry_is_valid() {
        check_registry().unwrap();
        assert!(find("household.name").is_some());
        assert!(find("nope.nope").is_none());
    }

    #[test]
    fn validators_explain_in_plain_words() {
        let name = find("household.name").unwrap();
        assert!((name.validate)(&json!("De Vos")).is_ok());
        assert!((name.validate)(&json!("  ")).is_err());
        assert!((name.validate)(&json!(42)).is_err());
        let color = find("space.color").unwrap();
        assert!((color.validate)(&json!("teal")).is_ok());
        assert!((color.validate)(&json!("#fff")).is_err());
        let home = find("person.home_space").unwrap();
        assert!((home.validate)(&Value::Null).is_ok());
        assert!((home.validate)(&json!(Uuid::nil().to_string())).is_ok());
        assert!((home.validate)(&json!("kitchen")).is_err());
    }
}
