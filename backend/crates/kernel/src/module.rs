//! The module contract and the registry the binary builds at start-up.
//!
//! A module owns one area of the house (inventory, returns): its own Postgres
//! schema and migrations, routes under `/api/v1/<key>`, permissions, jobs and
//! client entry points. It uses the kernel's sign-in, permissions, audit,
//! jobs, files and printing and cannot go around them.
//!
//! `S` is the router state; in practice always `thuis_api::AppState`
//! (`Module<AppState>`). The trait is generic only so the kernel does not
//! depend on the API crate.

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::ops::RangeInclusive;
use std::sync::Arc;

use serde::Serialize;
use sqlx::migrate::Migrator;
use thuis_db::DbError;
use thuis_db::migrate::MigrationSet;
use utoipa::ToSchema;
use utoipa::openapi::path::{Operation, PathItem};
use utoipa_axum::router::OpenApiRouter;

use crate::events::Subscription;
use crate::jobs::JobSpec;
use crate::migrations::{KERNEL_RANGE, MODULE_MIN_VERSION};
use crate::permission::{self, Permission};

/// Keys a module may not take: they are kernel URL prefixes under `/api/v1`
/// or schema names.
pub const RESERVED_KEYS: &[&str] = &[
    "admin",
    "api",
    "audit",
    "auth",
    "core",
    "events",
    "files",
    "invites",
    "jobs",
    "links",
    "me",
    "notifications",
    "people",
    "permissions",
    "presets",
    "printing",
    "public",
    "sessions",
    "settings",
    "spaces",
    "status",
    "system",
    "users",
];

/// A module's migrations: a directory (`sqlx::migrate!("./migrations")`; the
/// macro rejects a bare `"migrations"`) and the version range reserved for it
/// (inventory 3000-3999, returns 4000-4999).
pub struct ModuleMigrations {
    /// Reserved range; every migration version must fall inside it.
    pub range: RangeInclusive<i64>,
    /// The migrations, usually `sqlx::migrate!("./migrations")`. Add a
    /// `build.rs` with `cargo:rerun-if-changed=migrations` so a new file is
    /// embedded without touching Rust code.
    pub migrator: Migrator,
}

/// The contract every module fulfils.
pub trait Module<S>: Send + Sync + 'static {
    /// Stable key used in permissions, URLs, the manifest and the schema
    /// name: `"returns"`.
    fn key(&self) -> &'static str;

    /// Permissions it checks: `returns.read`, `returns.write`, `returns.print`.
    /// Every key must start with `<key>.`.
    fn permissions(&self) -> &'static [Permission];

    /// Its own Postgres schema and migrations. `None` for a module without
    /// tables.
    fn migrations(&self) -> Option<ModuleMigrations> {
        None
    }

    /// Routes, mounted under `/api/v1/<key>`. Handlers get a `ScopedDb`
    /// (the API's `Db` extractor), never the pool. Give every operation an
    /// explicit `operation_id = "<key>_<entity>_<verb>"`; the registry adds
    /// the `<key>_` prefix when it is missing, so ids stay unique across
    /// modules.
    fn routes(&self) -> OpenApiRouter<S>;

    /// Background work it schedules.
    fn jobs(&self) -> Vec<JobSpec> {
        Vec::new()
    }

    /// Events from other modules it reacts to.
    fn subscriptions(&self) -> Vec<Subscription> {
        Vec::new()
    }

    /// What the apps show for this module. Only called for people who may see
    /// it (admin, or holding at least one of its permissions).
    fn manifest(&self, cx: &ManifestContext<'_>) -> ClientEntry;

    /// Pages this module adds to the admin web console, mounted under
    /// `/admin/<key>`. `None` (the default): no console pages.
    ///
    /// The console wraps the router in its gate: every request is from the
    /// signed-in household admin (web session), every POST, PUT, PATCH and
    /// DELETE has passed the CSRF and origin checks, and every response gets
    /// the console's security headers. Build pages with `thuis_api::console`
    /// (the `Console` extractor, `layout`, `Fields`); see CONVENTIONS.md §13.
    fn console(&self) -> Option<ConsolePages<S>> {
        None
    }

    /// Whether the apps list this module (tab bar, home screen). Default true.
    /// A module that only offers an API (recognize) returns false: it then
    /// never appears in `GET /api/v1/me`, whatever the person may do.
    fn shows_in_apps(&self) -> bool {
        true
    }
}

/// Pages a module adds to the admin web console ([`Module::console`]).
pub struct ConsolePages<S> {
    /// Its entry in the console's navigation ("Returns").
    pub title: &'static str,
    /// Its pages, relative to `/admin/<key>`: `/` is the section's first
    /// page, `/{id}` a detail page.
    pub router: axum::Router<S>,
}

