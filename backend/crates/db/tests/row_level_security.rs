//! The security model, proven against real Postgres.
//!
//! Every test acts through the same handles the application uses: a
//! `ScopedDb` (thuis_app + session context) for people, a `SystemDb` for
//! kernel work, and the owner role for the FORCE test. The superuser pool is
//! only used to look behind row-level security and confirm what is there.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::{Duration, Utc};
use thuis_db::{PgConnection, ScopedDb};
use thuis_kernel::SpaceRole;
use thuis_testkit::TestDb;
use uuid::Uuid;

/// Inserts a file row as `db` and returns its id.
async fn insert_file(db: &ScopedDb, space: Uuid) -> Result<Uuid, sqlx::Error> {
    let mut tx = db.begin().await.expect("begin");
    let id = sqlx::query_scalar!(
        "INSERT INTO core.files (space_id, sha256, mime, bytes) \
         VALUES ($1, sha256(gen_random_uuid()::text::bytea), 'application/pdf', 1024) \
         RETURNING id",
        space
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await.expect("commit");
    Ok(id)
}

/// Inserts an entity link as `db`.
async fn insert_link(db: &ScopedDb, space: Uuid, file: Uuid) -> Result<Uuid, sqlx::Error> {
    let mut tx = db.begin().await.expect("begin");
    let id = sqlx::query_scalar!(
        "INSERT INTO core.entity_links (space_id, from_kind, from_id, to_kind, to_id, relation) \
         VALUES ($1, 'demo.note', gen_random_uuid(), 'core.file', $2, 'attachment') RETURNING id",
        space,
        file
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await.expect("commit");
    Ok(id)
}

/// `SELECT count(*)` with no WHERE clause at all, as `db`.
async fn count_files(db: &ScopedDb) -> i64 {
    let mut tx = db.begin().await.expect("begin");
    let n = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.files"#)
        .fetch_one(&mut *tx)
        .await
        .expect("count files");
    tx.commit().await.expect("commit");
    n
}

async fn count_links(db: &ScopedDb) -> i64 {
    let mut tx = db.begin().await.expect("begin");
    let n = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.entity_links"#)
        .fetch_one(&mut *tx)
        .await
        .expect("count links");
    tx.commit().await.expect("commit");
    n
}

/// `UPDATE core.files SET ...` with no WHERE clause; returns affected rows.
async fn update_all_files(db: &ScopedDb) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await.expect("begin");
    let n = sqlx::query!("UPDATE core.files SET mime = 'text/plain'")
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await.expect("commit");
    Ok(n)
}

/// `DELETE FROM core.files` with no WHERE clause; returns affected rows.
async fn delete_all_files(db: &ScopedDb) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await.expect("begin");
    let n = sqlx::query!("DELETE FROM core.files")
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await.expect("commit");
    Ok(n)
}

/// Row-level security's WITH CHECK rejection.
fn is_rls_violation(err: &sqlx::Error) -> bool {
    matches!(err, sqlx::Error::Database(e) if e.code().as_deref() == Some("42501"))
}

/// What is really in the table, bypassing row-level security.
async fn real_files(db: &TestDb) -> Vec<(Uuid, String)> {
    sqlx::query!("SELECT id, mime FROM core.files ORDER BY id")
        .fetch_all(db.superuser())
        .await
        .expect("superuser read")
        .into_iter()
        .map(|r| (r.id, r.mime))
        .collect()
}

#[tokio::test]
async fn member_cannot_touch_another_persons_personal_space() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let as_alice = db.scoped(alice.id, false);
    let as_bob = db.scoped(bob.id, false);

    let file = insert_file(&as_alice, alice.personal_space).await.unwrap();
    insert_link(&as_alice, alice.personal_space, file)
        .await
        .unwrap();
    assert_eq!(count_files(&as_alice).await, 1);
    assert_eq!(count_links(&as_alice).await, 1);

    // No WHERE clause, and still nothing of Alice's.
    assert_eq!(count_files(&as_bob).await, 0);
    assert_eq!(count_links(&as_bob).await, 0);

    // Not even by id.
    let mut tx = as_bob.begin().await.unwrap();
    let found = sqlx::query_scalar!("SELECT id FROM core.files WHERE id = $1", file)
        .fetch_optional(&mut *tx)
        .await
        .unwrap();
    assert_eq!(found, None);
    drop(tx);

    // Writing into her space is rejected; blanket update/delete touch nothing.
    let err = insert_file(&as_bob, alice.personal_space)
        .await
        .unwrap_err();
    assert!(is_rls_violation(&err), "{err}");
    let err = insert_link(&as_bob, alice.personal_space, file)
        .await
        .unwrap_err();
    assert!(is_rls_violation(&err), "{err}");
    assert_eq!(update_all_files(&as_bob).await.unwrap(), 0);
    assert_eq!(delete_all_files(&as_bob).await.unwrap(), 0);

    // Moving her file into his own space is impossible too.
    let mut tx = as_bob.begin().await.unwrap();
    let moved = sqlx::query!(
        "UPDATE core.files SET space_id = $1 WHERE id = $2",
        bob.personal_space,
        file
    )
    .execute(&mut *tx)
    .await
    .unwrap()
    .rows_affected();
    assert_eq!(moved, 0);
    drop(tx);

    assert_eq!(
        real_files(&db).await,
        vec![(file, "application/pdf".to_owned())]
    );
}

