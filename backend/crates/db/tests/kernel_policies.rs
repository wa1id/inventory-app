//! The insert and update paths of every kernel table, as `thuis_app` with the
//! same session context the application uses. Each test is a regression test
//! for a hole the security review found (see migration 1004).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::{Duration, Utc};
use sqlx::Postgres;
use sqlx::postgres::PgArguments;
use sqlx::query::Query;
use thuis_db::migrate::{MigrationPlan, MigrationSet};
use thuis_db::{ScopedDb, SystemDb};
use thuis_kernel::SpaceRole;
use thuis_kernel::acting::{self, SYSTEM_USER_ID};
use thuis_kernel::identity::session;
use thuis_testkit::TestDb;
use thuis_testkit::demo::DEMO_RANGE;
use uuid::Uuid;

type Q = Query<'static, Postgres, PgArguments>;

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

/// Runs one statement as `db` in its own transaction and commits; returns the
/// affected rows.
async fn run(db: &ScopedDb, query: Q) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await.expect("begin");
    let n = query.execute(&mut *tx).await?.rows_affected();
    tx.commit().await.expect("commit");
    Ok(n)
}

/// The same as kernel code (system context).
async fn run_system(db: &SystemDb, query: Q) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await.expect("begin");
    let n = query.execute(&mut *tx).await?.rows_affected();
    tx.commit().await.expect("commit");
    Ok(n)
}

fn code(err: &sqlx::Error) -> String {
    match err {
        sqlx::Error::Database(e) => e.code().unwrap_or_default().into_owned(),
        other => format!("{other}"),
    }
}

#[track_caller]
fn denied(result: Result<u64, sqlx::Error>) {
    match result {
        Err(err) => assert_eq!(code(&err), "42501", "{err}"),
        Ok(n) => panic!("expected a row-level security rejection, got {n} rows"),
    }
}

fn job(space: Option<Uuid>, unique_key: Option<&str>) -> Q {
    sqlx::query("INSERT INTO core.jobs (kind, space_id, unique_key) VALUES ('demo.remind', $1, $2)")
        .bind(space)
        .bind(unique_key.map(str::to_owned))
}

#[tokio::test]
async fn jobs_are_queued_as_yourself_into_spaces_you_may_write() {
    let db = TestDb::new().await;
    let bob = db.user("Bob").await;
    let carol = db.user("Carol").await;
    let walid = db.admin("Walid").await;
    let as_bob = db.scoped(bob.id, false);
    let as_carol = db.scoped(carol.id, false);

    // Not into someone else's space, not as someone else, not pre-claimed.
    denied(run(&as_bob, job(Some(carol.personal_space), None)).await);
    denied(
        run(
            &as_bob,
            sqlx::query(
                "INSERT INTO core.jobs (kind, space_id, created_by) VALUES ('demo.x', $1, $2)",
            )
            .bind(bob.personal_space)
            .bind(walid.id),
        )
        .await,
    );
    for column in [
        "status = 'running'",
        "attempts = 3",
        "locked_until = now()",
        "locked_by = 'w1'",
        "last_error = 'x'",
        "finished_at = now()",
    ] {
        let (col, val) = column.split_once(" = ").unwrap();
        denied(
            run(
                &as_bob,
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "INSERT INTO core.jobs (kind, space_id, {col}) VALUES ('demo.x', $1, {val})"
                )))
                .bind(bob.personal_space),
            )
            .await,
        );
    }

    // A global job: fine without a unique key; a key there is system/admin only.
    assert_eq!(run(&as_bob, job(None, None)).await.unwrap(), 1);
    denied(run(&as_bob, job(None, Some("system.purge"))).await);
    assert_eq!(
        run(&db.scoped(walid.id, true), job(None, Some("system.purge")))
            .await
            .unwrap(),
        1
    );

    // Unique keys are per space: Carol's key does not block Bob's, and the
    // same key twice in one space is a conflict.
    assert_eq!(
        run(
            &as_carol,
            job(Some(carol.personal_space), Some("demo.remind:1"))
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        run(
            &as_bob,
            job(Some(bob.personal_space), Some("demo.remind:1"))
        )
        .await
        .unwrap(),
        1
    );
    let err = run(
        &as_bob,
        job(Some(bob.personal_space), Some("demo.remind:1")),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), "23505", "{err}");

    // Every job Bob queued is his.
    let creators: Vec<Option<Uuid>> = sqlx::query_scalar(
        "SELECT DISTINCT created_by FROM core.jobs WHERE space_id = $1 OR (space_id IS NULL AND unique_key IS NULL)",
    )
    .bind(bob.personal_space)
    .fetch_all(db.superuser())
    .await
    .unwrap();
    assert_eq!(creators, vec![Some(bob.id)]);
}

