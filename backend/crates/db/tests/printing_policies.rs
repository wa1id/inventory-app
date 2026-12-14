//! The printing tables' policies and guard trigger, as `thuis_app` with the
//! session context the application uses (migration 1500).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::Utc;
use sqlx::Postgres;
use sqlx::postgres::PgArguments;
use sqlx::query::Query;
use thuis_db::{ScopedDb, SystemDb};
use thuis_kernel::SpaceRole;
use thuis_testkit::TestDb;
use thuis_testkit::areas::printing::TEST_ZPL;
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

fn code(err: &sqlx::Error) -> String {
    match err {
        sqlx::Error::Database(e) => e.code().unwrap_or_default().into_owned(),
        other => format!("{other}"),
    }
}

#[track_caller]
fn fails_with(result: Result<u64, sqlx::Error>, expected: &str) {
    match result {
        Err(err) => assert_eq!(code(&err), expected, "{err}"),
        Ok(n) => panic!("expected SQLSTATE {expected}, got {n} rows"),
    }
}

/// A fresh job as people insert it (`extra` adds a column and its value).
fn job(space: Uuid, printer: Uuid, extra: Option<(&str, &str)>) -> Q {
    let (col, val) = extra.map_or((String::new(), String::new()), |(c, v)| {
        (format!(", {c}"), format!(", {v}"))
    });
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO printing.print_jobs \
             (space_id, printer_id, source_type, payload, idempotency_key, request_sha256{col}) \
         VALUES ($1, $2, 'test', $3, $4, $5{val})"
    )))
    .bind(space)
    .bind(printer)
    .bind(TEST_ZPL.as_bytes())
    .bind(Uuid::now_v7().to_string())
    .bind(&[1u8; 32][..])
}

struct World {
    db: TestDb,
    alice: Uuid,
    bob: Uuid,
    viewer: Uuid,
    home: Uuid,
    printer: Uuid,
    agent_session: Uuid,
}

async fn world() -> World {
    let db = TestDb::new().await;
    let walid = db.admin("Walid").await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let viewer = db.user("Vera").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, alice.id, SpaceRole::Editor, None).await;
    db.add_member(home, viewer.id, SpaceRole::Viewer, None)
        .await;
    let agent = db.agent_session(walid.id, &["printing.agent"]).await;
    let printer = db.printer("Zebra", &agent).await;
    let agent_session = db.session_id_of(&agent).await;
    World {
        db,
        alice: alice.id,
        bob: bob.id,
        viewer: viewer.id,
        home,
        printer,
        agent_session,
    }
}

#[tokio::test]
async fn people_create_only_fresh_jobs_in_spaces_they_may_write() {
    let w = world().await;
    let as_alice = w.db.scoped(w.alice, false);
    assert_eq!(
        run(&as_alice, job(w.home, w.printer, None)).await.unwrap(),
        1
    );

    // Not as a viewer, not in a space they are not in.
    fails_with(
        run(&w.db.scoped(w.viewer, false), job(w.home, w.printer, None)).await,
        "42501",
    );
    fails_with(
        run(&w.db.scoped(w.bob, false), job(w.home, w.printer, None)).await,
        "42501",
    );

    // Not already sent, claimed, failed or finished, and not without a label.
    for extra in [
        ("status", "'sent'"),
        ("status", "'printed'"),
        ("error", "'x'"),
        ("sent_at", "now()"),
        ("finished_at", "now()"),
    ] {
        fails_with(
            run(&as_alice, job(w.home, w.printer, Some(extra))).await,
            "42501",
        );
    }
    let claimed = format!("'{}'", w.agent_session);
    fails_with(
        run(
            &as_alice,
            job(w.home, w.printer, Some(("claimed_session_id", &claimed))),
        )
        .await,
        "42501",
    );

    // Never as someone else: created_by is stamped.
    run(
        &as_alice,
        job(
            w.home,
            w.printer,
            Some(("created_by", &format!("'{}'", w.bob))),
        ),
    )
    .await
    .unwrap();
    let authors: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT created_by FROM printing.print_jobs")
            .fetch_all(w.db.superuser())
            .await
            .unwrap();
    assert_eq!(authors, [w.alice]);

    // A job lives two minutes at most; a label is at most 1 MB.
    fails_with(
        run(
            &as_alice,
            job(
                w.home,
                w.printer,
                Some(("expires_at", "now() + interval '10 minutes'")),
            ),
        )
        .await,
        "23514",
    );
    let big = sqlx::query(
        "INSERT INTO printing.print_jobs \
             (space_id, printer_id, source_type, payload, idempotency_key, request_sha256) \
         VALUES ($1, $2, 'test', $3, 'big', $4)",
    )
    .bind(w.home)
    .bind(w.printer)
    .bind(vec![b' '; 1024 * 1024 + 1])
    .bind(&[1u8; 32][..]);
    fails_with(run(&as_alice, big).await, "23514");

    // Kernel code without a person creates no jobs.
    fails_with(
        run_system(&w.db.system(), job(w.home, w.printer, None)).await,
        "42501",
    );
}

