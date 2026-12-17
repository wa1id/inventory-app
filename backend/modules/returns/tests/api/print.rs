//! Printing a case's label: the exact path to the printer, idempotency,
//! the ten-minute question, concurrent taps, permissions, and following
//! the kernel's job (the first print that comes out marks the return as
//! printed).

use axum::http::{Method, StatusCode};
use bytes::Bytes;
use chrono::Duration;
use serde_json::{Value, json};
use thuis_kernel::clock::Clock;
use thuis_kernel::events::Event;
use thuis_kernel::printing::{self, raster, zpl};
use thuis_kernel::{Error, SpaceRole};
use thuis_render::{Crop, Document, MediaType, Renderer, Rotation};
use thuis_returns::print::job_updated;
use thuis_testkit::areas::events::{BACKGROUND, eventually};
use thuis_testkit::areas::platform::samples;
use uuid::Uuid;

use crate::common::*;

fn print_job(result: &Value) -> Uuid {
    result["print"]["print_job_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

async fn claim(h: &Household, job: Uuid) -> String {
    let claimed = h
        .app
        .send(
            Method::POST,
            &format!("/api/v1/printing/agent/jobs/{job}/claim"),
            Some(&h.agent_token),
            None::<&()>,
        )
        .await;
    assert_eq!(claimed.status, StatusCode::OK, "{}", claimed.text());
    claimed.value()["zpl"].as_str().unwrap().to_owned()
}

async fn report(h: &Household, job: Uuid, status: &str) {
    let reported = h
        .app
        .send(
            Method::POST,
            &format!("/api/v1/printing/agent/jobs/{job}/result"),
            Some(&h.agent_token),
            Some(&json!({ "status": status })),
        )
        .await;
    assert_eq!(
        reported.status,
        StatusCode::NO_CONTENT,
        "{}",
        reported.text()
    );
}

async fn case_status(h: &Household, id: Uuid) -> Value {
    h.app
        .get_as(&api(&format!("/cases/{id}")), &h.editor_token)
        .await
        .value()
}

#[tokio::test]
async fn the_label_that_prints_is_exactly_the_rendered_one() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "exact").await;
    let id = case_id(&detail);
    let label = label_id(&detail);

    let response = print(app, &h.editor_token, id, Some("tap-1"), json!({})).await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text());
    let result = response.value();
    assert_eq!(result["print"]["status"], "queued");
    assert_eq!(result["print"]["copies"], 1);
    assert_eq!(result["print"]["label_id"], label.to_string());
    assert_eq!(result["print"]["created_by"], h.editor.id.to_string());
    assert_eq!(result["printer"]["ready"], true);
    assert_eq!(result["replayed"], false);
    let job = print_job(&result);

    // The same render the module stored, through the kernel's raster.
    let doc = Document::new(Bytes::from(samples::pdf("exact")), MediaType::Pdf).unwrap();
    let crop = Crop::fit(0, LABEL_PAGE, Rotation::Upright);
    let bitmap = h.renderer.render_label(&doc, &crop).await.unwrap();
    let rastered = raster::image_to_bitmap(bitmap.png()).unwrap();
    assert_eq!(rastered.as_bytes(), bitmap.packed());
    let preview = app
        .get_as(&api(&format!("/labels/{label}/preview")), &h.viewer_token)
        .await;
    assert_eq!(preview.body, *bitmap.png());
    let zpl_sent = claim(&h, job).await;
    assert_eq!(zpl_sent, zpl::graphic_label(&rastered, 1).unwrap());

    // The agent reports it printed: the case follows.
    report(&h, job, "printed").await;
    eventually("the case to be printed", BACKGROUND, || async {
        case_status(&h, id).await["case"]["printed_at"].is_string()
    })
    .await;
    let case = case_status(&h, id).await;
    assert_eq!(case["case"]["last_print"]["status"], "printed");
    assert_eq!(case["case"]["last_print_current"], true);
    let prints = app
        .get_as(&api(&format!("/cases/{id}/prints")), &h.viewer_token)
        .await
        .value();
    assert_eq!(prints["prints"].as_array().unwrap().len(), 1);
    assert_eq!(prints["prints"][0]["status"], "printed");
    let found = app
        .get_as(
            &api(&format!("/prints?print_job_id={job}")),
            &h.viewer_token,
        )
        .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.text());
    assert_eq!(found.value()["case_id"], id.to_string());
    let hidden = app
        .get_as(
            &api(&format!("/prints?print_job_id={job}")),
            &h.outsider_token,
        )
        .await;
    assert_problem(&hidden, StatusCode::NOT_FOUND, "not_found");
    let audits = audits_of(app, id).await;
    let actions: Vec<&str> = audits.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(
        actions,
        ["returns.case.imported", "returns.case.print_requested"]
    );
    let events = events_of(app, id).await;
    let printed = events
        .iter()
        .find(|(kind, _)| kind == "returns.case.printed")
        .expect("returns.case.printed");
    assert_eq!(
        printed.1,
        json!({ "id": id, "version": case["case"]["version"] })
    );
}