#[tokio::test]
async fn viewer_of_a_shared_space_reads_but_cannot_write() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, alice.id, SpaceRole::Editor, None).await;
    db.add_member(home, bob.id, SpaceRole::Viewer, None).await;
    let as_alice = db.scoped(alice.id, false);
    let as_bob = db.scoped(bob.id, false);

    let file = insert_file(&as_alice, home).await.unwrap();
    insert_link(&as_alice, home, file).await.unwrap();

    // Reads.
    assert_eq!(count_files(&as_bob).await, 1);
    assert_eq!(count_links(&as_bob).await, 1);

    // Cannot insert, update or delete.
    let err = insert_file(&as_bob, home).await.unwrap_err();
    assert!(is_rls_violation(&err), "{err}");
    let err = insert_link(&as_bob, home, file).await.unwrap_err();
    assert!(is_rls_violation(&err), "{err}");
    assert_eq!(update_all_files(&as_bob).await.unwrap(), 0);
    assert_eq!(delete_all_files(&as_bob).await.unwrap(), 0);
    assert_eq!(
        real_files(&db).await,
        vec![(file, "application/pdf".to_owned())]
    );

    // The editor can.
    assert_eq!(update_all_files(&as_alice).await.unwrap(), 1);
    assert_eq!(delete_all_files(&as_alice).await.unwrap(), 1);
}

#[tokio::test]
async fn admin_sees_and_writes_everything() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let admin = db.admin("Walid").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, alice.id, SpaceRole::Editor, None).await;

    let a = insert_file(&db.scoped(alice.id, false), alice.personal_space)
        .await
        .unwrap();
    let b = insert_file(&db.scoped(bob.id, false), bob.personal_space)
        .await
        .unwrap();
    let h = insert_file(&db.scoped(alice.id, false), home)
        .await
        .unwrap();

    // The admin is a member of none of these spaces.
    let as_admin = db.scoped(admin.id, true);
    assert_eq!(count_files(&as_admin).await, 3);
    // Writes anywhere, including another person's personal space.
    insert_file(&as_admin, bob.personal_space).await.unwrap();
    insert_link(&as_admin, alice.personal_space, a)
        .await
        .unwrap();
    assert_eq!(update_all_files(&as_admin).await.unwrap(), 4);
    assert_eq!(delete_all_files(&as_admin).await.unwrap(), 4);
    assert!(real_files(&db).await.is_empty());

    // The same person without the admin flag is just a member.
    let as_plain = db.scoped(admin.id, false);
    assert_eq!(count_files(&as_plain).await, 0);
    let _ = (b, h);
}

