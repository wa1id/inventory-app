//! Printing end to end through the router: people's routes, the agent's
//! routes, idempotency, expiry, the claim race, the agent stream, and who may
//! do what. Everything runs as `thuis_app` (row-level security applies).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Cursor;
use std::time::Duration;

use axum::body::Body;
use chrono::Utc;
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use thuis_kernel::SpaceRole;
use thuis_kernel::printing::{self, QueueState};
use thuis_testkit::areas::printing::SseReader;
use thuis_testkit::{TestApp, TestResponse, TestUser};
use uuid::Uuid;

struct Household {
    app: TestApp,
    admin: TestUser,
    alice: TestUser,
    bob: TestUser,
    home: Uuid,
    /// The print agent's bearer token (an agent session of the admin).
    agent: String,
    printer: Uuid,
    admin_token: String,
    alice_token: String,
    bob_token: String,
}

/// Walid (admin), Alice (editor in Home, printing.print), Bob
/// (printing.print, not in Home), and a print agent serving "Zebra".
async fn household() -> Household {
    let app = TestApp::new().await;
    let admin = app.db.admin("Walid").await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, admin.id, SpaceRole::Owner, None)
        .await;
    app.db
        .add_member(home, alice.id, SpaceRole::Editor, None)
        .await;
    app.db.grant_permission(alice.id, printing::PRINT).await;
    app.db.grant_permission(bob.id, printing::PRINT).await;
    let agent = app.db.agent_session(admin.id, &[printing::AGENT]).await;
    let printer = app.db.printer("Zebra", &agent).await;
    let admin_token = app.db.session(admin.id).await;
    let alice_token = app.db.session(alice.id).await;
    let bob_token = app.db.session(bob.id).await;
    Household {
        app,
        admin,
        alice,
        bob,
        home,
        agent,
        printer,
        admin_token,
        alice_token,
        bob_token,
    }
}

async fn create(app: &TestApp, token: &str, key: Option<&str>, body: &Value) -> TestResponse {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/printing/jobs")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(key) = key {
        request = request.header("idempotency-key", key);
    }
    app.request(request.body(Body::from(body.to_string())).unwrap())
        .await
}

fn test_label(space: Uuid) -> Value {
    json!({ "space_id": space, "source": { "type": "test" } })
}

async fn post(app: &TestApp, path: &str, token: &str, body: Option<&Value>) -> TestResponse {
    app.send(Method::POST, path, Some(token), body).await
}

fn claim_path(job: Uuid) -> String {
    format!("/api/v1/printing/agent/jobs/{job}/claim")
}

fn result_path(job: Uuid) -> String {
    format!("/api/v1/printing/agent/jobs/{job}/result")
}

fn job_id(response: &TestResponse) -> Uuid {
    response.value()["id"].as_str().unwrap().parse().unwrap()
}

#[track_caller]
fn assert_code(response: &TestResponse, status: StatusCode, code: &str) {
    assert_eq!(response.status, status, "{}", response.text());
    assert_eq!(response.value()["code"], code, "{}", response.text());
}