fn event(space: Option<Uuid>) -> Q {
    sqlx::query("INSERT INTO core.events (type, space_id) VALUES ('demo.note.created', $1)")
        .bind(space)
}

#[tokio::test]
async fn events_are_emitted_as_yourself_by_people_who_may_write() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let walid = db.admin("Walid").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, alice.id, SpaceRole::Editor, None).await;
    db.add_member(home, bob.id, SpaceRole::Viewer, None).await;
    let as_alice = db.scoped(alice.id, false);
    let as_bob = db.scoped(bob.id, false);

    // A viewer cannot announce changes; nobody can sign as someone else.
    denied(run(&as_bob, event(Some(home))).await);
    denied(
        run(
            &as_alice,
            sqlx::query("INSERT INTO core.events (type, space_id, actor_id) VALUES ('demo.note.deleted', $1, $2)")
                .bind(home)
                .bind(bob.id),
        )
        .await,
    );
    denied(
        run(
            &as_alice,
            sqlx::query("INSERT INTO core.events (type, space_id, dispatched_at) VALUES ('demo.x', $1, now())").bind(home),
        )
        .await,
    );
    // Events without a space fan out to everyone: system and admin only.
    denied(run(&as_bob, event(None)).await);
    assert_eq!(
        run(&db.scoped(walid.id, true), event(None)).await.unwrap(),
        1
    );
    assert_eq!(run_system(&db.system(), event(None)).await.unwrap(), 1);

    // The editor emits as herself.
    assert_eq!(run(&as_alice, event(Some(home))).await.unwrap(), 1);
    let actor: Option<Uuid> =
        sqlx::query_scalar("SELECT actor_id FROM core.events WHERE space_id = $1")
            .bind(home)
            .fetch_one(db.superuser())
            .await
            .unwrap();
    assert_eq!(actor, Some(alice.id));
}

fn audit(space: Option<Uuid>, via_admin: bool) -> Q {
    sqlx::query("INSERT INTO core.audit_log (action, space_id, via_admin) VALUES ('demo.note.updated', $1, $2)")
        .bind(space)
        .bind(via_admin)
}

#[tokio::test]
async fn audit_entries_are_your_own_in_spaces_you_can_see() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let carol = db.user("Carol").await;
    let walid = db.admin("Walid").await;
    let as_bob = db.scoped(bob.id, false);

    denied(run(&as_bob, audit(Some(carol.personal_space), false)).await);
    denied(run(&as_bob, audit(Some(bob.personal_space), true)).await);
    denied(
        run(
            &as_bob,
            sqlx::query("INSERT INTO core.audit_log (action, actor_id) VALUES ('demo.x', $1)")
                .bind(alice.id),
        )
        .await,
    );
    assert_eq!(
        run(&as_bob, audit(Some(bob.personal_space), false))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        run(
            &db.scoped(walid.id, true),
            audit(Some(carol.personal_space), true)
        )
        .await
        .unwrap(),
        1
    );

    let rows: Vec<(Option<Uuid>, bool)> =
        sqlx::query_as("SELECT actor_id, via_admin FROM core.audit_log ORDER BY at, id")
            .fetch_all(db.superuser())
            .await
            .unwrap();
    assert_eq!(rows, vec![(Some(bob.id), false), (Some(walid.id), true)]);
}

