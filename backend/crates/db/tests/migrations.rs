//! The migration runner: several migrators sharing one `_sqlx_migrations`
//! table (disjoint version ranges, ignore_missing), as thuis_owner, idempotent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use thuis_db::migrate::{self, MigrationPlan, MigrationSet};
use thuis_testkit::TestDb;
use thuis_testkit::demo::DEMO_RANGE;

fn kernel_and_demo() -> MigrationPlan {
    MigrationPlan::new(vec![
        thuis_kernel::migrations::kernel().unwrap(),
        MigrationSet::new(
            "demo",
            DEMO_RANGE,
            sqlx::migrate!("../testkit/migrations/demo"),
        )
        .unwrap(),
    ])
    .unwrap()
}

fn kernel_only() -> MigrationPlan {
    MigrationPlan::new(vec![thuis_kernel::migrations::kernel().unwrap()]).unwrap()
}

#[tokio::test]
async fn module_sets_share_one_table_and_rerun_cleanly() {
    let db = TestDb::empty().await;
    let mut conn = db.superuser_connection().await;
    let plan = kernel_and_demo();

    let status = migrate::status(&mut conn, &plan).await.unwrap();
    assert_eq!(status.pending, plan.versions());

    let applied = migrate::run(&mut conn, &plan).await.unwrap();
    assert_eq!(applied, plan.versions());
    assert!(applied.contains(&1000) && applied.contains(&9000));

    // Second run: nothing to do, no error.
    assert!(migrate::run(&mut conn, &plan).await.unwrap().is_empty());
    let status = migrate::status(&mut conn, &plan).await.unwrap();
    assert!(status.is_current(), "{status:?}");
    assert!(status.unknown.is_empty());

    // A binary without the demo module still runs: the kernel migrator
    // ignores the demo rows (ignore_missing) and reports them as unknown.
    let older = kernel_only();
    assert!(migrate::run(&mut conn, &older).await.unwrap().is_empty());
    let status = migrate::status(&mut conn, &older).await.unwrap();
    assert!(status.is_current());
    assert_eq!(status.unknown, vec![9000]);

    // Everything is owned by thuis_owner, and the runner reset its role.
    let owners = sqlx::query_scalar!(
        r#"SELECT DISTINCT pg_get_userbyid(c.relowner) AS "owner!"
           FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
           WHERE n.nspname IN ('core', 'demo') OR c.relname = '_sqlx_migrations'"#
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    assert_eq!(owners, vec!["thuis_owner".to_owned()]);
    let who = sqlx::query_scalar!(r#"SELECT current_user AS "who!""#)
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_ne!(who, "thuis_owner");
}

#[tokio::test]
async fn an_older_binary_refuses_a_database_a_newer_one_migrated() {
    let db = TestDb::empty().await;
    let mut conn = db.superuser_connection().await;
    let plan = kernel_only();
    migrate::run(&mut conn, &plan).await.unwrap();
    // A newer version applied 1999 (in the kernel's range, unknown here),
    // and a module this binary leaves out applied 9001: only the first one
    // makes the database newer.
    for version in [1999_i64, 9001] {
        sqlx::query!(
            "INSERT INTO public._sqlx_migrations \
             (version, description, success, checksum, execution_time) \
             VALUES ($1, 'from a newer version', true, '\\x00', 0)",
            version
        )
        .execute(&mut conn)
        .await
        .unwrap();
    }
    let status = migrate::status(&mut conn, &plan).await.unwrap();
    assert_eq!(status.newer, vec![1999]);
    assert_eq!(status.unknown, vec![9001]);
    assert!(!status.is_current(), "{status:?}");

    let refused = migrate::run(&mut conn, &plan).await.unwrap_err();
    assert!(
        matches!(&refused, thuis_db::DbError::NewerDatabase(v) if v == &[1999]),
        "{refused:?}"
    );
    assert!(refused.to_string().contains("Rolling back"), "{refused}");
    // The runner gave the lock and the role back.
    let who = sqlx::query_scalar!(r#"SELECT current_user AS "who!""#)
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_ne!(who, "thuis_owner");
    let locked = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM pg_locks WHERE locktype = 'advisory' AND pid = pg_backend_pid()"#
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(locked, 0);
}

#[tokio::test]
async fn thuis_app_can_check_readiness() {
    let db = TestDb::new().await;
    let status = db
        .database()
        .migration_status(&kernel_only())
        .await
        .unwrap();
    assert!(status.is_current(), "{status:?}");
    db.database().ping().await.unwrap();
}