#[tokio::test]
async fn the_same_key_is_the_same_print() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "key").await;
    let id = case_id(&detail);
    let first = print(
        app,
        &h.editor_token,
        id,
        Some("same-key"),
        json!({ "copies": 2 }),
    )
    .await;
    assert_eq!(first.status, StatusCode::ACCEPTED, "{}", first.text());
    let again = print(
        app,
        &h.editor_token,
        id,
        Some("same-key"),
        json!({ "copies": 2 }),
    )
    .await;
    assert_eq!(again.status, StatusCode::ACCEPTED, "{}", again.text());
    assert_eq!(again.value()["replayed"], true);
    assert_eq!(again.value()["print"]["id"], first.value()["print"]["id"]);
    let other = imported(app, &h.editor_token, h.home, "other").await;
    let elsewhere = print(
        app,
        &h.editor_token,
        case_id(&other),
        Some("same-key"),
        json!({}),
    )
    .await;
    assert_problem(&elsewhere, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(
        elsewhere.value()["detail"],
        "This Idempotency-Key was used for another print"
    );
    for (key, body) in [
        (None, json!({})),
        (Some("has space"), json!({})),
        (Some("k-copies"), json!({ "copies": 9 })),
    ] {
        let response = print(app, &h.editor_token, id, key, body).await;
        assert_problem(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
    let prints = app
        .get_as(&api(&format!("/cases/{id}/prints")), &h.viewer_token)
        .await
        .value();
    assert_eq!(prints["prints"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn printing_again_within_ten_minutes_asks_first() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "again").await;
    let id = case_id(&detail);
    let first = print(app, &h.editor_token, id, Some("k1"), json!({})).await;
    assert_eq!(first.status, StatusCode::ACCEPTED);

    // Still on its way: "sent … hasn't come out yet".
    let waiting = print(app, &h.editor_token, id, Some("k0"), json!({})).await;
    assert_eq!(waiting.status, StatusCode::CONFLICT, "{}", waiting.text());
    let problem = waiting.value();
    assert_eq!(
        problem["detail"],
        "This label was sent to the printer less than a minute ago and hasn't come out yet. Send it again?"
    );
    assert_eq!(problem["reason"], "returns.recently_printed");
    assert_eq!(problem["params"]["status"], "queued");
    assert_eq!(problem["params"]["minutes"], "0");
    let case = case_status(&h, id).await;
    assert_eq!(case["case"]["last_print_current"], true);

    // Out of the printer: "printed … Print it again?".
    let job = print_job(&first.value());
    job_updated(
        &h.system_db(),
        app.clock.now(),
        &job_event(h.home, job, "printed"),
    )
    .await
    .unwrap();
    let asked = print(app, &h.editor_token, id, Some("k2"), json!({})).await;
    assert_eq!(asked.status, StatusCode::CONFLICT, "{}", asked.text());
    assert_eq!(
        asked.header("content-type"),
        Some("application/problem+json")
    );
    let problem = asked.value();
    assert_eq!(problem["type"], "/problems/recently-printed");
    assert_eq!(problem["title"], "Printed recently");
    assert_eq!(problem["status"], 409);
    assert_eq!(problem["code"], "conflict");
    assert_eq!(
        problem["detail"],
        "This label was printed less than a minute ago. Print it again?"
    );
    h.app.clock.advance(Duration::minutes(3));
    let later = print(app, &h.editor_token, id, Some("k3"), json!({})).await;
    assert_eq!(
        later.value()["detail"],
        "This label was printed 3 minutes ago. Print it again?"
    );
    let confirmed = print(
        app,
        &h.editor_token,
        id,
        Some("k4"),
        json!({ "confirm": true }),
    )
    .await;
    assert_eq!(
        confirmed.status,
        StatusCode::ACCEPTED,
        "{}",
        confirmed.text()
    );
    // Ten minutes after the last one, no question.
    h.app.clock.advance(Duration::minutes(11));
    let fresh = print(app, &h.editor_token, id, Some("k5"), json!({})).await;
    assert_eq!(fresh.status, StatusCode::ACCEPTED, "{}", fresh.text());

    // A moved frame is another label: no question about the last print.
    h.app.clock.advance(Duration::minutes(1));
    let detail = case_status(&h, id).await;
    let label = &detail["label"];
    let crop = &label["crop"];
    let moved = act(
        app,
        &h.editor_token,
        Method::PUT,
        &format!("/labels/{}/crop", label_id(&detail)),
        i32::try_from(label["version"].as_i64().unwrap()).unwrap(),
        Some(json!({
            "page_index": crop["page_index"],
            "rect": {
                "x": crop["rect"]["x"].as_f64().unwrap() + 2.0,
                "y": crop["rect"]["y"],
                "width": crop["rect"]["width"],
                "height": crop["rect"]["height"],
            },
            "rotation": crop["rotation"],
        })),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text());
    let case = case_status(&h, id).await;
    assert_eq!(case["case"]["last_print_current"], false);
    h.app.clock.advance(Duration::minutes(1));
    let after_move = print(app, &h.editor_token, id, Some("k6"), json!({})).await;
    assert_eq!(
        after_move.status,
        StatusCode::ACCEPTED,
        "{}",
        after_move.text()
    );
}

/// A key whose print never reached the printer is sent again only while
/// the person may still print the case.
#[tokio::test]
async fn a_replayed_key_checks_the_case_again() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "replay").await;
    let id = case_id(&detail);
    // A print row without a job, as after a crash between the steps.
    let editor_db = app.db.scoped(h.editor.id, false);
    let mut tx = editor_db.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO returns.prints (space_id, case_id, label_id, idempotency_key, copies, \
                                     created_at, updated_at) \
         SELECT space_id, id, label_id, 'crashed', 1, $2, $2 FROM returns.cases WHERE id = $1",
    )
    .bind(id)
    .bind(app.clock.now() - Duration::minutes(30))
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    // Someone who may no longer print this case: refused, and nothing went
    // to the printer.
    sqlx::query(
        "UPDATE core.space_members SET role = 'viewer' WHERE space_id = $1 AND user_id = $2",
    )
    .bind(h.home)
    .bind(h.editor.id)
    .execute(app.db.superuser())
    .await
    .unwrap();
    let replay = print(app, &h.editor_token, id, Some("crashed"), json!({})).await;
    assert_problem(&replay, StatusCode::FORBIDDEN, "forbidden");
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM printing.print_jobs")
        .fetch_one(app.db.superuser())
        .await
        .unwrap();
    assert_eq!(jobs, 0);
    // An editor again: the same key sends it now.
    sqlx::query(
        "UPDATE core.space_members SET role = 'editor' WHERE space_id = $1 AND user_id = $2",
    )
    .bind(h.home)
    .bind(h.editor.id)
    .execute(app.db.superuser())
    .await
    .unwrap();
    let replay = print(app, &h.editor_token, id, Some("crashed"), json!({})).await;
    assert_eq!(replay.status, StatusCode::ACCEPTED, "{}", replay.text());
    assert_eq!(replay.value()["replayed"], true);
}

