//! The soft-delete purge (`system.purge`, daily at 03:30 Brussels).
//!
//! Rows soft-deleted (`deleted_at`) longer ago than the retention (30 days)
//! are deleted for good, in every table that has a `deleted_at timestamptz`
//! column and that `thuis_app` may delete from: kernel and module tables
//! alike, found in the catalog, so a module needs no declaration. Tables
//! that reference each other are purged referencing table first; a row that
//! is still referenced (`RESTRICT`/`NO ACTION`) stays and is counted as
//! kept. Each deleted row gets an audit entry (`system.purged`, entity
//! `<schema>.<table>`).
//!
//! It acts as the system identity through `ScopedDb`, so tables' normal
//! write policies apply (the system identity is the admin). Deleting a space
//! cascades into everything in it. Then, as the kernel: outbox events
//! dispatched more than 30 days ago, and finished jobs (failed ones after 90
//! days).
//!
//! `core.files` is left to the files area, which removes the blob on disk
//! with the row; a space that still holds file rows is kept (and counted as
//! kept) until they are gone, so a purge never orphans blobs.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use sqlx::AssertSqlSafe;
use thuis_db::Database;

use crate::acting;
use crate::error::{Error, Result};

/// What one purge did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurgeReport {
    /// Per table, in the order purged.
    pub tables: Vec<PurgedTable>,
    /// Dispatched outbox events removed.
    pub events: u64,
    /// Finished jobs removed.
    pub jobs: u64,
}

/// One table's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgedTable {
    /// `schema.table`.
    pub table: String,
    /// Rows deleted for good.
    pub deleted: u64,
    /// Rows due but kept because other rows still reference them.
    pub kept: u64,
}

struct Candidate {
    oid: i64,
    schema: String,
    table: String,
    has_id: bool,
    has_space: bool,
}

/// Soft-deleting tables whose own area purges them (with what lives outside
/// the database): the files area's hourly GC (`files::gc`) hard-deletes
/// `core.files` rows soft-deleted more than 30 days ago, and the files of
/// spaces soft-deleted that long ago, then their blobs. A deleted space is
/// purged here once its files are gone.
const PURGED_BY_THEIR_AREA: &[(&str, &str)] = &[("core", "files")];

impl Candidate {
    fn is_left_to_its_area(&self) -> bool {
        PURGED_BY_THEIR_AREA
            .iter()
            .any(|(schema, table)| self.schema == *schema && self.table == *table)
    }

    /// Extra condition on due rows: a space goes only once its files are.
    fn hold(&self) -> &'static str {
        if self.schema == "core" && self.table == "spaces" {
            " AND NOT EXISTS (SELECT 1 FROM core.files f WHERE f.space_id = t.id)"
        } else {
            ""
        }
    }

    fn name(&self) -> String {
        format!("{}.{}", self.schema, self.table)
    }

    fn quoted(&self) -> String {
        format!("{}.{}", quote(&self.schema), quote(&self.table))
    }

    /// The statement that deletes due rows (all, or the one `$4`) and audits
    /// each. `$1` retention seconds, `$2` the system identity, `$3` the table.
    /// The audit rows are written in bulk in the same statement (one per
    /// purged row), with the shape `audit::record` gives the system
    /// identity: actor "Thuis", action `system.purged`, entity = the table.
    fn statement(&self, one_row: bool) -> String {
        let entity_id = if self.has_id { "gone.id" } else { "NULL::uuid" };
        // A purged space's id cannot be the audit row's space (it is gone);
        // other rows name their space while it still exists.
        let space = if self.schema == "core" && self.table == "spaces" || !self.has_space {
            "NULL::uuid".to_owned()
        } else {
            "(SELECT s.id FROM core.spaces s WHERE s.id = gone.space_id)".to_owned()
        };
        let only = if one_row { " AND t.id = $4" } else { "" };
        let hold = self.hold();
        format!(
            "WITH gone AS ( \
                 DELETE FROM {table} t \
                 WHERE t.deleted_at < now() - make_interval(secs => $1){hold}{only} \
                 RETURNING t.* \
             ) \
             INSERT INTO core.audit_log (actor_id, action, entity, entity_id, space_id, via_admin, details) \
             SELECT $2, 'system.purged', $3, {entity_id}, {space}, true, \
                    jsonb_build_object('retention_days', round($1 / 86400)) \
             FROM gone",
            table = self.quoted(),
        )
    }
}

fn quote(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn is_foreign_key_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(db) if db.code().as_deref() == Some("23503"))
}

