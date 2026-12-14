//! The session context dies with its transaction, whatever happens to the
//! transaction; transaction options work; and the role check tells the API's
//! login apart from roles that could bypass row-level security.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Connection, PgConnection, PgPool};
use thuis_db::{Database, PoolSettings, ScopedDb, SessionContext, TxOptions, role};
use thuis_testkit::{DEV_APP_PASSWORD, DEV_OWNER_PASSWORD, TestDb};

fn options(db: &TestDb) -> PgConnectOptions {
    let url = std::env::var("THUIS_TEST_DATABASE_URL").unwrap();
    let options: PgConnectOptions = url.parse().unwrap();
    options.database(db.name())
}

fn as_app(db: &TestDb) -> PgConnectOptions {
    options(db).username("thuis_app").password(DEV_APP_PASSWORD)
}

/// What a connection fresh out of the pool would run with.
async fn leftover_context(pool: &PgPool) -> (Option<String>, bool, bool) {
    let mut conn = pool.acquire().await.unwrap();
    sqlx::query_as("SELECT core.current_user_id()::text, core.is_admin(), core.is_system()")
        .fetch_one(&mut *conn)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_session_context_never_outlives_its_transaction() {
    let db = TestDb::new().await;
    let walid = db.admin("Walid").await;
    let alice = db.user("Alice").await;
    sqlx::query(
        "INSERT INTO core.files (space_id, sha256, mime, bytes) VALUES ($1, sha256('x'::bytea), 'text/plain', 1)",
    )
    .bind(alice.personal_space)
    .execute(db.superuser())
    .await
    .unwrap();

    // One connection, so every step below reuses the same one.
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(as_app(&db))
        .await
        .unwrap();
    let database = Database::from_pool(pool.clone());
    let admin: ScopedDb = database.scoped(SessionContext {
        user_id: walid.id,
        is_admin: true,
    });
    let clean = (None, false, false);

    // Committed.
    let tx = admin.begin().await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(leftover_context(&pool).await, clean);

    // Dropped without commit.
    let mut tx = admin.begin().await.unwrap();
    sqlx::query("SELECT count(*) FROM core.files")
        .execute(&mut *tx)
        .await
        .unwrap();
    drop(tx);
    assert_eq!(leftover_context(&pool).await, clean);

    // Failed half-way.
    let mut tx = admin.begin().await.unwrap();
    assert!(sqlx::query("SELECT 1 / 0").execute(&mut *tx).await.is_err());
    drop(tx);
    assert_eq!(leftover_context(&pool).await, clean);

    // Cancelled mid-query (a client went away, a timeout fired).
    let cancelled = tokio::time::timeout(Duration::from_millis(200), async {
        let mut tx = admin.begin().await.unwrap();
        sqlx::query("SELECT pg_sleep(5)")
            .execute(&mut *tx)
            .await
            .unwrap();
    })
    .await;
    assert!(cancelled.is_err());
    assert_eq!(leftover_context(&pool).await, clean);

    // System context too.
    let tx = database.system().begin().await.unwrap();
    drop(tx);
    assert_eq!(leftover_context(&pool).await, clean);

    // And without context, the admin's file is invisible again.
    let mut conn = pool.acquire().await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM core.files")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

#[tokio::test]
async fn transaction_options_apply_before_the_context() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let as_alice = db.scoped(alice.id, false);

    let mut tx = as_alice.begin_with(TxOptions::SERIALIZABLE).await.unwrap();
    let (isolation, who): (String, Option<String>) = sqlx::query_as(
        "SELECT current_setting('transaction_isolation'), core.current_user_id()::text",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(isolation, "serializable");
    assert_eq!(who, Some(alice.id.to_string()));
    tx.commit().await.unwrap();

    let mut tx = as_alice.begin_with(TxOptions::READ_ONLY).await.unwrap();
    let err = sqlx::query(
        "INSERT INTO core.files (space_id, sha256, mime, bytes) VALUES ($1, sha256('x'::bytea), 'text/plain', 1)",
    )
    .bind(alice.personal_space)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    // read_only_sql_transaction
    assert!(
        matches!(&err, sqlx::Error::Database(e) if e.code().as_deref() == Some("25006")),
        "{err}"
    );
}

#[tokio::test]
async fn the_role_check_accepts_thuis_app_only() {
    let db = TestDb::new().await;

    let app = db.database().check_role().await.unwrap();
    assert!(app.is_ok(), "{app}");
    assert_eq!(app.role, "thuis_app");

    let mut superuser = PgConnection::connect_with(&options(&db)).await.unwrap();
    let check = role::check(&mut superuser).await.unwrap();
    assert!(check.superuser && !check.is_ok(), "{check}");

    let mut owner = PgConnection::connect_with(
        &options(&db)
            .username("thuis_owner")
            .password(DEV_OWNER_PASSWORD),
    )
    .await
    .unwrap();
    let check = role::check(&mut owner).await.unwrap();
    assert!(check.member_of_owner && check.owns_objects, "{check}");
    assert!(!check.superuser && !check.bypassrls);

    // A pool that requires the app role refuses any other login outright.
    let url = std::env::var("THUIS_TEST_DATABASE_URL").unwrap();
    let wrong = Database::connect(&url, &PoolSettings::default()).await;
    assert!(wrong.is_err(), "a superuser pool was accepted");
    let right = Database::connect(
        &format!(
            "postgres://thuis_app:{DEV_APP_PASSWORD}@{}/{}",
            url.split('@').nth(1).unwrap().split('/').next().unwrap(),
            db.name()
        ),
        &PoolSettings::default(),
    )
    .await
    .unwrap();
    right.ping().await.unwrap();
    right.close().await;
}