#[tokio::test]
async fn of_two_concurrent_taps_one_prints() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "race").await;
    let id = case_id(&detail);
    let (a, b) = tokio::join!(
        print(app, &h.editor_token, id, Some("race-a"), json!({})),
        print(app, &h.owner_token, id, Some("race-b"), json!({})),
    );
    let mut statuses = [a.status, b.status];
    statuses.sort();
    assert_eq!(
        statuses[0],
        StatusCode::ACCEPTED,
        "{} / {}",
        a.text(),
        b.text()
    );
    assert!(
        statuses[1] == StatusCode::CONFLICT || statuses[1] == StatusCode::SERVICE_UNAVAILABLE,
        "{} / {}",
        a.text(),
        b.text()
    );
    let prints = app
        .get_as(&api(&format!("/cases/{id}/prints")), &h.viewer_token)
        .await
        .value();
    assert_eq!(prints["prints"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn printing_needs_both_permissions_and_a_label() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "perm").await;
    let id = case_id(&detail);
    // returns.print without printing.print.
    let frank = app.db.user("Frank").await;
    app.db
        .add_member(h.home, frank.id, SpaceRole::Editor, None)
        .await;
    for key in ["returns.read", "returns.write", "returns.print"] {
        app.db.grant_permission(frank.id, key).await;
    }
    let frank_token = app.db.session(frank.id).await;
    let refused = print(app, &frank_token, id, Some("f1"), json!({})).await;
    assert_problem(&refused, StatusCode::FORBIDDEN, "forbidden");
    assert!(
        refused.value()["detail"]
            .as_str()
            .unwrap()
            .contains(printing::PRINT),
        "{}",
        refused.text()
    );
    for token in [&h.plain_token, &h.viewer_token] {
        let response = print(app, token, id, Some("v1"), json!({})).await;
        assert_problem(&response, StatusCode::FORBIDDEN, "forbidden");
    }
    let hidden = print(app, &h.outsider_token, id, Some("o1"), json!({})).await;
    assert_problem(&hidden, StatusCode::NOT_FOUND, "not_found");
    let agent = print(app, &h.agent_token, id, Some("a1"), json!({})).await;
    assert_problem(&agent, StatusCode::FORBIDDEN, "forbidden");

    // A case without a label (only from before labels were required).
    let bare = without_label(app, h.editor.id, h.home).await;
    let no_label = print(app, &h.editor_token, bare, Some("n1"), json!({})).await;
    assert_problem(&no_label, StatusCode::CONFLICT, "conflict");
    assert_eq!(no_label.value()["detail"], "Add a label first.");
    assert_eq!(no_label.value()["reason"], "returns.no_label");
    let listed = case_status(&h, bare).await;
    assert_eq!(listed["case"]["actions"], json!(["edit"]));
}