impl<S> fmt::Debug for ConsolePages<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConsolePages")
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

/// Who the manifest is built for.
#[derive(Debug, Clone, Copy)]
pub struct ManifestContext<'a> {
    /// The household admin.
    pub is_admin: bool,
    /// Effective permissions (not expanded for the admin).
    pub permissions: &'a BTreeSet<String>,
    /// `nl` or `en`: pick the title language.
    pub locale: &'a str,
}

impl ManifestContext<'_> {
    /// Admin, or the permission is held.
    pub fn has_permission(&self, key: &str) -> bool {
        self.is_admin || self.permissions.contains(key)
    }
}

/// One module's entry in `GET /api/v1/me`: the apps build their tab bar and
/// home screen from these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ClientEntry {
    /// The module key (`returns`); set by the registry.
    pub key: String,
    /// Tab title in the person's language.
    pub title: String,
    /// SF Symbol name.
    pub icon: String,
    /// Sort order in the tab bar (ascending).
    pub order: i32,
    /// Whether the module shows a card on the home screen.
    pub home_card: bool,
}

/// Why a module could not be registered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    /// The key is not `[a-z][a-z0-9_]*`.
    #[error("module key {0:?} must be lowercase snake_case")]
    InvalidKey(String),
    /// The key is a kernel prefix.
    #[error("module key {0:?} is reserved by the kernel")]
    ReservedKey(String),
    /// Two modules share a key.
    #[error("module {0:?} is registered twice")]
    Duplicate(String),
    /// A permission key is malformed or not prefixed with the module key.
    #[error("module {module:?}: permission {key:?} must look like {module}.<action>")]
    BadPermission {
        /// Module key.
        module: String,
        /// Offending permission.
        key: String,
    },
    /// The migration range is not allowed.
    #[error("module {module:?}: {reason}")]
    MigrationRange {
        /// Module key.
        module: String,
        /// What is wrong.
        reason: String,
    },
}

/// What is known about one module, without the router type.
#[derive(Debug, Clone)]
pub struct ModuleInfo {
    /// Module key.
    pub key: &'static str,
    /// Declared permissions.
    pub permissions: &'static [Permission],
    /// Declared jobs.
    pub jobs: Vec<JobSpec>,
    /// Declared event subscriptions.
    pub subscriptions: Vec<Subscription>,
}

/// The registry's contents for kernel code that does not care about routes
/// (permission sync, job runner, event dispatcher).
#[derive(Debug, Clone, Default)]
pub struct RegistryInfo {
    /// Registered modules, in registration order.
    pub modules: Vec<ModuleInfo>,
}

impl RegistryInfo {
    /// Every declared permission.
    pub fn permissions(&self) -> impl Iterator<Item = &Permission> {
        self.modules.iter().flat_map(|m| m.permissions.iter())
    }
}

/// All registered modules. Built once in `main`, then shared read-only.
pub struct ModuleRegistry<S> {
    modules: Vec<Arc<dyn Module<S>>>,
}

impl<S: 'static> fmt::Debug for ModuleRegistry<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.modules.iter().map(|m| m.key()))
            .finish()
    }
}

impl<S> Default for ModuleRegistry<S> {
    fn default() -> Self {
        Self {
            modules: Vec::new(),
        }
    }
}