/// Purges rows soft-deleted more than `retention` ago (the job uses 30
/// days), then old outbox events and finished jobs.
pub async fn purge_soft_deleted(db: &Database, retention: Duration) -> Result<PurgeReport> {
    let seconds = retention.as_secs_f64();
    let as_system = db.scoped(acting::system());
    let candidates = discover(db).await?;
    let mut report = PurgeReport::default();

    for table in candidates {
        let mut tx = as_system.begin().await?;
        let attempt = sqlx::query(AssertSqlSafe(table.statement(false)))
            .bind(seconds)
            .bind(acting::SYSTEM_USER_ID)
            .bind(table.name())
            .execute(&mut *tx)
            .await;
        let result = match attempt {
            Ok(done) => {
                let kept = if table.hold().is_empty() {
                    0
                } else {
                    still_due(&mut tx, &table, seconds).await?
                };
                tx.commit().await?;
                PurgedTable {
                    table: table.name(),
                    deleted: done.rows_affected(),
                    kept,
                }
            }
            Err(err) if is_foreign_key_violation(&err) && table.has_id => {
                tx.rollback().await?;
                purge_row_by_row(&as_system, &table, seconds).await?
            }
            Err(err) => return Err(err.into()),
        };
        if result.kept > 0 {
            tracing::warn!(table = %result.table, kept = result.kept, "soft-deleted rows still referenced; kept");
        }
        report.tables.push(result);
    }

    let mut tx = db.system().begin().await?;
    report.events = sqlx::query!(
        "DELETE FROM core.events WHERE dispatched_at < now() - make_interval(secs => $1)",
        seconds
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    report.jobs = sqlx::query!(
        "DELETE FROM core.jobs \
         WHERE (status IN ('succeeded', 'cancelled') AND finished_at < now() - make_interval(secs => $1)) \
            OR (status = 'failed' AND finished_at < now() - make_interval(secs => $1 * 3))",
        seconds
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(report)
}

/// Due rows still there after the delete.
async fn still_due(conn: &mut sqlx::PgConnection, table: &Candidate, seconds: f64) -> Result<u64> {
    let count: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT count(*) FROM {} WHERE deleted_at < now() - make_interval(secs => $1)",
        table.quoted()
    )))
    .bind(seconds)
    .fetch_one(conn)
    .await?;
    Ok(u64::try_from(count).unwrap_or_default())
}

/// When a whole-table delete hits a reference: one row at a time, keeping
/// the referenced ones.
async fn purge_row_by_row(
    as_system: &thuis_db::ScopedDb,
    table: &Candidate,
    seconds: f64,
) -> Result<PurgedTable> {
    let mut tx = as_system.begin().await?;
    let ids: Vec<uuid::Uuid> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT t.id FROM {} t WHERE t.deleted_at < now() - make_interval(secs => $1){} \
         ORDER BY t.id LIMIT 10000",
        table.quoted(),
        table.hold(),
    )))
    .bind(seconds)
    .fetch_all(&mut *tx)
    .await?;
    let statement = table.statement(true);
    let mut result = PurgedTable {
        table: table.name(),
        deleted: 0,
        kept: 0,
    };
    if !table.hold().is_empty() {
        let held = still_due(&mut tx, table, seconds).await?;
        result.kept = held.saturating_sub(u64::try_from(ids.len()).unwrap_or_default());
    }
    for id in ids {
        sqlx::query("SAVEPOINT purge_row").execute(&mut *tx).await?;
        let attempt = sqlx::query(AssertSqlSafe(statement.clone()))
            .bind(seconds)
            .bind(acting::SYSTEM_USER_ID)
            .bind(table.name())
            .bind(id)
            .execute(&mut *tx)
            .await;
        match attempt {
            Ok(done) => {
                sqlx::query("RELEASE SAVEPOINT purge_row")
                    .execute(&mut *tx)
                    .await?;
                result.deleted += done.rows_affected();
            }
            Err(err) if is_foreign_key_violation(&err) => {
                sqlx::query("ROLLBACK TO SAVEPOINT purge_row")
                    .execute(&mut *tx)
                    .await?;
                result.kept += 1;
            }
            Err(err) => return Err(err.into()),
        }
    }
    tx.commit().await?;
    Ok(result)
}