/// The refund-received mark changes nothing about printing.
#[tokio::test]
async fn a_return_whose_refund_came_still_prints() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "received").await;
    let id = case_id(&detail);
    let received = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        version(&detail),
        Some(json!({ "refund_received": true })),
    )
    .await;
    assert_eq!(received.status, StatusCode::OK, "{}", received.text());
    assert_eq!(
        received.value()["case"]["actions"],
        json!(["edit", "print"])
    );
    let printed = print(app, &h.editor_token, id, Some("r1"), json!({})).await;
    assert_eq!(printed.status, StatusCode::ACCEPTED, "{}", printed.text());
}

#[tokio::test]
async fn an_offline_printer_keeps_the_label_and_says_so() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "offline").await;
    let id = case_id(&detail);
    app.db.printer_last_seen_ago(h.printer, 3600).await;
    let response = print(app, &h.editor_token, id, Some("off-1"), json!({})).await;
    assert_eq!(response.status, StatusCode::ACCEPTED, "{}", response.text());
    let result = response.value();
    assert_eq!(result["printer"]["ready"], false);
    assert_eq!(result["print"]["status"], "queued");
    let case = case_status(&h, id).await;
    assert!(case["case"]["printed_at"].is_null());
    assert_eq!(case["label"]["id"], detail["label"]["id"]);
}