async fn session_id(db: &TestDb, user: Uuid) -> Uuid {
    sqlx::query_scalar("SELECT id FROM core.sessions WHERE user_id = $1 ORDER BY id DESC LIMIT 1")
        .bind(user)
        .fetch_one(db.superuser())
        .await
        .unwrap()
}

fn update_session(set: &str, id: Uuid) -> Q {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE core.sessions SET {set} WHERE id = $1"
    )))
    .bind(id)
}

#[tokio::test]
async fn people_cannot_resurrect_rekey_or_extend_their_sessions() {
    let db = TestDb::new().await;
    let bob = db.user("Bob").await;
    let alice = db.user("Alice").await;
    let as_bob = db.scoped(bob.id, false);
    let token = db.session(bob.id).await;
    let phone = session_id(&db, bob.id).await;

    // What a person may do with their own session.
    assert_eq!(
        run(
            &as_bob,
            update_session("device_name = 'Bob''s phone'", phone)
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        run(&as_bob, update_session("apns_token = 'abc'", phone))
            .await
            .unwrap(),
        1
    );

    // What they may not.
    for set in [
        "kind = 'agent'",
        "token_hash = sha256('x'::bytea)",
        "expires_at = now() + interval '10 years'",
        "scopes = '{printing.agent}'",
        "created_at = now()",
    ] {
        denied(run(&as_bob, update_session(set, phone)).await);
    }
    let moved = sqlx::query("UPDATE core.sessions SET user_id = $2 WHERE id = $1")
        .bind(phone)
        .bind(alice.id);
    denied(run(&as_bob, moved).await);

    // Revoked stays revoked, for everyone.
    assert_eq!(
        run(&as_bob, update_session("revoked_at = now()", phone))
            .await
            .unwrap(),
        1
    );
    denied(run(&as_bob, update_session("revoked_at = NULL", phone)).await);
    denied(run_system(&db.system(), update_session("revoked_at = NULL", phone)).await);
    assert!(
        session::authenticate(&db.system(), &token)
            .await
            .unwrap()
            .is_none()
    );

    // Kernel code may still manage expiry.
    db.session(bob.id).await;
    let laptop = session_id(&db, bob.id).await;
    assert_eq!(
        run_system(
            &db.system(),
            update_session("expires_at = now() + interval '1 day'", laptop)
        )
        .await
        .unwrap(),
        1
    );
}

fn update_space(set: &str, id: Uuid) -> Q {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE core.spaces SET {set} WHERE id = $1"
    )))
    .bind(id)
}

#[tokio::test]
async fn space_owners_rename_and_delete_but_cannot_restructure() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let carol = db.user("Carol").await;
    let walid = db.admin("Walid").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, alice.id, SpaceRole::Owner, None).await;
    let as_alice = db.scoped(alice.id, false);

    assert_eq!(
        run(&as_alice, update_space("name = 'Thuis'", home))
            .await
            .unwrap(),
        1
    );
    denied(run(&as_alice, update_space("kind = 'personal'", home)).await);
    denied(
        run(
            &as_alice,
            sqlx::query("UPDATE core.spaces SET owner_id = $2 WHERE id = $1")
                .bind(home)
                .bind(carol.id),
        )
        .await,
    );
    denied(
        run(
            &as_alice,
            sqlx::query("UPDATE core.spaces SET created_by = $2 WHERE id = $1")
                .bind(home)
                .bind(alice.id),
        )
        .await,
    );
    // Her personal space cannot become shared or someone else's either.
    denied(
        run(
            &as_alice,
            update_space("kind = 'shared'", alice.personal_space),
        )
        .await,
    );

    // Hard deletes cascade into every module table: admin and system only.
    assert_eq!(
        run(&as_alice, sqlx::query("DELETE FROM core.spaces"))
            .await
            .unwrap(),
        0
    );

    // Soft delete works; restoring is the admin's.
    assert_eq!(
        run(&as_alice, update_space("deleted_at = now()", home))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        run(&as_alice, update_space("deleted_at = NULL", home))
            .await
            .unwrap(),
        0
    );
    let deleted: bool =
        sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM core.spaces WHERE id = $1")
            .bind(home)
            .fetch_one(db.superuser())
            .await
            .unwrap();
    assert!(deleted);
    assert_eq!(
        run(
            &db.scoped(walid.id, true),
            update_space("deleted_at = NULL", home)
        )
        .await
        .unwrap(),
        1
    );
    let spaces: i64 = sqlx::query_scalar("SELECT count(*) FROM core.spaces")
        .fetch_one(db.superuser())
        .await
        .unwrap();
    assert_eq!(spaces, 4);
}

