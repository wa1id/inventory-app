//! Identity tables as `thuis_app`: sign-ins in progress and app codes are
//! kernel only; invites and sessions keep their guarantees whoever writes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sqlx::Postgres;
use sqlx::postgres::PgArguments;
use sqlx::query::Query;
use thuis_db::{ScopedDb, SystemDb};
use thuis_kernel::SessionKind;
use thuis_kernel::acting::SYSTEM_USER_ID;
use thuis_kernel::identity::invites::{self, Invitee};
use thuis_kernel::identity::session::{self, Lifetime, NewSession};
use thuis_testkit::TestDb;
use uuid::Uuid;

type Q = Query<'static, Postgres, PgArguments>;

async fn run(db: &ScopedDb, query: Q) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await.expect("begin");
    let n = query.execute(&mut *tx).await?.rows_affected();
    tx.commit().await.expect("commit");
    Ok(n)
}

async fn run_system(db: &SystemDb, query: Q) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await.expect("begin");
    let n = query.execute(&mut *tx).await?.rows_affected();
    tx.commit().await.expect("commit");
    Ok(n)
}

async fn count(db: &ScopedDb, table: &str) -> i64 {
    let mut tx = db.begin().await.expect("begin");
    let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

#[track_caller]
fn denied(result: Result<u64, sqlx::Error>) {
    match result {
        Err(sqlx::Error::Database(e)) => {
            assert_eq!(e.code().as_deref(), Some("42501"), "{e}");
        }
        Err(other) => panic!("unexpected error {other}"),
        Ok(n) => panic!("expected a rejection, got {n} rows"),
    }
}

fn flow() -> Q {
    sqlx::query(
        "INSERT INTO core.auth_flows (state_hash, browser_hash, nonce_hash, pkce_verifier, \
         client, return_to, expires_at) \
         VALUES (sha256(gen_random_uuid()::text::bytea), sha256('b'), sha256('n'), \
                 repeat('v', 43), 'web', '/', now() + interval '10 minutes')",
    )
}

#[tokio::test]
async fn sign_ins_and_app_codes_are_kernel_only() {
    let db = TestDb::new().await;
    let walid = db.admin("Walid").await;
    let sam = db.user("Sam").await;
    let as_admin = db.scoped(walid.id, true);
    let as_sam = db.scoped(sam.id, false);

    // The kernel writes them...
    assert_eq!(run_system(&db.system(), flow()).await.unwrap(), 1);
    assert_eq!(
        run_system(
            &db.system(),
            sqlx::query(
                "INSERT INTO core.app_auth_codes (code_hash, user_id, code_challenge, \
                 redirect_uri, expires_at) \
                 VALUES (sha256('c'), $1, repeat('c', 43), 'thuis://auth/callback', \
                         now() + interval '1 minute')",
            )
            .bind(sam.id),
        )
        .await
        .unwrap(),
        1
    );
    // ...nobody else sees, writes, uses up or deletes them, not even the admin.
    for who in [&as_admin, &as_sam] {
        assert_eq!(count(who, "core.auth_flows").await, 0);
        assert_eq!(count(who, "core.app_auth_codes").await, 0);
        denied(run(who, flow()).await);
        assert_eq!(
            run(
                who,
                sqlx::query("UPDATE core.auth_flows SET used_at = now()")
            )
            .await
            .unwrap(),
            0
        );
        assert_eq!(
            run(
                who,
                sqlx::query("UPDATE core.app_auth_codes SET used_at = now()")
            )
            .await
            .unwrap(),
            0
        );
        assert_eq!(
            run(who, sqlx::query("DELETE FROM core.app_auth_codes"))
                .await
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn invites_stay_used_and_revoked_and_only_the_admin_manages_them() {
    let db = TestDb::new().await;
    let walid = db.admin("Walid").await;
    let sam = db.user("Sam").await;
    let kim = db.user("Kim").await;
    let mut tx = db.system().begin().await.unwrap();
    let invite = invites::create(
        &mut tx,
        "https://thuis.example",
        SYSTEM_USER_ID,
        &Invitee::Existing { user_id: sam.id },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    // Sam sees his own invite row, Kim does not; neither may change it.
    let as_sam = db.scoped(sam.id, false);
    let as_kim = db.scoped(kim.id, false);
    assert_eq!(count(&as_sam, "core.invites").await, 1);
    assert_eq!(count(&as_kim, "core.invites").await, 0);
    for who in [&as_sam, &as_kim] {
        assert_eq!(
            run(
                who,
                sqlx::query("UPDATE core.invites SET expires_at = now() + interval '1 year'")
            )
            .await
            .unwrap(),
            0
        );
    }

    // Used stays used, revoked stays revoked, the code never changes, even
    // for the kernel.
    let system = db.system();
    run_system(
        &system,
        sqlx::query("UPDATE core.invites SET used_at = now() WHERE id = $1").bind(invite.id),
    )
    .await
    .unwrap();
    denied(
        run_system(
            &system,
            sqlx::query("UPDATE core.invites SET used_at = NULL WHERE id = $1").bind(invite.id),
        )
        .await,
    );
    denied(
        run_system(
            &system,
            sqlx::query("UPDATE core.invites SET code_hash = sha256('x') WHERE id = $1")
                .bind(invite.id),
        )
        .await,
    );
    denied(
        run_system(
            &system,
            sqlx::query("UPDATE core.invites SET user_id = $2 WHERE id = $1")
                .bind(invite.id)
                .bind(kim.id),
        )
        .await,
    );

    let mut tx = db.system().begin().await.unwrap();
    let open = invites::create(
        &mut tx,
        "https://thuis.example",
        SYSTEM_USER_ID,
        &Invitee::Existing { user_id: kim.id },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    // The admin revokes (through RLS), once.
    let as_admin = db.scoped(walid.id, true);
    let mut tx = as_admin.begin().await.unwrap();
    invites::revoke(&mut tx, open.id, walid.id).await.unwrap();
    tx.commit().await.unwrap();
    denied(
        run(
            &as_admin,
            sqlx::query("UPDATE core.invites SET revoked_at = NULL WHERE id = $1").bind(open.id),
        )
        .await,
    );
    let mut tx = as_admin.begin().await.unwrap();
    assert!(invites::revoke(&mut tx, open.id, walid.id).await.is_err());
}

#[tokio::test]
async fn people_end_their_sessions_but_never_stretch_them() {
    let db = TestDb::new().await;
    let sam = db.user("Sam").await;
    let walid = db.admin("Walid").await;
    let mut tx = db.system().begin().await.unwrap();
    let created = session::create_with_lifetime(
        &mut tx,
        &NewSession {
            user_id: sam.id,
            kind: SessionKind::Web,
            device_name: None,
            platform: Some("web"),
            expires_at: None,
            scopes: &[],
        },
        Lifetime::web(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let id = created.id;
    let as_sam = db.scoped(sam.id, false);
    let as_admin = db.scoped(walid.id, true);

    for (who, column) in [
        (&as_sam, "idle_timeout_seconds = 999999"),
        (&as_sam, "max_expires_at = now() + interval '10 years'"),
        (&as_sam, "expires_at = now() + interval '10 years'"),
        (&as_admin, "max_expires_at = NULL"),
        (&as_admin, "idle_timeout_seconds = NULL"),
    ] {
        denied(
            run(
                who,
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "UPDATE core.sessions SET {column} WHERE id = $1"
                )))
                .bind(id),
            )
            .await,
        );
    }
    // Renaming and signing out are theirs.
    assert_eq!(
        run(
            &as_sam,
            sqlx::query("UPDATE core.sessions SET device_name = 'Laptop' WHERE id = $1").bind(id)
        )
        .await
        .unwrap(),
        1
    );
    let mut tx = as_sam.begin().await.unwrap();
    assert_eq!(
        session::revoke(&mut tx, sam.id, id).await.unwrap(),
        session::Revoked::Now { user_id: sam.id }
    );
    tx.commit().await.unwrap();
    // The audit row is Sam's own (members may write but not read it).
    let mut tx = db.system().begin().await.unwrap();
    let (actor, via_admin): (Option<Uuid>, bool) = sqlx::query_as(
        "SELECT actor_id, via_admin FROM core.audit_log WHERE action = 'identity.session.revoked'",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!((actor, via_admin), (Some(sam.id), false));
    // Revoked stays revoked.
    denied(
        run(
            &as_admin,
            sqlx::query("UPDATE core.sessions SET revoked_at = NULL WHERE id = $1").bind(id),
        )
        .await,
    );
}

#[tokio::test]
async fn web_sessions_slide_but_stop_at_their_absolute_end() {
    let db = TestDb::new().await;
    let sam = db.user("Sam").await;
    let mut tx = db.system().begin().await.unwrap();
    let created = session::create_with_lifetime(
        &mut tx,
        &NewSession {
            user_id: sam.id,
            kind: SessionKind::Web,
            device_name: None,
            platform: None,
            expires_at: None,
            scopes: &[],
        },
        Lifetime::web(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let id = created.id;
    let first_end = created.expires_at.unwrap();

    // Near the absolute end, a use extends only up to it.
    run_system(
        &db.system(),
        sqlx::query(
            "UPDATE core.sessions SET max_expires_at = now() + interval '1 hour', \
             last_seen_at = now() - interval '2 minutes' WHERE id = $1",
        )
        .bind(id),
    )
    .await
    .unwrap();
    let actor = session::authenticate(&db.system(), created.token.expose())
        .await
        .unwrap();
    assert!(actor.is_some());
    let mut tx = db.system().begin().await.unwrap();
    let (expires, max): (chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as("SELECT expires_at, max_expires_at FROM core.sessions WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(expires, max);
    assert!(expires < first_end);

    // Past it, the session is over.
    run_system(
        &db.system(),
        sqlx::query(
            "UPDATE core.sessions SET expires_at = now() - interval '1 second' WHERE id = $1",
        )
        .bind(id),
    )
    .await
    .unwrap();
    assert!(
        session::authenticate(&db.system(), created.token.expose())
            .await
            .unwrap()
            .is_none()
    );
}
