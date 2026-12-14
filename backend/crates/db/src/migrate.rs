//! Migration runner: kernel migrations, then each module's, in a fixed order,
//! under one Postgres advisory lock, as `thuis_owner`.
//!
//! # One `_sqlx_migrations` table, several migrators
//!
//! Every [`MigrationSet`] is a sqlx [`Migrator`] (one directory) with its own
//! disjoint version range: kernel 1000-1999, inventory 3000-3999, returns
//! 4000-4999 (see CONVENTIONS.md). They share sqlx's single
//! `_sqlx_migrations` table. That works because each migrator runs with
//! `ignore_missing = true`, so the rows of the other sets are not reported
//! as "applied but missing" (verified against sqlx 0.9.1:
//! `validate_applied_migrations` returns early when `ignore_missing` is set,
//! and the apply loop only looks at the migrator's own versions).
//!
//! # Running as thuis_owner
//!
//! The runner issues `SET ROLE thuis_owner` on its connection first, so every
//! object (and `_sqlx_migrations` itself) is owned by `thuis_owner` whether the
//! connection logged in as `thuis_owner` (production), as a member of it, or
//! as a superuser (tests). It never runs on the API's `thuis_app` pool.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::RangeInclusive;

use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use sqlx::migrate::Migrator;

use crate::DbError;

/// Session-level advisory lock held while any migration set runs.
/// ASCII "thuis_mg".
pub const MIGRATION_LOCK_KEY: i64 = 0x7468_7569_735f_6d67;

/// The role that owns every schema object.
pub const OWNER_ROLE: &str = "thuis_owner";

/// One directory of migrations with the version range it may use.
pub struct MigrationSet {
    name: &'static str,
    range: RangeInclusive<i64>,
    migrator: Migrator,
}

impl fmt::Debug for MigrationSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MigrationSet")
            .field("name", &self.name)
            .field("range", &self.range)
            .field("versions", &self.versions().collect::<Vec<_>>())
            .finish()
    }
}

impl MigrationSet {
    /// `migrator` is usually `sqlx::migrate!("<dir>")`. Fails if a migration
    /// lies outside `range`.
    pub fn new(
        name: &'static str,
        range: RangeInclusive<i64>,
        mut migrator: Migrator,
    ) -> Result<Self, DbError> {
        if let Some(stray) = migrator.iter().find(|m| !range.contains(&m.version)) {
            return Err(DbError::Plan(format!(
                "{name}: migration {} ({}) is outside its range {}-{}",
                stray.version,
                stray.description,
                range.start(),
                range.end()
            )));
        }
        // Shared _sqlx_migrations table: tolerate the other sets' rows.
        migrator.set_ignore_missing(true);
        // The runner holds its own lock across all sets.
        migrator.set_locking(false);
        Ok(Self {
            name,
            range,
            migrator,
        })
    }

    /// Name used in logs (`kernel`, `inventory`).
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The reserved version range.
    pub fn range(&self) -> &RangeInclusive<i64> {
        &self.range
    }

    /// Versions of the up-migrations, ascending.
    pub fn versions(&self) -> impl Iterator<Item = i64> + '_ {
        self.migrator
            .iter()
            .filter(|m| m.migration_type.is_up_migration())
            .map(|m| m.version)
    }
}

/// The ordered list of migration sets the binary knows.
#[derive(Debug)]
pub struct MigrationPlan {
    sets: Vec<MigrationSet>,
}