fn file(space: Uuid) -> Q {
    sqlx::query(
        "INSERT INTO core.files (space_id, sha256, mime, bytes) \
         VALUES ($1, sha256(gen_random_uuid()::text::bytea), 'text/plain', 1)",
    )
    .bind(space)
}

async fn count(db: &ScopedDb, table: &str) -> i64 {
    let mut tx = db.begin().await.unwrap();
    let n = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

#[tokio::test]
async fn a_deleted_space_grants_nothing() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let walid = db.admin("Walid").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, alice.id, SpaceRole::Owner, None).await;
    db.add_member(home, bob.id, SpaceRole::Viewer, None).await;
    let as_alice = db.scoped(alice.id, false);
    let as_bob = db.scoped(bob.id, false);
    assert_eq!(run(&as_alice, file(home)).await.unwrap(), 1);
    assert_eq!(count(&as_bob, "core.files").await, 1);

    // The owner deletes Home (soft).
    assert_eq!(
        run(&as_alice, update_space("deleted_at = now()", home))
            .await
            .unwrap(),
        1
    );

    assert_eq!(count(&as_bob, "core.files").await, 0);
    assert_eq!(count(&as_alice, "core.files").await, 0);
    denied(run(&as_alice, file(home)).await);
    assert_eq!(
        run(&as_alice, sqlx::query("UPDATE core.files SET mime = 'x'"))
            .await
            .unwrap(),
        0
    );
    // The admin still sees it (and can restore it).
    assert_eq!(count(&db.scoped(walid.id, true), "core.files").await, 1);
}