#[tokio::test]
async fn people_cancel_and_the_agent_reports_nothing_else() {
    let w = world().await;
    let as_alice = w.db.scoped(w.alice, false);
    let id =
        w.db.print_job_created_at(w.home, w.printer, w.alice, Utc::now())
            .await;
    let update = |set: &str| {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE printing.print_jobs SET {set} WHERE id = $1"
        )))
        .bind(id)
    };

    // People: no sending, printing, reporting, re-pointing or label edits.
    for set in [
        "status = 'sent'",
        "status = 'printed'",
        "status = 'expired'",
        "error = 'x'",
        "sent_at = now()",
        "payload = 'X'::bytea",
        "copies = 2",
        "space_id = space_id",
        "expires_at = expires_at + interval '1 hour'",
    ] {
        let result = run(&as_alice, update(set)).await;
        if set == "space_id = space_id" {
            // Writing back the same value is fine.
            assert_eq!(result.unwrap(), 1);
        } else {
            fails_with(result, "42501");
        }
    }
    // A viewer (who can read it) and an outsider change nothing.
    for person in [w.viewer, w.bob] {
        assert_eq!(
            run(&w.db.scoped(person, false), update("status = 'cancelled'"))
                .await
                .unwrap(),
            0
        );
    }
    // No one deletes jobs.
    fails_with(
        run(
            &w.db.scoped(w.alice, true),
            sqlx::query("DELETE FROM printing.print_jobs"),
        )
        .await,
        "42501",
    );

    // The agent (system) sends and reports, but cannot cancel or rewind.
    let system = w.db.system();
    fails_with(
        run_system(&system, update("status = 'cancelled'")).await,
        "42501",
    );
    let sent = format!(
        "status = 'sent', sent_at = now(), claimed_session_id = '{}'",
        w.agent_session
    );
    assert_eq!(run_system(&system, update(&sent)).await.unwrap(), 1);
    fails_with(
        run_system(&system, update("status = 'queued'")).await,
        "42501",
    );
    assert_eq!(
        run_system(&system, update("status = 'printed', finished_at = now()"))
            .await
            .unwrap(),
        1
    );
    fails_with(
        run_system(&system, update("status = 'failed'")).await,
        "42501",
    );
    fails_with(
        run_system(&system, update("created_by = NULL")).await,
        "42501",
    );
    // Clearing the label of a finished job is the one payload change.
    assert_eq!(
        run_system(&system, update("payload = NULL")).await.unwrap(),
        1
    );
    fails_with(
        run_system(&system, update("payload = 'X'::bytea")).await,
        "42501",
    );

    // And people cannot cancel what is already printed.
    fails_with(
        run(&as_alice, update("status = 'cancelled'")).await,
        "42501",
    );
}

#[tokio::test]
async fn a_queued_job_cannot_lose_its_label() {
    let w = world().await;
    let id =
        w.db.print_job_created_at(w.home, w.printer, w.alice, Utc::now())
            .await;
    fails_with(
        run_system(
            &w.db.system(),
            sqlx::query("UPDATE printing.print_jobs SET payload = NULL WHERE id = $1").bind(id),
        )
        .await,
        "23514",
    );
}

#[tokio::test]
async fn everyone_signed_in_reads_printers_and_only_kernel_code_changes_them() {
    let w = world().await;
    let as_bob = w.db.scoped(w.bob, false);
    let mut tx = as_bob.begin().await.unwrap();
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM printing.printers")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(names, ["Zebra"]);
    drop(tx);
    fails_with(
        run(
            &as_bob,
            sqlx::query("INSERT INTO printing.printers (name, queue) VALUES ('Mine', 'q')"),
        )
        .await,
        "42501",
    );
    assert_eq!(
        run(
            &as_bob,
            sqlx::query("UPDATE printing.printers SET queue_state = 'idle'")
        )
        .await
        .unwrap(),
        0
    );
    fails_with(
        run(&as_bob, sqlx::query("DELETE FROM printing.printers")).await,
        "42501",
    );

    // Bad names and queues are refused by the table too.
    for (name, queue) in [
        ("", "q"),
        ("Zebra\n", "q"),
        ("Ok", "bad queue"),
        ("Ok", "a/b"),
    ] {
        fails_with(
            run_system(
                &w.db.system(),
                sqlx::query("INSERT INTO printing.printers (name, queue) VALUES ($1, $2)")
                    .bind(name)
                    .bind(queue),
            )
            .await,
            "23514",
        );
    }
}
