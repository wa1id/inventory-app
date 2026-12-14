//! Structural security rules, read from the Postgres catalog of a fully
//! migrated database (kernel, demo module and the feature modules). The text checks in
//! `crates/testkit/tests/architecture.rs` are an early warning; this is the
//! real thing: it sees what the migrations actually did, however they were
//! written.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sqlx::PgPool;
use thuis_db::migrate::{MigrationPlan, MigrationSet};
use thuis_testkit::TestDb;
use thuis_testkit::demo::DEMO_RANGE;

async fn migrated() -> TestDb {
    let plan = MigrationPlan::new(vec![
        thuis_kernel::migrations::kernel().unwrap(),
        MigrationSet::new(
            "inventory",
            3000..=3999,
            sqlx::migrate!("../../modules/inventory/migrations"),
        )
        .unwrap(),
        MigrationSet::new(
            "returns",
            4000..=4999,
            sqlx::migrate!("../../modules/returns/migrations"),
        )
        .unwrap(),
        MigrationSet::new(
            "demo",
            DEMO_RANGE,
            sqlx::migrate!("../testkit/migrations/demo"),
        )
        .unwrap(),
    ])
    .unwrap();
    TestDb::with_plan(&plan).await
}

/// Our schemas: everything but Postgres' own.
const OURS: &str = "n.nspname <> 'information_schema' AND n.nspname NOT LIKE 'pg\\_%'";

async fn strings(pool: &PgPool, sql: String) -> Vec<String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_all(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn every_table_is_owned_by_thuis_owner_and_forces_row_level_security() {
    let db = migrated().await;
    let pool = db.superuser();

    // Plain or partitioned tables only: views, materialized views and foreign
    // tables are not filtered the way tables are, so each needs a review and
    // an exception here.
    let other_relations = strings(
        pool,
        format!(
            "SELECT format('%s (relkind %s)', c.oid::regclass, c.relkind) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE {OURS} AND c.relkind IN ('v', 'm', 'f')"
        ),
    )
    .await;
    assert!(other_relations.is_empty(), "{other_relations:?}");

    let tables: Vec<(String, String, bool, bool, i64)> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT c.oid::regclass::text, pg_get_userbyid(c.relowner)::text, \
                c.relrowsecurity, c.relforcerowsecurity, \
                (SELECT count(*) FROM pg_policy p WHERE p.polrelid = c.oid) \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE {OURS} AND c.relkind IN ('r', 'p') \
         ORDER BY 1"
        )))
        .fetch_all(pool)
        .await
        .unwrap();
    assert!(tables.len() >= 14, "found only {tables:?}");
    for (table, owner, rls, force, policies) in tables {
        assert_eq!(owner, "thuis_owner", "{table} is owned by {owner}");
        if table == "_sqlx_migrations" {
            // Bookkeeping, not data: thuis_app may only read it (below).
            continue;
        }
        assert!(rls, "{table}: row-level security is not enabled");
        assert!(force, "{table}: row-level security is not forced");
        assert!(policies > 0, "{table}: no policy, so nobody can use it");
    }

    // Every schema, function and type of ours belongs to thuis_owner too.
    // Functions of a trusted extension (pg_trgm, for inventory search) belong
    // to the bootstrap superuser by Postgres' design and are left out.
    let foreign_owned = strings(
        pool,
        format!(
            "SELECT format('schema %s', n.nspname) FROM pg_namespace n \
             WHERE {OURS} AND n.nspname <> 'public' \
               AND pg_get_userbyid(n.nspowner) <> 'thuis_owner' \
             UNION ALL \
             SELECT format('function %s', p.oid::regprocedure) FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE {OURS} AND pg_get_userbyid(p.proowner) <> 'thuis_owner' \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d \
                                WHERE d.classid = 'pg_proc'::regclass \
                                  AND d.objid = p.oid AND d.deptype = 'e')"
        ),
    )
    .await;
    assert!(foreign_owned.is_empty(), "{foreign_owned:?}");
}

#[tokio::test]
async fn nothing_runs_with_more_rights_than_its_caller() {
    let db = migrated().await;
    // SECURITY DEFINER runs as thuis_owner; a policy helper written that way
    // would be a way around row-level security for everyone who calls it.
    let definers = strings(
        db.superuser(),
        format!(
            "SELECT p.oid::regprocedure::text FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE {OURS} AND p.prosecdef"
        ),
    )
    .await;
    assert!(
        definers.is_empty(),
        "SECURITY DEFINER functions: {definers:?}"
    );
}

#[tokio::test]
async fn thuis_app_can_only_use_what_it_was_granted() {
    let db = migrated().await;
    let pool = db.superuser();

    let member: bool =
        sqlx::query_scalar("SELECT pg_has_role('thuis_app', 'thuis_owner', 'MEMBER')")
            .fetch_one(pool)
            .await
            .unwrap();
    assert!(!member, "thuis_app can become thuis_owner");

    let create_db: bool = sqlx::query_scalar(
        "SELECT has_database_privilege('thuis_app', current_database(), 'CREATE')",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(!create_db, "thuis_app may create schemas");

    let create_schema = strings(
        pool,
        format!(
            "SELECT n.nspname::text FROM pg_namespace n \
             WHERE {OURS} AND has_schema_privilege('thuis_app', n.oid, 'CREATE')"
        ),
    )
    .await;
    assert!(
        create_schema.is_empty(),
        "thuis_app may create objects in {create_schema:?}"
    );

    // TRUNCATE ignores row-level security; TRIGGER and REFERENCES are DDL-ish.
    let dangerous = strings(
        pool,
        format!(
            "SELECT format('%s %s', c.oid::regclass, privilege) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace, \
                  unnest(ARRAY['TRUNCATE', 'TRIGGER', 'REFERENCES']) AS privilege \
             WHERE {OURS} AND c.relkind IN ('r', 'p') \
               AND has_table_privilege('thuis_app', c.oid, privilege)"
        ),
    )
    .await;
    assert!(dangerous.is_empty(), "{dangerous:?}");

    // The migrations table is read-only for the API.
    let writes = strings(
        pool,
        "SELECT privilege FROM unnest(ARRAY['INSERT', 'UPDATE', 'DELETE']) AS privilege \
         WHERE has_table_privilege('thuis_app', 'public._sqlx_migrations', privilege)"
            .to_owned(),
    )
    .await;
    assert!(
        writes.is_empty(),
        "thuis_app may {writes:?} _sqlx_migrations"
    );

    // And the login itself passes the API's start-up check.
    let check = db.database().check_role().await.unwrap();
    assert!(check.is_ok(), "{check}");
}