#[tokio::test]
async fn authorship_cannot_be_claimed_for_someone_else() {
    let db = TestDb::with_plan(&with_demo()).await;
    let alice = db.user("Alice").await;
    let carol = db.user("Carol").await;
    let walid = db.admin("Walid").await;
    let as_alice = db.scoped(alice.id, false);

    let note = |space: Uuid, by: Uuid| {
        sqlx::query("INSERT INTO demo.notes (space_id, body, created_by) VALUES ($1, 'hi', $2)")
            .bind(space)
            .bind(by)
    };
    assert_eq!(
        run(&as_alice, note(alice.personal_space, carol.id))
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        run(
            &as_alice,
            sqlx::query("UPDATE demo.notes SET created_by = $1").bind(carol.id)
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        run(
            &as_alice,
            sqlx::query(
                "INSERT INTO core.files (space_id, sha256, mime, bytes, created_by) \
                 VALUES ($1, sha256('a'::bytea), 'text/plain', 1, $2)"
            )
            .bind(alice.personal_space)
            .bind(carol.id)
        )
        .await
        .unwrap(),
        1
    );
    assert_eq!(
        run(
            &as_alice,
            sqlx::query(
                "INSERT INTO core.settings (key, user_id, value, updated_by) \
                 VALUES ('demo.theme', $1, '\"dark\"', $2)"
            )
            .bind(alice.id)
            .bind(carol.id)
        )
        .await
        .unwrap(),
        1
    );
    // The admin may record work done for someone (imports).
    assert_eq!(
        run(
            &db.scoped(walid.id, true),
            note(carol.personal_space, carol.id)
        )
        .await
        .unwrap(),
        1
    );

    let notes: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT space_id, created_by FROM demo.notes ORDER BY id")
            .fetch_all(db.superuser())
            .await
            .unwrap();
    assert_eq!(
        notes,
        vec![
            (alice.personal_space, alice.id),
            (carol.personal_space, carol.id)
        ]
    );
    let file_by: Option<Uuid> = sqlx::query_scalar("SELECT created_by FROM core.files")
        .fetch_one(db.superuser())
        .await
        .unwrap();
    assert_eq!(file_by, Some(alice.id));
    let setting_by: Option<Uuid> = sqlx::query_scalar("SELECT updated_by FROM core.settings")
        .fetch_one(db.superuser())
        .await
        .unwrap();
    assert_eq!(setting_by, Some(alice.id));
}

#[tokio::test]
async fn links_and_references_stay_within_a_space() {
    let db = TestDb::with_plan(&with_demo()).await;
    let bob = db.user("Bob").await;
    let carol = db.user("Carol").await;
    let as_bob = db.scoped(bob.id, false);
    let as_carol = db.scoped(carol.id, false);

    // Carol's file and a link to it.
    assert_eq!(run(&as_carol, file(carol.personal_space)).await.unwrap(), 1);
    let carols_file: Uuid = sqlx::query_scalar("SELECT id FROM core.files")
        .fetch_one(db.superuser())
        .await
        .unwrap();
    let from = Uuid::now_v7();
    let link = |space: Uuid| {
        sqlx::query(
            "INSERT INTO core.entity_links (space_id, from_kind, from_id, to_kind, to_id, relation) \
             VALUES ($1, 'demo.note', $2, 'core.file', $3, 'attachment')",
        )
        .bind(space)
        .bind(from)
        .bind(carols_file)
    };
    assert_eq!(run(&as_carol, link(carol.personal_space)).await.unwrap(), 1);

    // The same tuple in Bob's space neither collides nor tells him anything.
    assert_eq!(run(&as_bob, link(bob.personal_space)).await.unwrap(), 1);
    let err = run(&as_carol, link(carol.personal_space))
        .await
        .unwrap_err();
    assert_eq!(code(&err), "23505", "{err}");

    // A note can only reference a file of its own space, and a missing file
    // and someone else's file fail the same way.
    let note = |file: Uuid| {
        sqlx::query("INSERT INTO demo.notes (space_id, body, file_id) VALUES ($1, 'x', $2)")
            .bind(bob.personal_space)
            .bind(file)
    };
    let theirs = run(&as_bob, note(carols_file)).await.unwrap_err();
    let missing = run(&as_bob, note(Uuid::now_v7())).await.unwrap_err();
    assert_eq!(code(&theirs), "23503", "{theirs}");
    assert_eq!(code(&missing), "23503", "{missing}");
    assert_eq!(run(&as_bob, file(bob.personal_space)).await.unwrap(), 1);
    let bobs_file: Uuid = sqlx::query_scalar("SELECT id FROM core.files WHERE space_id = $1")
        .bind(bob.personal_space)
        .fetch_one(db.superuser())
        .await
        .unwrap();
    assert_eq!(run(&as_bob, note(bobs_file)).await.unwrap(), 1);
}

#[tokio::test]
async fn notifications_and_settings_follow_their_owner() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, alice.id, SpaceRole::Owner, None).await;
    db.add_member(home, bob.id, SpaceRole::Editor, None).await;
    let as_alice = db.scoped(alice.id, false);
    let as_bob = db.scoped(bob.id, false);

    let notify = |user: Uuid| {
        sqlx::query(
            "INSERT INTO core.notifications (user_id, kind, title) VALUES ($1, 'demo.hello', 'Hi')",
        )
        .bind(user)
    };
    denied(run(&as_bob, notify(bob.id)).await);
    assert_eq!(run_system(&db.system(), notify(bob.id)).await.unwrap(), 1);
    assert_eq!(count(&as_bob, "core.notifications").await, 1);
    assert_eq!(count(&as_alice, "core.notifications").await, 0);
    let mark_read = sqlx::query("UPDATE core.notifications SET read_at = now()");
    assert_eq!(run(&as_alice, mark_read).await.unwrap(), 0);
    let mark_read = sqlx::query("UPDATE core.notifications SET read_at = now()");
    assert_eq!(run(&as_bob, mark_read).await.unwrap(), 1);

    let setting = |space: Option<Uuid>, user: Option<Uuid>| {
        sqlx::query("INSERT INTO core.settings (key, space_id, user_id, value) VALUES ('demo.theme', $1, $2, '1')")
            .bind(space)
            .bind(user)
    };
    assert_eq!(run(&as_bob, setting(None, Some(bob.id))).await.unwrap(), 1);
    denied(run(&as_bob, setting(None, Some(alice.id))).await);
    denied(run(&as_bob, setting(None, None)).await);
    // Space settings: owners only.
    denied(run(&as_bob, setting(Some(home), None)).await);
    assert_eq!(run(&as_alice, setting(Some(home), None)).await.unwrap(), 1);
}

