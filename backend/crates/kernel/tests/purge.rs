//! The soft-delete purge against a real database, with a module table.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use thuis_db::migrate::{MigrationPlan, MigrationSet};
use thuis_kernel::jobs::{RETENTION, purge_soft_deleted};
use thuis_testkit::TestDb;
use thuis_testkit::demo::DEMO_RANGE;
use uuid::Uuid;

fn with_demo() -> MigrationPlan {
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

async fn note(db: &TestDb, space: Uuid, author: Uuid, deleted_days_ago: Option<i32>) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO demo.notes (space_id, body, created_by, deleted_at) \
         VALUES ($1, 'note', $2, now() - make_interval(days => $3)) RETURNING id",
    )
    .bind(space)
    .bind(author)
    .bind(deleted_days_ago)
    .fetch_one(db.superuser())
    .await
    .unwrap()
}

async fn exists(db: &TestDb, table: &'static str, id: Uuid) -> bool {
    sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM {table} WHERE id = $1)"
    )))
    .bind(id)
    .fetch_one(db.superuser())
    .await
    .unwrap()
}

#[tokio::test]
async fn rows_deleted_long_enough_ago_go_for_good_with_an_audit_entry() {
    let db = TestDb::with_plan(&with_demo()).await;
    let alice = db.user("Alice").await;
    let old = note(&db, alice.personal_space, alice.id, Some(40)).await;
    let recent = note(&db, alice.personal_space, alice.id, Some(10)).await;
    let live = note(&db, alice.personal_space, alice.id, None).await;

    // A shared space deleted 40 days ago, with a live note: both go.
    let attic = db.shared_space("Attic").await;
    let in_attic = note(&db, attic, alice.id, None).await;
    // One deleted 40 days ago that still holds a file: kept, the files area
    // removes the file (row and blob) first.
    let boxes = db.shared_space("Boxes").await;
    let file: Uuid = sqlx::query_scalar(
        "INSERT INTO core.files (space_id, sha256, mime, bytes) \
         VALUES ($1, sha256('x'), 'text/plain', 1) RETURNING id",
    )
    .bind(boxes)
    .fetch_one(db.superuser())
    .await
    .unwrap();
    // A soft-deleted file is left to the files area too.
    sqlx::query("UPDATE core.files SET deleted_at = now() - interval '40 days' WHERE id = $1")
        .bind(file)
        .execute(db.superuser())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE core.spaces SET deleted_at = now() - interval '40 days' WHERE id = ANY($1)",
    )
    .bind(vec![attic, boxes])
    .execute(db.superuser())
    .await
    .unwrap();

    let report = purge_soft_deleted(db.database(), RETENTION).await.unwrap();

    assert!(!exists(&db, "demo.notes", old).await);
    assert!(exists(&db, "demo.notes", recent).await);
    assert!(exists(&db, "demo.notes", live).await);
    assert!(!exists(&db, "core.spaces", attic).await);
    assert!(!exists(&db, "demo.notes", in_attic).await);
    assert!(exists(&db, "core.spaces", boxes).await);
    assert!(exists(&db, "core.files", file).await);

    let table = |name: &str| {
        report
            .tables
            .iter()
            .find(|t| t.table == name)
            .unwrap_or_else(|| panic!("{name} in {report:?}"))
            .clone()
    };
    assert_eq!(table("demo.notes").deleted, 1);
    let spaces = table("core.spaces");
    assert_eq!((spaces.deleted, spaces.kept), (1, 1));
    assert!(report.tables.iter().all(|t| t.table != "core.files"));
    // Referencing tables first.
    let position = |name: &str| report.tables.iter().position(|t| t.table == name).unwrap();
    assert!(position("demo.notes") < position("core.spaces"));

    let audit: Vec<(String, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT entity, entity_id, space_id FROM core.audit_log \
         WHERE action = 'system.purged' ORDER BY entity",
    )
    .fetch_all(db.superuser())
    .await
    .unwrap();
    assert_eq!(
        audit,
        vec![
            ("core.spaces".into(), Some(attic), None),
            ("demo.notes".into(), Some(old), Some(alice.personal_space)),
        ]
    );

    // Nothing left to do: a second run deletes nothing.
    let again = purge_soft_deleted(db.database(), RETENTION).await.unwrap();
    assert!(again.tables.iter().all(|t| t.deleted == 0), "{again:?}");
}

#[tokio::test]
async fn old_outbox_events_and_finished_jobs_are_cleared() {
    let db = TestDb::new().await;
    sqlx::query(
        "INSERT INTO core.events (type, dispatched_at, at) VALUES \
         ('demo.old', now() - interval '31 days', now() - interval '31 days'), \
         ('demo.recent', now() - interval '1 day', now() - interval '1 day'), \
         ('demo.waiting', NULL, now() - interval '40 days')",
    )
    .execute(db.superuser())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO core.jobs (kind, status, finished_at) VALUES \
         ('demo.a', 'succeeded', now() - interval '31 days'), \
         ('demo.b', 'cancelled', now() - interval '31 days'), \
         ('demo.c', 'failed', now() - interval '31 days'), \
         ('demo.d', 'failed', now() - interval '91 days'), \
         ('demo.e', 'succeeded', now() - interval '1 day'), \
         ('demo.f', 'queued', NULL)",
    )
    .execute(db.superuser())
    .await
    .unwrap();

    let report = purge_soft_deleted(db.database(), RETENTION).await.unwrap();
    assert_eq!((report.events, report.jobs), (1, 3));
    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM core.jobs ORDER BY kind")
        .fetch_all(db.superuser())
        .await
        .unwrap();
    assert_eq!(kinds, ["demo.c", "demo.e", "demo.f"]);
    let events: Vec<String> = sqlx::query_scalar("SELECT type FROM core.events ORDER BY type")
        .fetch_all(db.superuser())
        .await
        .unwrap();
    assert_eq!(events, ["demo.recent", "demo.waiting"]);
    // A shorter retention is honoured (failed jobs: three times as long).
    let report = purge_soft_deleted(db.database(), Duration::from_secs(3600))
        .await
        .unwrap();
    assert_eq!((report.events, report.jobs), (1, 2));
}