impl<S> ModuleRegistry<S>
where
    S: Clone + Send + Sync + 'static,
{
    /// An empty registry (kernel only).
    pub fn new() -> Self {
        Self::default()
    }

    /// Validates and adds a module.
    pub fn register(mut self, module: impl Module<S>) -> Result<Self, RegistryError> {
        self.validate(&module)?;
        self.modules.push(Arc::new(module));
        Ok(self)
    }

    fn validate(&self, module: &impl Module<S>) -> Result<(), RegistryError> {
        let key = module.key();
        if !permission::is_snake_segment(key) {
            return Err(RegistryError::InvalidKey(key.to_owned()));
        }
        if RESERVED_KEYS.contains(&key) {
            return Err(RegistryError::ReservedKey(key.to_owned()));
        }
        if self.modules.iter().any(|m| m.key() == key) {
            return Err(RegistryError::Duplicate(key.to_owned()));
        }
        for p in module.permissions() {
            if !permission::is_valid_key(p.key) || p.module() != key {
                return Err(RegistryError::BadPermission {
                    module: key.to_owned(),
                    key: p.key.to_owned(),
                });
            }
        }
        if let Some(migrations) = module.migrations() {
            let range = &migrations.range;
            let err = |reason: String| RegistryError::MigrationRange {
                module: key.to_owned(),
                reason,
            };
            if *range.start() < MODULE_MIN_VERSION || range.is_empty() {
                return Err(err(format!(
                    "range {}-{} must start at {MODULE_MIN_VERSION} or later (kernel uses {}-{})",
                    range.start(),
                    range.end(),
                    KERNEL_RANGE.start(),
                    KERNEL_RANGE.end()
                )));
            }
            for other in &self.modules {
                if let Some(theirs) = other.migrations() {
                    let r = &theirs.range;
                    if range.start() <= r.end() && r.start() <= range.end() {
                        return Err(err(format!(
                            "range {}-{} overlaps {} ({}-{})",
                            range.start(),
                            range.end(),
                            other.key(),
                            r.start(),
                            r.end()
                        )));
                    }
                }
            }
            if let Some(stray) = migrations
                .migrator
                .iter()
                .find(|m| !range.contains(&m.version))
            {
                return Err(err(format!(
                    "migration {} is outside {}-{}",
                    stray.version,
                    range.start(),
                    range.end()
                )));
            }
        }
        Ok(())
    }

    /// The modules, in registration order.
    pub fn iter(&self) -> impl Iterator<Item = &dyn Module<S>> {
        self.modules.iter().map(|m| &**m)
    }

    /// Every declared permission.
    pub fn permissions(&self) -> Vec<Permission> {
        self.iter()
            .flat_map(|m| m.permissions().iter().copied())
            .collect()
    }

    /// Every module's routes, each nested under `/<key>`, with every
    /// operation id prefixed `<key>_` (unless it already is). The API nests
    /// the result under `/api/v1`.
    pub fn routes(&self) -> OpenApiRouter<S> {
        self.iter().fold(OpenApiRouter::new(), |router, m| {
            let mut routes = m.routes();
            prefix_operation_ids(routes.get_openapi_mut(), m.key());
            router.nest(&format!("/{}", m.key()), routes)
        })
    }

    /// Every module's console pages with its key, in registration order.
    pub fn console_pages(&self) -> Vec<(&'static str, ConsolePages<S>)> {
        self.iter()
            .filter_map(|m| m.console().map(|pages| (m.key(), pages)))
            .collect()
    }

    /// The modules' migration sets, ordered by range (after the kernel's).
    pub fn migration_sets(&self) -> Result<Vec<MigrationSet>, DbError> {
        let mut sets = Vec::new();
        for m in self.iter() {
            if let Some(mig) = m.migrations() {
                sets.push(MigrationSet::new(m.key(), mig.range, mig.migrator)?);
            }
        }
        sets.sort_by_key(|s| *s.range().start());
        Ok(sets)
    }

    /// The entries `cx` may see: admin sees all; others see a module when
    /// they hold at least one of its permissions (or it declares none).
    /// Modules that do not show in the apps ([`Module::shows_in_apps`]) are
    /// left out for everyone.
    pub fn manifest(&self, cx: &ManifestContext<'_>) -> Vec<ClientEntry> {
        let mut entries: Vec<ClientEntry> = self
            .iter()
            .filter(|m| m.shows_in_apps())
            .filter(|m| {
                cx.is_admin
                    || m.permissions().is_empty()
                    || m.permissions()
                        .iter()
                        .any(|p| cx.permissions.contains(p.key))
            })
            .map(|m| ClientEntry {
                key: m.key().to_owned(),
                ..m.manifest(cx)
            })
            .collect();
        entries.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.key.cmp(&b.key)));
        entries
    }

    /// Route-free snapshot for kernel code.
    pub fn info(&self) -> RegistryInfo {
        RegistryInfo {
            modules: self
                .iter()
                .map(|m| ModuleInfo {
                    key: m.key(),
                    permissions: m.permissions(),
                    jobs: m.jobs(),
                    subscriptions: m.subscriptions(),
                })
                .collect(),
        }
    }

    /// Module keys, for logs.
    pub fn keys(&self) -> HashSet<&'static str> {
        self.iter().map(Module::key).collect()
    }
}

/// Every operation of a path item.
pub fn operations_mut(item: &mut PathItem) -> impl Iterator<Item = &mut Operation> {
    [
        &mut item.get,
        &mut item.put,
        &mut item.post,
        &mut item.delete,
        &mut item.options,
        &mut item.head,
        &mut item.patch,
        &mut item.trace,
        &mut item.query,
    ]
    .into_iter()
    .flatten()
}