#[tokio::test]
async fn force_rls_filters_the_table_owner_too() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    insert_file(&db.scoped(alice.id, false), alice.personal_space)
        .await
        .unwrap();
    insert_file(&db.scoped(bob.id, false), bob.personal_space)
        .await
        .unwrap();
    assert_eq!(real_files(&db).await.len(), 2);

    let mut owner: PgConnection = db.owner_connection().await;
    let who = sqlx::query_scalar!(r#"SELECT current_user AS "who!""#)
        .fetch_one(&mut owner)
        .await
        .unwrap();
    assert_eq!(who, "thuis_owner");
    let owns = sqlx::query!(
        r#"SELECT pg_get_userbyid(relowner) AS "owner!", relrowsecurity, relforcerowsecurity
           FROM pg_class WHERE oid = 'core.files'::regclass"#
    )
    .fetch_one(&mut owner)
    .await
    .unwrap();
    assert_eq!(owns.owner, "thuis_owner");
    assert!(owns.relrowsecurity && owns.relforcerowsecurity);

    // The owner without a session context sees nothing...
    let n = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.files"#)
        .fetch_one(&mut owner)
        .await
        .unwrap();
    assert_eq!(n, 0);

    // ...and with Alice's context only Alice's row.
    let mut tx = sqlx::Connection::begin(&mut owner).await.unwrap();
    sqlx::query!(
        "SELECT set_config('app.user_id', $1, true) AS set",
        alice.id.to_string()
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let n = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.files"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 1);
    tx.rollback().await.unwrap();

    // Neither role can bypass row-level security.
    let roles = sqlx::query!(
        r#"SELECT rolname AS "name!", rolsuper AS "rolsuper!", rolbypassrls AS "rolbypassrls!" FROM pg_roles
           WHERE rolname IN ('thuis_owner', 'thuis_app') ORDER BY rolname"#
    )
    .fetch_all(db.superuser())
    .await
    .unwrap();
    assert_eq!(roles.len(), 2);
    for role in roles {
        assert!(!role.rolsuper && !role.rolbypassrls, "{}", role.name);
    }
}

#[tokio::test]
async fn an_expired_membership_grants_nothing() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let sitter = db.user("Sitter").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, alice.id, SpaceRole::Owner, None).await;
    insert_file(&db.scoped(alice.id, false), home)
        .await
        .unwrap();
    let as_sitter = db.scoped(sitter.id, false);

    // Valid until tomorrow: reads and writes.
    db.add_member(
        home,
        sitter.id,
        SpaceRole::Editor,
        Some(Utc::now() + Duration::days(1)),
    )
    .await;
    assert_eq!(count_files(&as_sitter).await, 1);
    insert_file(&as_sitter, home).await.unwrap();

    // Expired an hour ago: nothing.
    db.add_member(
        home,
        sitter.id,
        SpaceRole::Editor,
        Some(Utc::now() - Duration::hours(1)),
    )
    .await;
    assert_eq!(count_files(&as_sitter).await, 0);
    let err = insert_file(&as_sitter, home).await.unwrap_err();
    assert!(is_rls_violation(&err), "{err}");
    assert_eq!(update_all_files(&as_sitter).await.unwrap(), 0);
    assert_eq!(delete_all_files(&as_sitter).await.unwrap(), 0);
    assert_eq!(real_files(&db).await.len(), 2);
}

#[tokio::test]
async fn system_context_does_not_open_space_scoped_tables() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    insert_file(&db.scoped(alice.id, false), alice.personal_space)
        .await
        .unwrap();

    let mut tx = db.system().begin().await.unwrap();
    // Kernel tables: visible to system.
    let users = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.users"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    // Alice and the system identity.
    assert_eq!(users, 2);
    // Space-scoped tables: core.can_access ignores app.system.
    let files = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.files"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(files, 0);
    let err = sqlx::query!(
        "INSERT INTO core.files (space_id, sha256, mime, bytes) \
         VALUES ($1, sha256('x'::bytea), 'text/plain', 1)",
        alice.personal_space
    )
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(is_rls_violation(&err), "{err}");
}

#[tokio::test]
async fn people_only_see_their_own_memberships_and_sessions() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    db.session(alice.id).await;
    db.session(bob.id).await;
    let as_bob = db.scoped(bob.id, false);

    let mut tx = as_bob.begin().await.unwrap();
    let memberships = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.space_members"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let sessions = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.sessions"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    // Display names of everyone are visible; that is by design.
    let users = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.users"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    // Members cannot promote themselves.
    let promoted = sqlx::query!(
        "UPDATE core.users SET is_admin = true WHERE id = $1",
        bob.id
    )
    .execute(&mut *tx)
    .await
    .unwrap()
    .rows_affected();
    // Nor read the audit log.
    let audit = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.audit_log"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    drop(tx);

    assert_eq!(memberships, 1);
    assert_eq!(sessions, 1);
    // Alice, Bob and the system identity ("Thuis").
    assert_eq!(users, 3);
    assert_eq!(promoted, 0);
    assert_eq!(audit, 0);
}

#[tokio::test]
async fn without_a_session_context_thuis_app_sees_nothing() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    insert_file(&db.scoped(alice.id, false), alice.personal_space)
        .await
        .unwrap();
    db.session(alice.id).await;

    // A raw connection from the app pool, as a module that skipped ScopedDb would get.
    let mut conn = raw_app_connection(&db).await;
    for table in [
        "core.users",
        "core.sessions",
        "core.space_members",
        "core.files",
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&mut conn)
                .await
                .unwrap();
        assert_eq!(n, 0, "{table}");
    }
}

/// Opens a plain connection as thuis_app (no session context).
async fn raw_app_connection(db: &TestDb) -> PgConnection {
    use sqlx::Connection;
    let url = std::env::var("THUIS_TEST_DATABASE_URL").unwrap();
    let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
    PgConnection::connect_with(
        &options
            .username("thuis_app")
            .password(thuis_testkit::DEV_APP_PASSWORD)
            .database(db.name()),
    )
    .await
    .unwrap()
}