#[tokio::test]
async fn a_test_label_goes_from_the_app_to_the_agent_and_back() {
    let h = household().await;
    let app = &h.app;

    let status = app.get_as("/api/v1/printing/status", &h.alice_token).await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.text());
    assert_eq!(status.value()["ready"], true);
    assert_eq!(status.value()["state"], "ready");
    assert_eq!(status.value()["printer"]["name"], "Zebra");

    let created = create(app, &h.alice_token, Some("tap-1"), &test_label(h.home)).await;
    assert_eq!(created.status, StatusCode::ACCEPTED, "{}", created.text());
    let job = created.value();
    let id = job_id(&created);
    assert_eq!(job["status"], "queued");
    assert_eq!(job["space_id"], h.home.to_string());
    assert_eq!(job["printer_id"], h.printer.to_string());
    assert_eq!(job["source_type"], "test");
    assert_eq!(job["copies"], 1);
    assert_eq!(job["created_by"], h.alice.id.to_string());
    assert!(job.get("payload").is_none() && job.get("zpl").is_none());
    assert_eq!(
        created.header("location"),
        Some(format!("/api/v1/printing/jobs/{id}").as_str())
    );
    assert!(created.header("idempotent-replayed").is_none());

    let read = app
        .get_as(&format!("/api/v1/printing/jobs/{id}"), &h.alice_token)
        .await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.header("etag"), Some("\"1\""));

    // The agent claims it and gets the label (Alice's language: Dutch).
    let claimed = post(app, &claim_path(id), &h.agent, None).await;
    assert_eq!(claimed.status, StatusCode::OK, "{}", claimed.text());
    let zpl = claimed.value()["zpl"].as_str().unwrap().to_owned();
    assert!(zpl.starts_with("^XA\n^MTD\n^PW812\n^LL1218\n"));
    assert!(zpl.contains("^FDTestetiket^FS") && zpl.ends_with("^PQ1\n^XZ\n"));
    let sent = app
        .get_as(&format!("/api/v1/printing/jobs/{id}"), &h.alice_token)
        .await
        .value();
    assert_eq!(sent["status"], "sent");
    assert!(sent["sent_at"].is_string());

    let reported = post(
        app,
        &result_path(id),
        &h.agent,
        Some(&json!({ "status": "printed" })),
    )
    .await;
    assert_eq!(
        reported.status,
        StatusCode::NO_CONTENT,
        "{}",
        reported.text()
    );
    let done = app
        .get_as(&format!("/api/v1/printing/jobs/{id}"), &h.alice_token)
        .await
        .value();
    assert_eq!(done["status"], "printed");
    assert!(done["finished_at"].is_string());
    // Reporting again is fine; a different result is not.
    let again = post(
        app,
        &result_path(id),
        &h.agent,
        Some(&json!({ "status": "printed" })),
    )
    .await;
    assert_eq!(again.status, StatusCode::NO_CONTENT);
    let other = post(
        app,
        &result_path(id),
        &h.agent,
        Some(&json!({ "status": "failed" })),
    )
    .await;
    assert_code(&other, StatusCode::CONFLICT, "conflict");

    // Alice is told, the change was announced at every step, and audited.
    let db = app.db.superuser();
    let notified: Vec<(Uuid, String, Value)> = sqlx::query_as(
        "SELECT user_id, kind, data FROM core.notifications WHERE kind LIKE 'printing.%'",
    )
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(notified.len(), 1);
    assert_eq!(notified[0].0, h.alice.id);
    assert_eq!(notified[0].1, "printing.job_printed");
    assert_eq!(notified[0].2["job_id"], id.to_string());
    let statuses: Vec<String> = sqlx::query_scalar(
        "SELECT payload->>'status' FROM core.events \
         WHERE type = 'printing.job_updated' AND entity_id = $1 AND space_id = $2 ORDER BY id",
    )
    .bind(id)
    .bind(h.home)
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(statuses, ["queued", "sent", "printed"]);
    let audited: Vec<(String, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT action, actor_id, via_admin FROM core.audit_log WHERE entity_id = $1",
    )
    .bind(id)
    .fetch_all(db)
    .await
    .unwrap();
    assert_eq!(
        audited,
        [("printing.job_created".to_owned(), Some(h.alice.id), false)]
    );
}