#[tokio::test]
async fn without_a_printer_the_print_fails_and_can_be_retried() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "none").await;
    let id = case_id(&detail);
    sqlx::query("DELETE FROM printing.printers")
        .execute(app.db.superuser())
        .await
        .unwrap();
    let response = print(app, &h.editor_token, id, Some("p-1"), json!({})).await;
    assert_eq!(response.status, StatusCode::CONFLICT, "{}", response.text());
    assert_ne!(response.value()["type"], "/problems/recently-printed");
    // The printing area's reason comes through, for the app's own words.
    assert_eq!(response.value()["reason"], "printing.no_printer");
    // A failed print never asks "print again?".
    let second = print(app, &h.editor_token, id, Some("p-2"), json!({})).await;
    assert_ne!(second.value()["type"], "/problems/recently-printed");
    let prints = app
        .get_as(&api(&format!("/cases/{id}/prints")), &h.viewer_token)
        .await
        .value();
    assert!(
        prints["prints"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["status"] == "failed" && p["print_job_id"].is_null())
    );
    // The printer is back: the same key tries again.
    app.db.printer("Zebra", &h.agent_token).await;
    let retried = print(app, &h.editor_token, id, Some("p-1"), json!({})).await;
    assert_eq!(retried.status, StatusCode::ACCEPTED, "{}", retried.text());
    assert_eq!(retried.value()["replayed"], true);
    assert_eq!(retried.value()["print"]["status"], "queued");
}

fn job_event(space: Uuid, job: Uuid, status: &str) -> Event {
    Event {
        id: Uuid::now_v7(),
        event_type: printing::JOB_UPDATED.to_owned(),
        space_id: Some(space),
        entity: Some("printing.job".to_owned()),
        entity_id: Some(job),
        actor_id: None,
        recipient_id: None,
        at: chrono::Utc::now(),
        payload: json!({ "status": status }),
    }
}

#[tokio::test]
async fn job_updates_never_go_backwards_and_print_the_case_once() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "updates").await;
    let id = case_id(&detail);
    let result = print(app, &h.editor_token, id, Some("u1"), json!({}))
        .await
        .value();
    let job = print_job(&result);
    let db = h.system_db();
    let now = app.clock.now();
    for status in ["sent", "queued", "printed", "failed", "sent"] {
        job_updated(&db, now, &job_event(h.home, job, status))
            .await
            .unwrap();
    }
    let prints = app
        .get_as(&api(&format!("/cases/{id}/prints")), &h.viewer_token)
        .await
        .value();
    assert_eq!(prints["prints"][0]["status"], "printed");
    let case = case_status(&h, id).await;
    let printed_at = case["case"]["printed_at"].clone();
    assert!(printed_at.is_string());
    // A second print that comes out later keeps the first time, and says
    // nothing more.
    let again = print(
        app,
        &h.editor_token,
        id,
        Some("u3"),
        json!({ "confirm": true }),
    )
    .await
    .value();
    job_updated(
        &db,
        now + Duration::minutes(5),
        &job_event(h.home, print_job(&again), "printed"),
    )
    .await
    .unwrap();
    let case = case_status(&h, id).await;
    assert_eq!(case["case"]["printed_at"], printed_at);
    let printed: Vec<_> = events_of(app, id)
        .await
        .into_iter()
        .filter(|(kind, _)| kind == "returns.case.printed")
        .collect();
    assert_eq!(printed.len(), 1, "{printed:?}");

    // A job nobody here knows: nothing happens.
    job_updated(&db, now, &job_event(h.home, Uuid::now_v7(), "printed"))
        .await
        .unwrap();
    // An unknown job while a print is still being recorded: try later.
    let editor_db = app.db.scoped(h.editor.id, false);
    let mut tx = editor_db.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO returns.prints (space_id, case_id, label_id, idempotency_key, copies, \
                                     created_at) \
         SELECT space_id, id, label_id, 'pending', 1, $2 FROM returns.cases WHERE id = $1",
    )
    .bind(id)
    .bind(now)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let pending = job_updated(&db, now, &job_event(h.home, Uuid::now_v7(), "queued")).await;
    assert!(matches!(pending, Err(Error::Unavailable(_))), "{pending:?}");

    // A failed job: only the print says so.
    let other = imported(app, &h.editor_token, h.home, "fails").await;
    let other_id = case_id(&other);
    let result = print(app, &h.editor_token, other_id, Some("u2"), json!({}))
        .await
        .value();
    let job = print_job(&result);
    job_updated(&db, now, &job_event(h.home, job, "failed"))
        .await
        .unwrap();
    let case = case_status(&h, other_id).await;
    assert!(case["case"]["printed_at"].is_null());
    assert_eq!(case["case"]["last_print"]["status"], "failed");
    assert_eq!(case["case"]["version"], other["case"]["version"]);
}