/// Generic handler names (`list`, `get`, `create`) would give every module the
/// same operation ids, and the Swift client names its methods after them.
fn prefix_operation_ids(openapi: &mut utoipa::openapi::OpenApi, key: &str) {
    let prefix = format!("{key}_");
    for item in openapi.paths.paths.values_mut() {
        for operation in operations_mut(item) {
            if let Some(id) = &operation.operation_id
                && !id.starts_with(&prefix)
            {
                operation.operation_id = Some(format!("{prefix}{id}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Demo {
        key: &'static str,
        perms: &'static [Permission],
        range: Option<RangeInclusive<i64>>,
        hidden: bool,
    }

    impl Module<()> for Demo {
        fn key(&self) -> &'static str {
            self.key
        }
        fn permissions(&self) -> &'static [Permission] {
            self.perms
        }
        fn migrations(&self) -> Option<ModuleMigrations> {
            self.range.clone().map(|range| ModuleMigrations {
                range,
                migrator: Migrator::DEFAULT,
            })
        }
        fn routes(&self) -> OpenApiRouter<()> {
            OpenApiRouter::new()
        }
        fn manifest(&self, _cx: &ManifestContext<'_>) -> ClientEntry {
            ClientEntry {
                key: String::new(),
                title: self.key.to_owned(),
                icon: "shippingbox".into(),
                order: 10,
                home_card: false,
            }
        }
        fn shows_in_apps(&self) -> bool {
            !self.hidden
        }
    }

    const RETURNS_PERMS: &[Permission] = &[
        Permission::new("returns.read", "See returns"),
        Permission::new("returns.print", "Print labels"),
    ];

    const FOREIGN_PERMS: &[Permission] = &[Permission::new("inventory.read", "")];

    fn demo(key: &'static str, perms: &'static [Permission]) -> Demo {
        Demo {
            key,
            perms,
            range: None,
            hidden: false,
        }
    }

    #[test]
    fn validates_keys_permissions_and_ranges() {
        let reg = ModuleRegistry::new();
        assert!(matches!(
            ModuleRegistry::new().register(demo("Returns", &[])),
            Err(RegistryError::InvalidKey(_))
        ));
        assert!(matches!(
            ModuleRegistry::new().register(demo("files", &[])),
            Err(RegistryError::ReservedKey(_))
        ));
        assert!(matches!(
            ModuleRegistry::new().register(demo("returns", FOREIGN_PERMS)),
            Err(RegistryError::BadPermission { .. })
        ));
        assert!(matches!(
            ModuleRegistry::new().register(Demo {
                key: "returns",
                perms: &[],
                range: Some(1500..=1599),
                hidden: false,
            }),
            Err(RegistryError::MigrationRange { .. })
        ));
        let reg = reg
            .register(Demo {
                key: "inventory",
                perms: &[],
                range: Some(3000..=3999),
                hidden: false,
            })
            .unwrap();
        assert!(matches!(
            reg.register(Demo {
                key: "returns",
                perms: &[],
                range: Some(3500..=4999),
                hidden: false,
            }),
            Err(RegistryError::MigrationRange { .. })
        ));
        let reg = ModuleRegistry::new()
            .register(demo("returns", RETURNS_PERMS))
            .unwrap();
        assert!(matches!(
            reg.register(demo("returns", &[])),
            Err(RegistryError::Duplicate(_))
        ));
    }

    #[test]
    fn manifest_follows_permissions() {
        let reg = ModuleRegistry::new()
            .register(demo("returns", RETURNS_PERMS))
            .unwrap();
        let none = BTreeSet::new();
        let some: BTreeSet<String> = ["returns.print".to_owned()].into();
        let cx = |is_admin, permissions| ManifestContext {
            is_admin,
            permissions,
            locale: "nl",
        };
        assert!(reg.manifest(&cx(false, &none)).is_empty());
        assert_eq!(reg.manifest(&cx(false, &some))[0].key, "returns");
        assert_eq!(reg.manifest(&cx(true, &none)).len(), 1);
    }

    #[test]
    fn manifest_leaves_out_modules_hidden_from_the_apps() {
        // An API-only module without permissions would otherwise show to
        // everyone; hidden, it shows to no one, the admin included.
        let reg = ModuleRegistry::new()
            .register(demo("returns", RETURNS_PERMS))
            .unwrap()
            .register(Demo {
                hidden: true,
                ..demo("recognize", &[])
            })
            .unwrap();
        let none = BTreeSet::new();
        let some: BTreeSet<String> = ["returns.read".to_owned()].into();
        let cx = |is_admin, permissions| ManifestContext {
            is_admin,
            permissions,
            locale: "en",
        };
        let keys = |entries: Vec<ClientEntry>| -> Vec<String> {
            entries.into_iter().map(|e| e.key).collect()
        };
        assert_eq!(keys(reg.manifest(&cx(false, &none))), Vec::<String>::new());
        assert_eq!(keys(reg.manifest(&cx(false, &some))), vec!["returns"]);
        assert_eq!(keys(reg.manifest(&cx(true, &none))), vec!["returns"]);
        // Still a registered module: its routes are mounted.
        assert_eq!(reg.keys().len(), 2);
    }
}