impl MigrationPlan {
    /// Sets must be given in apply order with ascending, disjoint ranges
    /// (kernel first).
    pub fn new(sets: Vec<MigrationSet>) -> Result<Self, DbError> {
        for pair in sets.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if a.range.end() >= b.range.start() {
                return Err(DbError::Plan(format!(
                    "{} ({}-{}) and {} ({}-{}) overlap or are out of order",
                    a.name,
                    a.range.start(),
                    a.range.end(),
                    b.name,
                    b.range.start(),
                    b.range.end()
                )));
            }
        }
        Ok(Self { sets })
    }

    /// The sets in apply order.
    pub fn sets(&self) -> &[MigrationSet] {
        &self.sets
    }

    /// Whether `version` lies in the range of one of the plan's sets.
    pub fn owns(&self, version: i64) -> bool {
        self.sets.iter().any(|set| set.range.contains(&version))
    }

    /// Every up-migration version the binary expects, ascending.
    pub fn versions(&self) -> Vec<i64> {
        self.sets.iter().flat_map(MigrationSet::versions).collect()
    }

    /// Stable hash of every migration's version and checksum. Tests key their
    /// template databases on it.
    pub fn fingerprint(&self) -> String {
        let mut hasher = Sha256::new();
        for set in &self.sets {
            hasher.update(set.name.as_bytes());
            for m in set.migrator.iter() {
                hasher.update(m.version.to_be_bytes());
                hasher.update(&*m.checksum);
            }
        }
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// Where the database stands relative to a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationStatus {
    /// Plan versions that are applied successfully.
    pub applied: Vec<i64>,
    /// Plan versions not applied yet.
    pub pending: Vec<i64>,
    /// Versions recorded as failed (`success = false`): needs a human.
    pub failed: Vec<i64>,
    /// Applied versions outside every range of the plan (a module that this
    /// binary does not include): harmless.
    pub unknown: Vec<i64>,
    /// Applied versions inside a range of the plan that this binary does
    /// not know: a newer version ran on this database. Not current; the
    /// runner refuses to touch it.
    pub newer: Vec<i64>,
}

impl MigrationStatus {
    /// Everything the binary expects is applied, nothing failed, and no
    /// newer version has run on the database.
    pub fn is_current(&self) -> bool {
        self.pending.is_empty() && self.failed.is_empty() && self.newer.is_empty()
    }
}

/// Reads `_sqlx_migrations` (works as `thuis_app`, which has SELECT on it).
pub async fn status(
    conn: &mut PgConnection,
    plan: &MigrationPlan,
) -> Result<MigrationStatus, DbError> {
    let recorded = recorded_versions(conn).await?;
    let expected: BTreeSet<i64> = plan.versions().into_iter().collect();

    let mut status = MigrationStatus {
        applied: Vec::new(),
        pending: Vec::new(),
        failed: Vec::new(),
        unknown: Vec::new(),
        newer: Vec::new(),
    };
    for version in &expected {
        match recorded.get(version) {
            Some(true) => status.applied.push(*version),
            Some(false) => status.failed.push(*version),
            None => status.pending.push(*version),
        }
    }
    for (version, success) in &recorded {
        if !expected.contains(version) {
            if !*success {
                status.failed.push(*version);
            } else if plan.owns(*version) {
                status.newer.push(*version);
            } else {
                status.unknown.push(*version);
            }
        }
    }
    Ok(status)
}

async fn recorded_versions(conn: &mut PgConnection) -> Result<BTreeMap<i64, bool>, DbError> {
    let exists = sqlx::query_scalar!(
        r#"SELECT to_regclass('public._sqlx_migrations') IS NOT NULL AS "exists!""#
    )
    .fetch_one(&mut *conn)
    .await?;
    if !exists {
        return Ok(BTreeMap::new());
    }
    let rows = sqlx::query!("SELECT version, success FROM public._sqlx_migrations")
        .fetch_all(&mut *conn)
        .await?;
    Ok(rows.into_iter().map(|r| (r.version, r.success)).collect())
}