#[tokio::test]
async fn the_same_key_from_the_same_person_is_the_same_job() {
    let h = household().await;
    let app = &h.app;
    let first = create(app, &h.alice_token, Some("tap-42"), &test_label(h.home)).await;
    assert_eq!(first.status, StatusCode::ACCEPTED);
    let again = create(app, &h.alice_token, Some("tap-42"), &test_label(h.home)).await;
    assert_eq!(again.status, StatusCode::ACCEPTED, "{}", again.text());
    assert_eq!(job_id(&first), job_id(&again));
    assert_eq!(again.header("idempotent-replayed"), Some("true"));

    // The same key for a different print is refused, not answered with the
    // wrong job.
    let different = create(
        app,
        &h.alice_token,
        Some("tap-42"),
        &json!({ "space_id": h.home, "source": { "type": "test" }, "copies": 2 }),
    )
    .await;
    assert_code(&different, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(different.value()["reason"], "printing.key_reused");

    // The same key from someone else is their own, new job (and reveals
    // nothing about Alice's).
    let admins = create(app, &h.admin_token, Some("tap-42"), &test_label(h.home)).await;
    assert_eq!(admins.status, StatusCode::ACCEPTED, "{}", admins.text());
    assert_ne!(job_id(&admins), job_id(&first));
    assert!(admins.header("idempotent-replayed").is_none());
    let bobs = create(
        app,
        &h.bob_token,
        Some("tap-42"),
        &test_label(h.bob.personal_space),
    )
    .await;
    assert_eq!(bobs.status, StatusCode::ACCEPTED, "{}", bobs.text());
    assert_ne!(job_id(&bobs), job_id(&first));

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM printing.print_jobs")
        .fetch_one(app.db.superuser())
        .await
        .unwrap();
    assert_eq!(count, 3);

    // No key, or an unusable one: 422.
    let missing = create(app, &h.alice_token, None, &test_label(h.home)).await;
    assert_code(&missing, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let long = create(
        app,
        &h.alice_token,
        Some(&"k".repeat(201)),
        &test_label(h.home),
    )
    .await;
    assert_code(&long, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
}

#[tokio::test]
async fn concurrent_requests_with_one_key_make_one_job() {
    let h = household().await;
    let app = &h.app;
    let body = test_label(h.home);
    let (a, b, c) = tokio::join!(
        create(app, &h.alice_token, Some("double-tap"), &body),
        create(app, &h.alice_token, Some("double-tap"), &body),
        create(app, &h.alice_token, Some("double-tap"), &body),
    );
    for r in [&a, &b, &c] {
        assert_eq!(r.status, StatusCode::ACCEPTED, "{}", r.text());
    }
    assert!(job_id(&a) == job_id(&b) && job_id(&b) == job_id(&c));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM printing.print_jobs")
        .fetch_one(app.db.superuser())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn a_job_older_than_two_minutes_is_never_sent() {
    let h = household().await;
    let app = &h.app;
    let old = app
        .db
        .print_job_created_at(
            h.home,
            h.printer,
            h.alice.id,
            Utc::now() - chrono::Duration::seconds(121),
        )
        .await;
    let fresh = app
        .db
        .print_job_created_at(h.home, h.printer, h.alice.id, Utc::now())
        .await;

    // Read as expired at once, refused on claim, never offered.
    let read = app
        .get_as(&format!("/api/v1/printing/jobs/{old}"), &h.alice_token)
        .await
        .value();
    assert_eq!(read["status"], "expired");
    let claim = post(app, &claim_path(old), &h.agent, None).await;
    assert_code(&claim, StatusCode::CONFLICT, "conflict");
    assert!(
        claim.value()["detail"]
            .as_str()
            .unwrap()
            .contains("expired")
    );
    assert_eq!(app.db.print_job_status(old).await, "queued");

    let mut stream = SseReader::new(app.request_stream(stream_request(&h.agent)).await);
    assert_eq!(
        stream
            .next_event(Duration::from_secs(5))
            .await
            .unwrap()
            .event,
        "hello"
    );
    let offered = stream.next_event(Duration::from_secs(5)).await.unwrap();
    assert_eq!(offered.event, "job");
    assert_eq!(offered.id, Some(fresh.to_string()));

    // Even the database refuses to send it, whoever asks.
    let mut tx = app.db.system().begin().await.unwrap();
    let refused = sqlx::query(
        "UPDATE printing.print_jobs SET status = 'sent', sent_at = now() WHERE id = $1",
    )
    .bind(old)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert_eq!(
        refused.as_database_error().unwrap().code().as_deref(),
        Some("23514")
    );
    drop(tx);

    // The sweep makes it final, announces it and tells Alice.
    let swept = printing::sweep(&app.db.system()).await.unwrap();
    assert_eq!(swept.expired, 1);
    assert_eq!(app.db.print_job_status(old).await, "expired");
    let kinds: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT user_id, kind FROM core.notifications WHERE data->>'job_id' = $1")
            .bind(old.to_string())
            .fetch_all(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(kinds, [(h.alice.id, "printing.job_expired".to_owned())]);
    let claim = post(app, &claim_path(old), &h.agent, None).await;
    assert_code(&claim, StatusCode::CONFLICT, "conflict");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_concurrent_claims_exactly_one_wins() {
    let h = household().await;
    let app = &h.app;
    for round in 0..5 {
        let created = create(
            app,
            &h.alice_token,
            Some(&format!("race-{round}")),
            &test_label(h.home),
        )
        .await;
        let id = job_id(&created);
        let path = claim_path(id);
        let (a, b) = tokio::join!(
            post(app, &path, &h.agent, None),
            post(app, &path, &h.agent, None)
        );
        let mut statuses = [a.status, b.status];
        statuses.sort();
        assert_eq!(
            statuses,
            [StatusCode::OK, StatusCode::CONFLICT],
            "{} / {}",
            a.text(),
            b.text()
        );
        assert_eq!(app.db.print_job_status(id).await, "sent");
    }

    // A second agent (another computer) does not serve this printer.
    let other_agent = app.db.agent_session(h.admin.id, &[printing::AGENT]).await;
    let created = create(app, &h.alice_token, Some("other"), &test_label(h.home)).await;
    let id = job_id(&created);
    let foreign = post(app, &claim_path(id), &other_agent, None).await;
    assert_code(&foreign, StatusCode::FORBIDDEN, "forbidden");
    // It cannot report on the first agent's jobs either.
    assert_eq!(
        post(app, &claim_path(id), &h.agent, None).await.status,
        StatusCode::OK
    );
    let report = post(
        app,
        &result_path(id),
        &other_agent,
        Some(&json!({"status": "printed"})),
    )
    .await;
    assert_code(&report, StatusCode::FORBIDDEN, "forbidden");

    // When it registers the printer, it takes it over.
    app.db.printer("Zebra", &other_agent).await;
    let next = create(app, &h.alice_token, Some("after"), &test_label(h.home)).await;
    let id = job_id(&next);
    assert_code(
        &post(app, &claim_path(id), &h.agent, None).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    assert_eq!(
        post(app, &claim_path(id), &other_agent, None).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn people_and_agents_stay_on_their_own_routes() {
    let h = household().await;
    let app = &h.app;
    let created = create(app, &h.alice_token, Some("k"), &test_label(h.home)).await;
    let id = job_id(&created);

    // A person's token (even the admin's) on agent routes: 403.
    for token in [&h.alice_token, &h.admin_token] {
        let stream = app.get_as("/api/v1/printing/agent/stream", token).await;
        assert_code(&stream, StatusCode::FORBIDDEN, "forbidden");
        assert_code(
            &post(app, &claim_path(id), token, None).await,
            StatusCode::FORBIDDEN,
            "forbidden",
        );
        let result = post(
            app,
            &result_path(id),
            token,
            Some(&json!({"status": "printed"})),
        )
        .await;
        assert_code(&result, StatusCode::FORBIDDEN, "forbidden");
        let beat = post(
            app,
            "/api/v1/printing/agent/heartbeat",
            token,
            Some(&json!({"printer": {"name": "Zebra", "queue": "ZTC-GK420d"}, "queue_state": "idle"})),
        )
        .await;
        assert_code(&beat, StatusCode::FORBIDDEN, "forbidden");
    }

    // An agent token on people's routes: 403.
    assert_code(
        &create(app, &h.agent, Some("agent"), &test_label(h.home)).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    for path in [
        format!("/api/v1/printing/jobs/{id}"),
        "/api/v1/printing/status".to_owned(),
    ] {
        assert_code(
            &app.get_as(&path, &h.agent).await,
            StatusCode::FORBIDDEN,
            "forbidden",
        );
    }
    assert_code(
        &post(
            app,
            &format!("/api/v1/printing/jobs/{id}/cancel"),
            &h.agent,
            None,
        )
        .await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );

    // An agent without printing.agent (the backup container): 403.
    let backup = app
        .db
        .agent_session(h.admin.id, &["system.backup_report"])
        .await;
    assert_code(
        &app.get_as("/api/v1/printing/agent/stream", &backup).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    assert_code(
        &post(app, &claim_path(id), &backup, None).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );

    // No credential: 401 everywhere.
    for (method, path) in [
        (Method::POST, "/api/v1/printing/jobs".to_owned()),
        (Method::GET, format!("/api/v1/printing/jobs/{id}")),
        (Method::POST, format!("/api/v1/printing/jobs/{id}/cancel")),
        (Method::GET, "/api/v1/printing/status".to_owned()),
        (Method::POST, "/api/v1/printing/agent/heartbeat".to_owned()),
        (Method::GET, "/api/v1/printing/agent/stream".to_owned()),
        (Method::POST, claim_path(id)),
        (Method::POST, result_path(id)),
    ] {
        let response = app.send(method, &path, None, None::<&()>).await;
        assert_code(&response, StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    assert_eq!(app.db.print_job_status(id).await, "queued");
}

#[tokio::test]
async fn jobs_in_other_spaces_stay_out_of_reach() {
    let h = household().await;
    let app = &h.app;
    let created = create(app, &h.alice_token, Some("k"), &test_label(h.home)).await;
    let id = job_id(&created);
    let mine = create(
        app,
        &h.alice_token,
        Some("k2"),
        &test_label(h.alice.personal_space),
    )
    .await;
    assert_eq!(mine.status, StatusCode::ACCEPTED);
    let personal = job_id(&mine);

    // Bob has printing.print but is not in Home or Alice's space.
    for job in [id, personal] {
        let read = app
            .get_as(&format!("/api/v1/printing/jobs/{job}"), &h.bob_token)
            .await;
        assert_code(&read, StatusCode::NOT_FOUND, "not_found");
        let cancel = post(
            app,
            &format!("/api/v1/printing/jobs/{job}/cancel"),
            &h.bob_token,
            None,
        )
        .await;
        assert_code(&cancel, StatusCode::NOT_FOUND, "not_found");
    }
    // Nor can he print into them; a made-up space reads the same. He is
    // refused before anything is rendered: an image that would not even
    // decode gets the same answer, not "invalid".
    for space in [h.home, h.alice.personal_space, Uuid::now_v7()] {
        let response = create(
            app,
            &h.bob_token,
            Some(&format!("b-{space}")),
            &test_label(space),
        )
        .await;
        assert_code(&response, StatusCode::FORBIDDEN, "forbidden");
        let image = create(
            app,
            &h.bob_token,
            Some(&format!("i-{space}")),
            &json!({ "space_id": space, "source": { "type": "image", "content_base64": "iVBORw0KGgo=" } }),
        )
        .await;
        assert_code(&image, StatusCode::FORBIDDEN, "forbidden");
    }
    // Row-level security agrees, with no WHERE clause at all.
    let mut tx = app.db.scoped(h.bob.id, false).begin().await.unwrap();
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM printing.print_jobs")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let changed = sqlx::query("UPDATE printing.print_jobs SET status = 'cancelled'")
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!((seen, changed), (0, 0));
    drop(tx);

    // The admin sees everything; an admin-only space check still knows
    // missing spaces.
    let admin_read = app
        .get_as(&format!("/api/v1/printing/jobs/{personal}"), &h.admin_token)
        .await;
    assert_eq!(admin_read.status, StatusCode::OK);
    let nowhere = create(
        app,
        &h.admin_token,
        Some("nowhere"),
        &test_label(Uuid::now_v7()),
    )
    .await;
    assert_code(&nowhere, StatusCode::NOT_FOUND, "not_found");
    let via_admin = create(
        app,
        &h.admin_token,
        Some("for-bob"),
        &test_label(h.bob.personal_space),
    )
    .await;
    assert_eq!(via_admin.status, StatusCode::ACCEPTED);
    let flagged: bool =
        sqlx::query_scalar("SELECT via_admin FROM core.audit_log WHERE entity_id = $1")
            .bind(job_id(&via_admin))
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert!(flagged);
}

#[tokio::test]
async fn printing_needs_the_permission_and_an_editor_role() {
    let h = household().await;
    let app = &h.app;
    let carol = app.db.user("Carol").await;
    let carol_token = app.db.session(carol.id).await;
    app.db
        .add_member(h.home, carol.id, SpaceRole::Editor, None)
        .await;

    // No printing.print: 403 on every people's route.
    let response = create(app, &carol_token, Some("c"), &test_label(h.home)).await;
    assert_code(&response, StatusCode::FORBIDDEN, "forbidden");
    assert!(
        response.value()["detail"]
            .as_str()
            .unwrap()
            .contains("printing.print")
    );
    assert_code(
        &app.get_as("/api/v1/printing/status", &carol_token).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );

    // printing.print as a viewer: may read, may not print or cancel.
    app.db.grant_permission(carol.id, printing::PRINT).await;
    app.db
        .add_member(h.home, carol.id, SpaceRole::Viewer, None)
        .await;
    let viewer = create(app, &carol_token, Some("c"), &test_label(h.home)).await;
    assert_code(&viewer, StatusCode::FORBIDDEN, "forbidden");
    let alices = job_id(&create(app, &h.alice_token, Some("a"), &test_label(h.home)).await);
    let read = app
        .get_as(&format!("/api/v1/printing/jobs/{alices}"), &carol_token)
        .await;
    assert_eq!(read.status, StatusCode::OK);
    let cancel = post(
        app,
        &format!("/api/v1/printing/jobs/{alices}/cancel"),
        &carol_token,
        None,
    )
    .await;
    assert_code(&cancel, StatusCode::FORBIDDEN, "forbidden");

    // Raw printer commands: the admin only.
    let zpl = json!({ "space_id": h.home, "source": { "type": "zpl", "zpl": "^XA~JC^XZ" } });
    let member = create(app, &h.alice_token, Some("zpl"), &zpl).await;
    assert_code(&member, StatusCode::FORBIDDEN, "forbidden");
    let admin = create(app, &h.admin_token, Some("zpl"), &zpl).await;
    assert_eq!(admin.status, StatusCode::ACCEPTED, "{}", admin.text());
    let bad = json!({ "space_id": h.home, "source": { "type": "zpl", "zpl": "~JUF" } });
    assert_code(
        &create(app, &h.admin_token, Some("bad"), &bad).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
    );

    // Copies outside 1..=5 and unknown source types: 422.
    for body in [
        json!({ "space_id": h.home, "source": { "type": "test" }, "copies": 0 }),
        json!({ "space_id": h.home, "source": { "type": "test" }, "copies": 6 }),
        json!({ "space_id": h.home, "source": { "type": "pdf_crop" } }),
        json!({ "space_id": h.home, "source": { "type": "image", "content_base64": "@@@" } }),
    ] {
        let response = create(
            app,
            &h.alice_token,
            Some(&Uuid::now_v7().to_string()),
            &body,
        )
        .await;
        assert_code(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
}

#[tokio::test]
async fn an_image_becomes_an_exact_one_bit_label() {
    let h = household().await;
    let app = &h.app;
    // Half black, half white, 406 x 609: scaled 2x to the full label.
    let mut image = image::GrayImage::from_pixel(406, 609, image::Luma([255]));
    for y in 0..609 {
        for x in 0..203 {
            image.put_pixel(x, y, image::Luma([0]));
        }
    }
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma8(image)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    use base64::Engine;
    let body = json!({
        "space_id": h.home,
        "source": {
            "type": "image",
            "content_base64": base64::engine::general_purpose::STANDARD.encode(png.into_inner()),
        },
        "copies": 3,
    });
    let created = create(app, &h.alice_token, Some("img"), &body).await;
    assert_eq!(created.status, StatusCode::ACCEPTED, "{}", created.text());
    assert_eq!(created.value()["source_type"], "image");
    let claimed = post(app, &claim_path(job_id(&created)), &h.agent, None)
        .await
        .value();
    let zpl = claimed["zpl"].as_str().unwrap();
    let header = "^XA\n^MTD\n^PW812\n^LL1218\n^LH0,0\n^FO0,0^GFA,124236,124236,102,";
    assert!(zpl.starts_with(header));
    assert!(zpl.ends_with("^FS\n^PQ3\n^XZ\n"));
    let first_row = &zpl[header.len()..header.len() + 204];
    // 406 black dots = 50 full bytes and 6 bits (0xFC), then white.
    assert_eq!(&first_row[..100], "F".repeat(100));
    assert_eq!(&first_row[100..102], "FC");
    assert_eq!(&first_row[102..], "0".repeat(102));
    assert_eq!(claimed["copies"], 3);

    // Not an image at all: 422.
    let gif = json!({ "space_id": h.home, "source": { "type": "image", "content_base64": "R0lGODlhAQABAAAAACw=" } });
    assert_code(
        &create(app, &h.alice_token, Some("gif"), &gif).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid",
    );
}

#[tokio::test]
async fn cancelled_jobs_never_print() {
    let h = household().await;
    let app = &h.app;
    let id = job_id(&create(app, &h.alice_token, Some("c1"), &test_label(h.home)).await);
    let cancelled = post(
        app,
        &format!("/api/v1/printing/jobs/{id}/cancel"),
        &h.alice_token,
        None,
    )
    .await;
    assert_eq!(cancelled.status, StatusCode::OK, "{}", cancelled.text());
    assert_eq!(cancelled.value()["status"], "cancelled");
    assert_code(
        &post(app, &claim_path(id), &h.agent, None).await,
        StatusCode::CONFLICT,
        "conflict",
    );
    let twice = post(
        app,
        &format!("/api/v1/printing/jobs/{id}/cancel"),
        &h.alice_token,
        None,
    )
    .await;
    assert_code(&twice, StatusCode::CONFLICT, "conflict");
    // The apps say why in their own words.
    assert_eq!(twice.value()["reason"], "printing.not_cancellable");
    assert_eq!(twice.value()["params"]["status"], "cancelled");

    // Once the agent has it, it cannot be called back.
    let sent = job_id(&create(app, &h.alice_token, Some("c2"), &test_label(h.home)).await);
    assert_eq!(
        post(app, &claim_path(sent), &h.agent, None).await.status,
        StatusCode::OK
    );
    let late = post(
        app,
        &format!("/api/v1/printing/jobs/{sent}/cancel"),
        &h.alice_token,
        None,
    )
    .await;
    assert_code(&late, StatusCode::CONFLICT, "conflict");
    assert_eq!(late.value()["reason"], "printing.not_cancellable");
    assert_eq!(late.value()["params"]["status"], "sent");

    // Still queued but past its two minutes (the sweep has not marked it
    // yet): the refusal says expired, not that it went to the printer. (A
    // job the agent takes between the read and the UPDATE is read again,
    // so it says sent; that race is not reproducible here.)
    let stale = job_id(&create(app, &h.alice_token, Some("c3"), &test_label(h.home)).await);
    // The request guard keeps the times fixed; this connection skips it.
    let mut conn = app.db.superuser_connection().await;
    sqlx::query("SET session_replication_role = replica")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE printing.print_jobs SET created_at = created_at - interval '3 minutes', \
         expires_at = expires_at - interval '3 minutes' WHERE id = $1",
    )
    .bind(stale)
    .execute(&mut conn)
    .await
    .unwrap();
    drop(conn);
    let expired = post(
        app,
        &format!("/api/v1/printing/jobs/{stale}/cancel"),
        &h.alice_token,
        None,
    )
    .await;
    assert_code(&expired, StatusCode::CONFLICT, "conflict");
    assert_eq!(
        expired.value()["params"]["status"],
        "expired",
        "{}",
        expired.text()
    );

    // A failed print keeps the agent's reason, for the console.
    let failed = post(
        app,
        &result_path(sent),
        &h.agent,
        Some(&json!({"status": "failed", "error": "lp: printer not connected\n"})),
    )
    .await;
    assert_eq!(failed.status, StatusCode::NO_CONTENT);
    let job = app
        .get_as(&format!("/api/v1/printing/jobs/{sent}"), &h.alice_token)
        .await
        .value();
    assert_eq!(job["status"], "failed");
    assert_eq!(job["error"], "lp: printer not connected");
}

#[tokio::test]
async fn the_status_says_why_a_label_would_not_print() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Walid").await;
    let token = app.db.session(admin.id).await;
    let state = |v: Value| (v["ready"].clone(), v["state"].clone());

    let none = app.get_as("/api/v1/printing/status", &token).await.value();
    assert_eq!(state(none.clone()), (json!(false), json!("not_set_up")));
    assert!(none["printer"].is_null());
    let no_printer = create(&app, &token, Some("x"), &test_label(admin.personal_space)).await;
    assert_code(&no_printer, StatusCode::CONFLICT, "conflict");
    assert_eq!(no_printer.value()["reason"], "printing.no_printer");

    let agent = app.db.agent_session(admin.id, &[printing::AGENT]).await;
    let printer = app
        .db
        .printer_in_state("Zebra", &agent, QueueState::Offline)
        .await;
    let unplugged = app.get_as("/api/v1/printing/status", &token).await.value();
    assert_eq!(
        state(unplugged.clone()),
        (json!(false), json!("printer_off"))
    );
    assert_eq!(unplugged["printer"]["queue_state"], "offline");

    app.db.printer("Zebra", &agent).await;
    let ready = app.get_as("/api/v1/printing/status", &token).await.value();
    assert_eq!(state(ready), (json!(true), json!("ready")));

    app.db.printer_last_seen_ago(printer, 31).await;
    let off = app.get_as("/api/v1/printing/status", &token).await.value();
    assert_eq!(state(off), (json!(false), json!("computer_off")));
}

fn stream_request(token: &str) -> Request<Body> {
    Request::builder()
        .uri("/api/v1/printing/agent/stream")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::ACCEPT, "text/event-stream")
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn the_agent_stream_offers_waiting_and_new_jobs() {
    let h = household().await;
    let app = &h.app;
    let waiting = job_id(&create(app, &h.alice_token, Some("w"), &test_label(h.home)).await);

    let response = app.request_stream(stream_request(&h.agent)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/event-stream"
    );
    let mut stream = SseReader::new(response);
    let hello = stream.next_event(Duration::from_secs(5)).await.unwrap();
    assert_eq!(hello.event, "hello");
    assert_eq!(hello.json()["printer_ids"], json!([h.printer]));

    let first = stream.next_event(Duration::from_secs(5)).await.unwrap();
    assert_eq!(first.event, "job");
    assert_eq!(first.id, Some(waiting.to_string()));
    let data = first.json();
    assert_eq!(data["printer_id"], h.printer.to_string());
    assert!(data.get("zpl").is_none());

    // A new job arrives at once (well before the 5-second poll).
    let started = std::time::Instant::now();
    let new = job_id(&create(app, &h.alice_token, Some("n"), &test_label(h.home)).await);
    let next = stream.next_event(Duration::from_secs(4)).await.unwrap();
    assert_eq!(next.id, Some(new.to_string()));
    assert!(started.elapsed() < Duration::from_secs(4));

    // Revoking the agent's session ends the stream at the next poll.
    app.db.revoke_sessions(h.admin.id).await;
    assert!(stream.ends_within(Duration::from_secs(8)).await);
    let after = app.get_as("/api/v1/printing/agent/stream", &h.agent).await;
    assert_code(&after, StatusCode::UNAUTHORIZED, "unauthenticated");
}

#[tokio::test]
async fn heartbeats_register_the_printer_and_check_their_input() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Walid").await;
    let agent = app.db.agent_session(admin.id, &[printing::AGENT]).await;
    let beat = |name: &str, queue: &str, state: &str| {
        json!({
            "printer": { "name": name, "queue": queue, "model": "gk420d" },
            "queue_state": state,
            "detail": "Alerts: none",
        })
    };
    let first = post(
        &app,
        "/api/v1/printing/agent/heartbeat",
        &agent,
        Some(&beat("Zebra", "ZTC-GK420d", "idle")),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text());
    let printer = first.value()["printer_id"].as_str().unwrap().to_owned();
    assert!(first.value()["server_time"].is_string());
    let second = post(
        &app,
        "/api/v1/printing/agent/heartbeat",
        &agent,
        Some(&beat("Zebra", "ZTC-GK420d", "printing")),
    )
    .await;
    assert_eq!(second.value()["printer_id"], printer.as_str());
    let (state, session): (String, Uuid) =
        sqlx::query_as("SELECT queue_state, agent_session_id FROM printing.printers")
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(state, "printing");
    assert_eq!(session, app.db.session_id_of(&agent).await);

    for bad in [
        beat("", "ZTC-GK420d", "idle"),
        beat("Zebra", "bad queue; rm -rf", "idle"),
        beat("Zebra", "ZTC-GK420d", "on_fire"),
        json!({ "printer": { "name": "Zebra", "queue": "q", "model": "GK 420" }, "queue_state": "idle" }),
    ] {
        let response = post(&app, "/api/v1/printing/agent/heartbeat", &agent, Some(&bad)).await;
        assert_code(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
}

#[tokio::test]
async fn another_persons_agent_cannot_take_over_a_printer() {
    let h = household().await;
    let app = &h.app;
    let heartbeat = |name: &str| {
        json!({
            "printer": { "name": name, "queue": "ZTC-GK420d", "model": "gk420d" },
            "queue_state": "idle",
        })
    };
    let served_by = || async {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT agent_session_id FROM printing.printers WHERE name = 'Zebra'",
        )
        .fetch_one(app.db.superuser())
        .await
        .unwrap()
    };
    let admin_agent = app.db.session_id_of(&h.agent).await;

    // Bob may run a print agent, but Zebra is the admin's agent's printer:
    // registering it would send him every space's labels. Refused.
    app.db.grant_permission(h.bob.id, printing::AGENT).await;
    let bobs_agent = app.db.agent_session(h.bob.id, &[printing::AGENT]).await;
    let refused = post(
        app,
        "/api/v1/printing/agent/heartbeat",
        &bobs_agent,
        Some(&heartbeat("Zebra")),
    )
    .await;
    assert_code(&refused, StatusCode::CONFLICT, "conflict");
    assert_eq!(served_by().await, admin_agent);
    let job = job_id(&create(app, &h.alice_token, Some("takeover"), &test_label(h.home)).await);
    let claim = post(app, &claim_path(job), &bobs_agent, None).await;
    assert_code(&claim, StatusCode::FORBIDDEN, "forbidden");
    // His own printer, under another name, is fine.
    let own = post(
        app,
        "/api/v1/printing/agent/heartbeat",
        &bobs_agent,
        Some(&heartbeat("Bob's Dymo")),
    )
    .await;
    assert_eq!(own.status, StatusCode::OK, "{}", own.text());

    // The admin's new agent (a reinstalled computer) takes over, on record.
    let replacement = app.db.agent_session(h.admin.id, &[printing::AGENT]).await;
    let taken = post(
        app,
        "/api/v1/printing/agent/heartbeat",
        &replacement,
        Some(&heartbeat("Zebra")),
    )
    .await;
    assert_eq!(taken.status, StatusCode::OK, "{}", taken.text());
    assert_eq!(served_by().await, app.db.session_id_of(&replacement).await);
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM core.audit_log WHERE action = 'printing.printer_taken_over' \
         AND actor_id = $1 AND entity_id = $2",
    )
    .bind(h.admin.id)
    .bind(h.printer)
    .fetch_one(app.db.superuser())
    .await
    .unwrap();
    assert_eq!(audited, 1);

    // Once the serving agent's token no longer works, anyone's agent may.
    app.db.revoke_sessions(h.admin.id).await;
    let after = post(
        app,
        "/api/v1/printing/agent/heartbeat",
        &bobs_agent,
        Some(&heartbeat("Zebra")),
    )
    .await;
    assert_eq!(after.status, StatusCode::OK, "{}", after.text());
    assert_eq!(served_by().await, app.db.session_id_of(&bobs_agent).await);
}

#[tokio::test]
async fn photos_up_to_ten_megabytes_are_accepted() {
    use base64::Engine;
    let h = household().await;
    let app = &h.app;
    // Noise does not compress: a ~2.6 MB PNG, ~3.5 MB as base64 (over
    // axum's default 2 MB body limit).
    let mut seed: u32 = 7;
    let image = image::GrayImage::from_fn(1600, 1600, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        image::Luma([u8::try_from(seed >> 24).unwrap()])
    });
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageLuma8(image)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    assert!(png.len() > 2 * 1024 * 1024, "{}", png.len());
    let body = json!({
        "space_id": h.home,
        "source": {
            "type": "image",
            "content_base64": base64::engine::general_purpose::STANDARD.encode(&png),
        },
    });
    let created = create(app, &h.alice_token, Some("big"), &body).await;
    assert_eq!(created.status, StatusCode::ACCEPTED, "{}", created.text());

    // Over the route's 16 MB: 413.
    let huge = json!({
        "space_id": h.home,
        "source": { "type": "image", "content_base64": "A".repeat(17 * 1024 * 1024) },
    });
    let refused = create(app, &h.alice_token, Some("huge"), &huge).await;
    assert_eq!(
        refused.status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "{}",
        refused.text()
    );
}

#[tokio::test]
async fn a_label_the_agent_never_answers_for_fails_after_ten_minutes() {
    let h = household().await;
    let app = &h.app;
    let id = job_id(&create(app, &h.alice_token, Some("lost"), &test_label(h.home)).await);
    let recent = job_id(&create(app, &h.alice_token, Some("recent"), &test_label(h.home)).await);
    for job in [id, recent] {
        assert_eq!(
            post(app, &claim_path(job), &h.agent, None).await.status,
            StatusCode::OK
        );
    }
    // The agent's computer went away mid-print, eleven minutes ago.
    let mut tx = app.db.system().begin().await.unwrap();
    sqlx::query(
        "UPDATE printing.print_jobs SET sent_at = now() - interval '11 minutes' WHERE id = $1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let swept = printing::sweep(&app.db.system()).await.unwrap();
    assert_eq!((swept.expired, swept.unanswered), (0, 1));
    let job = app
        .get_as(&format!("/api/v1/printing/jobs/{id}"), &h.alice_token)
        .await
        .value();
    assert_eq!(job["status"], "failed");
    assert_eq!(job["error"], "The print agent did not report back.");
    assert_eq!(app.db.print_job_status(recent).await, "sent");
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM core.notifications WHERE user_id = $1 AND data->>'job_id' = $2",
    )
    .bind(h.alice.id)
    .bind(id.to_string())
    .fetch_all(app.db.superuser())
    .await
    .unwrap();
    assert_eq!(kinds, ["printing.job_failed"]);

    // A late report changes nothing.
    let late = post(
        app,
        &result_path(id),
        &h.agent,
        Some(&json!({"status": "printed"})),
    )
    .await;
    assert_code(&late, StatusCode::CONFLICT, "conflict");
}
