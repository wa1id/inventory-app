//! Migration version ranges and the kernel's migration set.
//!
//! All migrations share one `_sqlx_migrations` table; each owner gets a
//! disjoint version range so nobody's numbers collide:
//!
//! | Range | Owner | Directory |
//! |---|---|---|
//! | 1000-1999 | kernel (`core` schema) | `migrations/kernel/` |
//! | 1000-1099 | . base schema (foundation) | |
//! | 1100-1199 | . identity | |
//! | 1200-1299 | . authz | |
//! | 1300-1399 | . events, jobs, notifications | |
//! | 1400-1499 | . files, links, audit, status, settings | |
//! | 1500-1599 | . printing (assigned when printing starts) | |
//! | 1600-1999 | . reserved, unassigned (a test rejects files here) | |
//! | 2000-2999 | unused: modules start at 3000 (`MODULE_MIN_VERSION`) | |
//! | 3000-3999 | inventory module | `modules/inventory/migrations/` |
//! | 4000-4999 | returns module | `modules/returns/migrations/` |
//! | 5000+ | future modules, 1000 each | `modules/<key>/migrations/` |
//! | 9000-9099 | test-only demo module | `crates/testkit/migrations/demo/` |
//!
//! `build.rs` makes cargo rebuild this crate when a file is added to
//! `migrations/kernel/`; `sqlx::migrate!` alone only notices changes to
//! files it already embedded.

use std::ops::RangeInclusive;

use thuis_db::DbError;
use thuis_db::migrate::{MigrationPlan, MigrationSet};

use crate::module::ModuleRegistry;

/// Every kernel migration.
pub const KERNEL_RANGE: RangeInclusive<i64> = 1000..=1999;

/// Lowest version a module may use.
pub const MODULE_MIN_VERSION: i64 = 3000;

/// Sub-ranges of [`KERNEL_RANGE`], one per workstream, so parallel work never
/// picks the same number. A migration may depend on the base schema and on
/// its own range only.
pub mod ranges {
    use std::ops::RangeInclusive;

    /// The base schema (all core tables, policies, grants).
    pub const BASE: RangeInclusive<i64> = 1000..=1099;
    /// Invites, sessions, the console's QR sign-in, login links.
    pub const IDENTITY: RangeInclusive<i64> = 1100..=1199;
    /// Permissions, presets, spaces and memberships, people admin.
    pub const AUTHZ: RangeInclusive<i64> = 1200..=1299;
    /// Events outbox, jobs, SSE, notifications.
    pub const EVENTS: RangeInclusive<i64> = 1300..=1399;
    /// Files, entity links, audit log, system status, settings.
    pub const PLATFORM: RangeInclusive<i64> = 1400..=1499;
    /// Printing in the core (later).
    pub const PRINTING: RangeInclusive<i64> = 1500..=1599;

    /// All assigned sub-ranges.
    pub const ALL: [(&str, RangeInclusive<i64>); 6] = [
        ("base", BASE),
        ("identity", IDENTITY),
        ("authz", AUTHZ),
        ("events", EVENTS),
        ("platform", PLATFORM),
        ("printing", PRINTING),
    ];
}

/// The kernel's migrations (`migrations/kernel/`, embedded at compile time).
pub fn kernel() -> Result<MigrationSet, DbError> {
    MigrationSet::new(
        "kernel",
        KERNEL_RANGE,
        sqlx::migrate!("../../migrations/kernel"),
    )
}

/// Kernel migrations first, then every registered module's, by range.
pub fn plan<S>(registry: &ModuleRegistry<S>) -> Result<MigrationPlan, DbError>
where
    S: Clone + Send + Sync + 'static,
{
    let mut sets = vec![kernel()?];
    sets.extend(registry.migration_sets()?);
    MigrationPlan::new(sets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kernel_migration_sits_in_an_assigned_sub_range() {
        let set = kernel().unwrap();
        let versions: Vec<i64> = set.versions().collect();
        assert!(!versions.is_empty());
        for v in versions {
            assert!(
                ranges::ALL.iter().any(|(_, r)| r.contains(&v)),
                "migration {v} is not in an assigned kernel sub-range"
            );
        }
    }

    #[test]
    fn sub_ranges_are_disjoint_and_inside_the_kernel_range() {
        for (i, (name, a)) in ranges::ALL.iter().enumerate() {
            assert!(
                KERNEL_RANGE.contains(a.start()) && KERNEL_RANGE.contains(a.end()),
                "{name}"
            );
            for (other, b) in &ranges::ALL[i + 1..] {
                assert!(a.end() < b.start(), "{name} overlaps {other}");
            }
        }
    }
}