#[tokio::test]
async fn background_work_acts_as_a_rechecked_person_or_the_system_identity() {
    let db = TestDb::with_plan(&with_demo()).await;
    let alice = db.user("Alice").await;
    let walid = db.admin("Walid").await;
    let gone = db.user("Gone").await;
    sqlx::query("UPDATE core.users SET status = 'disabled' WHERE id = $1")
        .bind(gone.id)
        .execute(db.superuser())
        .await
        .unwrap();

    let mut tx = db.system().begin().await.unwrap();
    let as_alice = acting::as_person(&mut tx, alice.id).await.unwrap().unwrap();
    assert_eq!((as_alice.user_id, as_alice.is_admin), (alice.id, false));
    let as_walid = acting::as_person(&mut tx, walid.id).await.unwrap().unwrap();
    assert!(as_walid.is_admin);
    assert!(acting::as_person(&mut tx, gone.id).await.unwrap().is_none());
    assert!(
        acting::as_person(&mut tx, Uuid::now_v7())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        acting::as_person(&mut tx, SYSTEM_USER_ID).await.unwrap(),
        Some(acting::system())
    );
    // The system identity can never be switched on.
    let err = sqlx::query("UPDATE core.users SET status = 'active' WHERE id = $1")
        .bind(SYSTEM_USER_ID)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    assert_eq!(code(&err), "23514", "{err}");
    drop(tx);

    // Scheduled work: every space, as "Thuis".
    let system = db.database().scoped(acting::system());
    assert_eq!(
        run(
            &system,
            sqlx::query("INSERT INTO demo.notes (space_id, body) VALUES ($1, 'reminder')")
                .bind(alice.personal_space)
        )
        .await
        .unwrap(),
        1
    );
    let by: Uuid = sqlx::query_scalar("SELECT created_by FROM demo.notes")
        .fetch_one(db.superuser())
        .await
        .unwrap();
    assert_eq!(by, SYSTEM_USER_ID);

    // It cannot sign in, even with a session row.
    let mut tx = db.system().begin().await.unwrap();
    let created = session::create(
        &mut tx,
        &session::NewSession {
            user_id: SYSTEM_USER_ID,
            kind: thuis_kernel::SessionKind::App,
            device_name: None,
            platform: None,
            expires_at: Some(Utc::now() + Duration::days(1)),
            scopes: &[],
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(
        session::authenticate(&db.system(), created.token.expose())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn agent_sessions_need_valid_scopes() {
    let db = TestDb::new().await;
    let walid = db.admin("Walid").await;
    let mut tx = db.system().begin().await.unwrap();
    for (kind, scopes) in [
        (thuis_kernel::SessionKind::Agent, &[][..]),
        (thuis_kernel::SessionKind::Agent, &["returns.write"][..]),
        (thuis_kernel::SessionKind::App, &["printing.agent"][..]),
    ] {
        let err = session::create(
            &mut tx,
            &session::NewSession {
                user_id: walid.id,
                kind,
                device_name: None,
                platform: None,
                expires_at: None,
                scopes,
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, thuis_kernel::Error::Invalid(_)), "{err}");
    }
}