/// Tables with `deleted_at`, referencing tables before the ones they
/// reference.
async fn discover(db: &Database) -> Result<Vec<Candidate>> {
    let mut tx = db.scoped(acting::system()).begin().await?;
    let rows = sqlx::query!(
        r#"
        SELECT c.oid::int8 AS "oid!", n.nspname::text AS "schema!", c.relname::text AS "table!",
               EXISTS (SELECT 1 FROM pg_attribute a
                       WHERE a.attrelid = c.oid AND a.attname = 'id'
                         AND a.atttypid = 'uuid'::regtype AND NOT a.attisdropped) AS "has_id!",
               EXISTS (SELECT 1 FROM pg_attribute a
                       WHERE a.attrelid = c.oid AND a.attname = 'space_id'
                         AND a.atttypid = 'uuid'::regtype AND NOT a.attisdropped) AS "has_space!"
        FROM pg_class c
        JOIN pg_namespace n ON n.oid = c.relnamespace
        JOIN pg_attribute d ON d.attrelid = c.oid AND d.attname = 'deleted_at' AND NOT d.attisdropped
        WHERE c.relkind IN ('r', 'p')
          AND NOT c.relispartition
          AND d.atttypid = 'timestamptz'::regtype
          AND n.nspname NOT IN ('pg_catalog', 'information_schema')
          AND n.nspname NOT LIKE 'pg\_%'
          AND has_table_privilege(c.oid, 'DELETE')
        ORDER BY n.nspname, c.relname
        "#
    )
    .fetch_all(&mut *tx)
    .await?;
    let edges = sqlx::query!(
        r#"SELECT conrelid::int8 AS "child!", confrelid::int8 AS "parent!"
           FROM pg_constraint WHERE contype = 'f' AND conrelid <> confrelid"#
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let candidates: BTreeMap<i64, Candidate> = rows
        .into_iter()
        .map(|r| {
            (
                r.oid,
                Candidate {
                    oid: r.oid,
                    schema: r.schema,
                    table: r.table,
                    has_id: r.has_id,
                    has_space: r.has_space,
                },
            )
        })
        .filter(|(_, c)| !c.is_left_to_its_area())
        .collect();
    let edges: Vec<(i64, i64)> = edges.into_iter().map(|e| (e.child, e.parent)).collect();
    order(candidates, &edges)
}

/// Referencing tables first (Kahn's algorithm); a cycle is broken in name
/// order, and the row-by-row fallback copes with what remains.
fn order(mut candidates: BTreeMap<i64, Candidate>, edges: &[(i64, i64)]) -> Result<Vec<Candidate>> {
    let mut out = Vec::with_capacity(candidates.len());
    while !candidates.is_empty() {
        let blocked: BTreeSet<i64> = edges
            .iter()
            .filter(|(child, parent)| {
                candidates.contains_key(child) && candidates.contains_key(parent)
            })
            .map(|(_, parent)| *parent)
            .collect();
        let ready: Vec<i64> = candidates
            .keys()
            .copied()
            .filter(|oid| !blocked.contains(oid))
            .collect();
        let next = if ready.is_empty() {
            let mut names: Vec<(String, i64)> =
                candidates.values().map(|c| (c.name(), c.oid)).collect();
            names.sort();
            names.into_iter().map(|(_, oid)| oid).take(1).collect()
        } else {
            ready
        };
        let mut batch: Vec<Candidate> = next
            .into_iter()
            .filter_map(|oid| candidates.remove(&oid))
            .collect();
        if batch.is_empty() {
            return Err(Error::internal("purge order did not progress"));
        }
        batch.sort_by_key(Candidate::name);
        out.extend(batch);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(oid: i64, name: &str) -> Candidate {
        Candidate {
            oid,
            schema: "m".into(),
            table: name.into(),
            has_id: true,
            has_space: true,
        }
    }

    fn names(list: &[Candidate]) -> Vec<String> {
        list.iter().map(Candidate::name).collect()
    }

    #[test]
    fn referencing_tables_go_first() {
        // spaces <- notes <- comments; files <- notes
        let all = [
            candidate(1, "spaces"),
            candidate(2, "notes"),
            candidate(3, "comments"),
            candidate(4, "files"),
        ];
        let map = all.into_iter().map(|c| (c.oid, c)).collect();
        let edges = [(2, 1), (3, 2), (2, 4), (5, 1)];
        let ordered = order(map, &edges).unwrap();
        assert_eq!(
            names(&ordered),
            ["m.comments", "m.notes", "m.files", "m.spaces"]
        );
    }

    #[test]
    fn cycles_are_broken() {
        let map = [candidate(1, "a"), candidate(2, "b")]
            .into_iter()
            .map(|c| (c.oid, c))
            .collect();
        let ordered = order(map, &[(1, 2), (2, 1)]).unwrap();
        assert_eq!(ordered.len(), 2);
    }

    #[test]
    fn identifiers_are_quoted() {
        assert_eq!(quote("we\"ird"), "\"we\"\"ird\"");
        let c = candidate(1, "notes");
        assert!(c.statement(false).contains("DELETE FROM \"m\".\"notes\" t"));
        assert!(c.statement(true).contains("AND t.id = $4"));
    }
}