/// Applies every pending migration of `plan`, set by set, as `thuis_owner`,
/// holding [`MIGRATION_LOCK_KEY`]. Returns the versions it applied.
///
/// Refuses ([`DbError::NewerDatabase`]) when a newer version has already
/// run on the database (see [`MigrationStatus::newer`]): an older binary
/// would fill its own gaps in a schema it does not know, then serve it.
///
/// `conn` must be a dedicated connection (not the `thuis_app` pool) that may
/// `SET ROLE thuis_owner`.
pub async fn run(conn: &mut PgConnection, plan: &MigrationPlan) -> Result<Vec<i64>, DbError> {
    // Utility statements: runtime API on purpose (macros cannot describe them).
    sqlx::query(sqlx::AssertSqlSafe(format!("SET ROLE {OWNER_ROLE}")))
        .execute(&mut *conn)
        .await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut *conn)
        .await?;

    let result = apply_all(conn, plan).await;

    // Always release, even after a failure; a closed connection would too.
    let unlock = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(MIGRATION_LOCK_KEY)
        .execute(&mut *conn)
        .await;
    let reset = sqlx::query("RESET ROLE").execute(&mut *conn).await;

    let applied = result?;
    unlock?;
    reset?;
    Ok(applied)
}

async fn apply_all(conn: &mut PgConnection, plan: &MigrationPlan) -> Result<Vec<i64>, DbError> {
    let before = recorded_versions(conn).await?;
    let known: BTreeSet<i64> = plan.versions().into_iter().collect();
    let newer: Vec<i64> = before
        .iter()
        .filter(|&(version, success)| *success && plan.owns(*version) && !known.contains(version))
        .map(|(version, _)| *version)
        .collect();
    if !newer.is_empty() {
        return Err(DbError::NewerDatabase(newer));
    }
    for set in &plan.sets {
        tracing::debug!(set = set.name, "applying migration set");
        set.migrator.run(&mut *conn).await?;
    }
    let after = recorded_versions(conn).await?;
    let applied: Vec<i64> = after
        .keys()
        .filter(|v| !before.contains_key(v))
        .copied()
        .collect();
    for version in &applied {
        tracing::info!(version, "migration applied");
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use sqlx::SqlSafeStr;
    use sqlx::migrate::{Migration, MigrationType};

    use super::*;

    fn migrator(versions: &[i64]) -> Migrator {
        Migrator::with_migrations(
            versions
                .iter()
                .map(|v| {
                    Migration::new(
                        *v,
                        Cow::Owned(format!("m{v}")),
                        MigrationType::Simple,
                        sqlx::AssertSqlSafe(format!("SELECT {v}")).into_sql_str(),
                        false,
                    )
                })
                .collect(),
        )
    }

    #[test]
    fn rejects_versions_outside_the_range() {
        let err = MigrationSet::new("kernel", 1000..=1999, migrator(&[1000, 2000])).unwrap_err();
        assert!(err.to_string().contains("2000"), "{err}");
    }

    #[test]
    fn rejects_overlapping_or_unordered_ranges() {
        let kernel = MigrationSet::new("kernel", 1000..=1999, migrator(&[1000])).unwrap();
        let module = MigrationSet::new("inventory", 1500..=3999, migrator(&[3000])).unwrap();
        assert!(MigrationPlan::new(vec![kernel, module]).is_err());

        let kernel = MigrationSet::new("kernel", 1000..=1999, migrator(&[1000])).unwrap();
        let module = MigrationSet::new("inventory", 3000..=3999, migrator(&[3000])).unwrap();
        assert!(MigrationPlan::new(vec![module, kernel]).is_err());
    }

    #[test]
    fn versions_are_in_apply_order_and_fingerprint_is_stable() {
        let plan = || {
            MigrationPlan::new(vec![
                MigrationSet::new("kernel", 1000..=1999, migrator(&[1000, 1001])).unwrap(),
                MigrationSet::new("inventory", 3000..=3999, migrator(&[3000])).unwrap(),
            ])
            .unwrap()
        };
        assert_eq!(plan().versions(), vec![1000, 1001, 3000]);
        assert_eq!(plan().fingerprint(), plan().fingerprint());
        assert_eq!(plan().fingerprint().len(), 64);
    }
}
