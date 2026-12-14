//! Cases: create, read, list, edit, delete and restore, the state machine
//! both ways, due dates, overdue, receipts and the timeline.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use thuis_testkit::areas::platform::samples;
use uuid::Uuid;

use crate::common::*;

async fn get_case(h: &Household, token: &str, id: Uuid) -> Value {
    let response = h.app.get_as(&api(&format!("/cases/{id}")), token).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.value()
}

async fn timeline(h: &Household, token: &str, id: Uuid) -> Vec<Value> {
    let response = h
        .app
        .get_as(&api(&format!("/cases/{id}/timeline")), token)
        .await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.value()["items"].as_array().unwrap().clone()
}

fn kinds(entries: &[Value]) -> Vec<&str> {
    entries
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_case_is_made_read_listed_and_edited() {
    let h = household().await;
    let app = &h.app;
    let made = created(
        app,
        &h.editor_token,
        h.home,
        json!({
            "shop_name": "  Décathlon ",
            "order_ref": "A-123",
            "tracking_number": "3s abcd 1234567",
            "carrier": "postnl",
            "expected_amount_cents": 4999,
            "notes": "Too small",
        }),
    )
    .await;
    let case = &made["case"];
    assert_eq!(case["status"], "imported");
    assert_eq!(case["title"], "Blue lamp");
    assert_eq!(case["shop"]["name"], "Décathlon");
    assert_eq!(case["tracking_number"], "3SABCD1234567");
    assert_eq!(case["owner_id"], h.editor.id.to_string());
    assert_eq!(case["created_by"], h.editor.id.to_string());
    assert_eq!(case["requested_on"], "2026-12-13");
    assert_eq!(case["refund_days"], 14);
    assert_eq!(case["currency"], "EUR");
    assert_eq!(case["waiting_amount_cents"], 4999);
    assert_eq!(case["overdue"], false);
    assert!(made["label"].is_null());
    assert_eq!(made["already_imported"], false);
    let id = case_id(&made);

    // The same shop by another spelling is the same shop.
    let second = created(
        app,
        &h.owner_token,
        h.home,
        json!({ "shop_name": "decathlon" }),
    )
    .await;
    assert_eq!(second["case"]["shop"]["id"], case["shop"]["id"]);

    let read = h
        .app
        .get_as(&api(&format!("/cases/{id}")), &h.viewer_token)
        .await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.header("etag"), Some("\"1\""));

    let list = app.get_as(&api("/cases"), &h.viewer_token).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text());
    let items = list.value()["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2);

    // Edits need the version.
    let missing = app
        .send(
            Method::PATCH,
            &api(&format!("/cases/{id}")),
            Some(&h.editor_token),
            Some(&json!({ "title": "Lamp" })),
        )
        .await;
    assert_problem(
        &missing,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
    );
    let edited = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        1,
        Some(json!({ "title": "Lamp", "expected_amount_cents": 6000, "clear": ["notes"] })),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text());
    assert_eq!(edited.header("etag"), Some("\"2\""));
    let edited = edited.value();
    assert_eq!(edited["case"]["title"], "Lamp");
    assert!(edited["case"]["notes"].is_null());
    assert_eq!(edited["case"]["expected_amount_cents"], 6000);
    let stale = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        1,
        Some(json!({ "title": "Old" })),
    )
    .await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    // Nothing to change: the same version.
    let same = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        2,
        Some(json!({ "title": "Lamp" })),
    )
    .await;
    assert_eq!(same.value()["case"]["version"], 2);

    let entries = timeline(&h, &h.viewer_token, id).await;
    assert_eq!(kinds(&entries), ["created", "edited"]);
    assert_eq!(entries[1]["actor_id"], h.editor.id.to_string());
}

#[tokio::test]
async fn bad_fields_are_refused() {
    let h = household().await;
    let app = &h.app;
    for (body, why) in [
        (json!({ "space_id": h.home, "title": "" }), "title"),
        (
            json!({ "space_id": h.home, "title": "x", "tracking_number": "ab" }),
            "tracking_number",
        ),
        (
            json!({ "space_id": h.home, "title": "x", "currency": "euro" }),
            "currency",
        ),
        (
            json!({ "space_id": h.home, "title": "x", "refund_days": 0 }),
            "refund_days",
        ),
        (
            json!({ "space_id": h.home, "title": "x", "expected_amount_cents": -1 }),
            "expected_amount_cents",
        ),
        (
            json!({ "space_id": h.home, "title": "x", "carrier": "pigeon" }),
            "carrier",
        ),
        (
            json!({ "space_id": h.home, "title": "x", "extra": 1 }),
            "unknown field",
        ),
    ] {
        let response = app
            .send(
                Method::POST,
                &api("/cases"),
                Some(&h.editor_token),
                Some(&body),
            )
            .await;
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{why}: {}",
            response.text()
        );
    }
    let made = created(app, &h.editor_token, h.home, json!({ "shop_name": "Zara" })).await;
    let id = case_id(&made);
    let both = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        1,
        Some(json!({ "shop_name": "Zara", "clear": ["shop"] })),
    )
    .await;
    assert_problem(&both, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let correction = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        1,
        Some(json!({ "dropped_off_on": "2026-12-01" })),
    )
    .await;
    assert_problem(&correction, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let cleared = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        1,
        Some(json!({ "clear": ["shop"] })),
    )
    .await;
    assert!(cleared.value()["case"]["shop"].is_null());
}

#[tokio::test]
async fn the_state_machine_moves_and_refuses_with_reasons() {
    let h = household().await;
    let app = &h.app;
    let made = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "expected_amount_cents": 5000 }),
    )
    .await;
    let id = case_id(&made);
    let path = |what: &str| format!("/cases/{id}/{what}");

    // Disputing before the drop-off: 409 with the reason.
    let early = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("dispute"),
        1,
        Some(json!({})),
    )
    .await;
    assert_problem(&early, StatusCode::CONFLICT, "conflict");
    assert_eq!(
        early.value()["detail"],
        "Drop the parcel off before disputing the refund."
    );
    let reopen = act(app, &h.editor_token, Method::POST, &path("reopen"), 1, None).await;
    assert_eq!(reopen.value()["detail"], "This return is still open.");

    let dropped = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("drop-off"),
        1,
        Some(json!({})),
    )
    .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.text());
    let dropped = dropped.value();
    assert_eq!(dropped["case"]["status"], "dropped_off");
    assert_eq!(dropped["case"]["dropped_off_on"], "2026-12-13");
    assert_eq!(dropped["case"]["refund_due_on"], "2026-12-27");
    let again = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("drop-off"),
        2,
        Some(json!({})),
    )
    .await;
    assert_eq!(
        again.value()["detail"],
        "This return is already dropped off."
    );

    let part = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("refund"),
        2,
        Some(json!({ "amount_cents": 2000 })),
    )
    .await;
    assert_eq!(part.status, StatusCode::OK, "{}", part.text());
    let part = part.value();
    assert_eq!(part["case"]["status"], "partly_refunded");
    assert_eq!(part["case"]["refunded_amount_cents"], 2000);
    assert_eq!(part["case"]["waiting_amount_cents"], 3000);

    let disputed = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("dispute"),
        3,
        Some(json!({ "note": "Only 20 came back" })),
    )
    .await;
    assert_eq!(disputed.value()["case"]["status"], "disputed");
    let rest = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("refund"),
        4,
        Some(json!({ "amount_cents": 3000 })),
    )
    .await;
    let rest = rest.value();
    assert_eq!(rest["case"]["status"], "refunded");
    assert_eq!(rest["case"]["waiting_amount_cents"], 0);
    let more = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("refund"),
        5,
        Some(json!({ "amount_cents": 1 })),
    )
    .await;
    assert_eq!(more.value()["detail"], "This return is already refunded.");
    let cancel = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("cancel"),
        5,
        Some(json!({})),
    )
    .await;
    assert_eq!(cancel.status, StatusCode::CONFLICT);

    // Reopening a refunded case: the refund wasn't complete.
    let reopened = act(app, &h.editor_token, Method::POST, &path("reopen"), 5, None).await;
    assert_eq!(reopened.value()["case"]["status"], "partly_refunded");
    let cancelled = act(
        app,
        &h.owner_token,
        Method::POST,
        &path("cancel"),
        6,
        Some(json!({ "note": "Keeping it" })),
    )
    .await;
    let cancelled = cancelled.value();
    assert_eq!(cancelled["case"]["status"], "cancelled");
    assert_eq!(cancelled["case"]["cancelled_at"], "2026-12-13T09:00:00Z");
    assert_eq!(cancelled["case"]["waiting_amount_cents"], 0);
    let blocked = act(
        app,
        &h.editor_token,
        Method::POST,
        &path("drop-off"),
        7,
        Some(json!({})),
    )
    .await;
    assert_eq!(
        blocked.value()["detail"],
        "This return is cancelled. Reopen it first."
    );
    let back = act(app, &h.editor_token, Method::POST, &path("reopen"), 7, None).await;
    let back = back.value();
    assert_eq!(back["case"]["status"], "partly_refunded");
    assert!(back["case"]["cancelled_at"].is_null());

    let entries = timeline(&h, &h.viewer_token, id).await;
    assert_eq!(
        kinds(&entries),
        [
            "created",
            "dropped_off",
            "partly_refunded",
            "disputed",
            "refunded",
            "reopened",
            "cancelled",
            "reopened"
        ]
    );
    assert_eq!(entries[2]["amount_cents"], 2000);
    assert_eq!(entries[2]["currency"], "EUR");
    assert_eq!(entries[2]["from_status"], "dropped_off");
    assert_eq!(entries[2]["to_status"], "partly_refunded");
    assert_eq!(entries[3]["note"], "Only 20 came back");
    assert_eq!(entries[6]["actor_id"], h.owner.id.to_string());
    assert_eq!(entries[6]["note"], "Keeping it");
}

#[tokio::test]
async fn reopening_a_cancelled_case_goes_back_where_it_was() {
    let h = household().await;
    let app = &h.app;
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let id = case_id(&made);
    let cancel = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/cancel"),
        1,
        Some(json!({})),
    )
    .await;
    assert_eq!(cancel.status, StatusCode::OK);
    let back = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/reopen"),
        2,
        None,
    )
    .await;
    assert_eq!(back.value()["case"]["status"], "imported");

    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let id = case_id(&made);
    act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/drop-off"),
        1,
        Some(json!({})),
    )
    .await;
    act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/cancel"),
        2,
        Some(json!({})),
    )
    .await;
    let back = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/reopen"),
        3,
        None,
    )
    .await;
    assert_eq!(back.value()["case"]["status"], "dropped_off");

    // Without an expected amount, any refund closes the case.
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let id = case_id(&made);
    let refunded = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/refund"),
        1,
        Some(json!({ "amount_cents": 100, "currency": "usd" })),
    )
    .await;
    let refunded = refunded.value();
    assert_eq!(refunded["case"]["status"], "refunded");
    assert_eq!(refunded["case"]["currency"], "USD");
    assert!(refunded["case"]["waiting_amount_cents"].is_null());
}

#[tokio::test]
async fn refunds_dates_and_currencies_are_checked() {
    let h = household().await;
    let app = &h.app;
    let made = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "expected_amount_cents": 100 }),
    )
    .await;
    let id = case_id(&made);
    let path = format!("/cases/{id}/refund");
    for body in [
        json!({ "amount_cents": 0 }),
        json!({ "amount_cents": 10, "currency": "USD" }),
        json!({ "amount_cents": 10, "refunded_on": "2026-12-14" }),
    ] {
        let response = act(app, &h.editor_token, Method::POST, &path, 1, Some(body)).await;
        assert_problem(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
    let future = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/drop-off"),
        1,
        Some(json!({ "dropped_off_on": "2026-12-14" })),
    )
    .await;
    assert_problem(&future, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let long = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/cancel"),
        1,
        Some(json!({ "note": "x".repeat(501) })),
    )
    .await;
    assert_problem(&long, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    // Paid: the currency is fixed.
    act(
        app,
        &h.editor_token,
        Method::POST,
        &path,
        1,
        Some(json!({ "amount_cents": 10 })),
    )
    .await;
    let change = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        2,
        Some(json!({ "currency": "USD" })),
    )
    .await;
    assert_problem(&change, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    // Correcting the refund day works once there is one.
    let fixed = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        2,
        Some(json!({ "refunded_on": "2026-12-01" })),
    )
    .await;
    assert_eq!(fixed.value()["case"]["refunded_on"], "2026-12-01");
}

#[tokio::test]
async fn due_dates_follow_the_shop_the_case_and_a_late_drop_off() {
    let h = household().await;
    let app = &h.app;
    let shop = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.home, "name": "Zalando", "refund_days": 30, "drop_off_days": 7 })),
        )
        .await;
    assert_eq!(shop.status, StatusCode::CREATED, "{}", shop.text());
    let shop = shop.value();

    let with_shop = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "shop_name": "ZALANDO", "requested_on": "2026-11-30" }),
    )
    .await;
    assert_eq!(with_shop["case"]["drop_off_by"], "2026-12-07");
    assert_eq!(with_shop["case"]["refund_days"], 30);
    let id = case_id(&with_shop);
    let dropped = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/drop-off"),
        1,
        Some(json!({ "dropped_off_on": "2026-12-02" })),
    )
    .await
    .value();
    assert_eq!(dropped["case"]["refund_due_on"], "2026-12-30");

    // The case's own number wins.
    let own = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        2,
        Some(json!({ "refund_days": 10 })),
    )
    .await
    .value();
    assert_eq!(own["case"]["refund_due_on"], "2026-12-10");
    assert_eq!(own["case"]["refund_days_override"], 10);

    // A late drop-off: the later of request + days and the drop-off.
    let late = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "requested_on": "2026-11-01" }),
    )
    .await;
    let late_id = case_id(&late);
    let late = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{late_id}/drop-off"),
        1,
        Some(json!({ "dropped_off_on": "2026-12-10" })),
    )
    .await
    .value();
    assert_eq!(late["case"]["refund_due_on"], "2026-12-10");

    // A shop's new number moves its open cases without their own.
    let follower = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "shop_name": "Zalando", "requested_on": "2026-11-30" }),
    )
    .await;
    let follower_id = case_id(&follower);
    act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{follower_id}/drop-off"),
        1,
        Some(json!({ "dropped_off_on": "2026-12-01" })),
    )
    .await;
    let shop_id = shop["id"].as_str().unwrap();
    let changed = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/shops/{shop_id}"),
        1,
        Some(json!({ "refund_days": 20 })),
    )
    .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
    let follower = get_case(&h, &h.editor_token, follower_id).await;
    assert_eq!(follower["case"]["refund_due_on"], "2026-12-20");
    let own = get_case(&h, &h.editor_token, id).await;
    assert_eq!(own["case"]["refund_due_on"], "2026-12-10");
}

#[tokio::test]
async fn overdue_cases_are_flagged_and_filtered() {
    let h = household().await;
    let app = &h.app;
    let made = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "requested_on": "2026-11-01", "expected_amount_cents": 1000 }),
    )
    .await;
    let id = case_id(&made);
    let late = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/drop-off"),
        1,
        Some(json!({ "dropped_off_on": "2026-11-02" })),
    )
    .await
    .value();
    assert_eq!(late["case"]["refund_due_on"], "2026-11-15");
    assert_eq!(late["case"]["overdue"], true);
    assert_eq!(late["case"]["days_overdue"], 28);
    let fresh = created(app, &h.editor_token, h.home, json!({})).await;
    let fresh_id = case_id(&fresh);
    act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{fresh_id}/cancel"),
        1,
        Some(json!({})),
    )
    .await;

    let ids = |r: Value| -> Vec<String> {
        r["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let overdue = app
        .get_as(&api("/cases?status=overdue"), &h.viewer_token)
        .await;
    assert_eq!(ids(overdue.value()), [id.to_string()]);
    let done = app
        .get_as(&api("/cases?status=done"), &h.viewer_token)
        .await;
    assert_eq!(ids(done.value()), [fresh_id.to_string()]);
    let open = app.get_as(&api("/cases"), &h.viewer_token).await;
    assert_eq!(ids(open.value()), [id.to_string()]);
    let all = app
        .get_as(&api("/cases?status=all&limit=1"), &h.viewer_token)
        .await;
    let all = all.value();
    assert_eq!(all["items"].as_array().unwrap().len(), 1);
    assert!(all["next_after"].is_string());
    let cancelled = app
        .get_as(&api("/cases?status=cancelled"), &h.viewer_token)
        .await;
    assert_eq!(ids(cancelled.value()), [fresh_id.to_string()]);
    let mine = app
        .get_as(
            &api(&format!(
                "/cases?status=all&space_id={}",
                h.editor.personal_space
            )),
            &h.editor_token,
        )
        .await;
    assert!(ids(mine.value()).is_empty());
    let bad = app
        .get_as(&api("/cases?status=lost"), &h.viewer_token)
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn a_drop_off_receipt_is_a_linked_file() {
    let h = household().await;
    let app = &h.app;
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let id = case_id(&made);
    let photo = app
        .upload(
            &h.editor_token,
            h.home,
            Some("receipt.png"),
            &samples::png(40, 60),
        )
        .await;
    assert_eq!(photo.status, StatusCode::CREATED, "{}", photo.text());
    let photo_id = photo.value()["id"].as_str().unwrap().to_owned();
    let text = app
        .upload(&h.editor_token, h.home, Some("notes.txt"), b"hello")
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let elsewhere = app
        .upload(
            &h.editor_token,
            h.editor.personal_space,
            Some("mine.png"),
            &samples::png(4, 6),
        )
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    for bad in [&text, &elsewhere, &Uuid::nil().to_string()] {
        let response = act(
            app,
            &h.editor_token,
            Method::POST,
            &format!("/cases/{id}/drop-off"),
            1,
            Some(json!({ "receipt_file_id": bad })),
        )
        .await;
        assert_problem(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
    let dropped = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/drop-off"),
        1,
        Some(json!({ "receipt_file_id": photo_id })),
    )
    .await
    .value();
    assert_eq!(dropped["case"]["receipt_file_id"], photo_id);

    let second = app
        .upload(
            &h.editor_token,
            h.home,
            Some("receipt2.png"),
            &samples::png(41, 60),
        )
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let replaced = app
        .send(
            Method::PUT,
            &api(&format!("/cases/{id}/receipt")),
            Some(&h.editor_token),
            Some(&json!({ "file_id": second })),
        )
        .await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.text());
    assert_eq!(replaced.value()["case"]["receipt_file_id"], second);
    // The case row did not change.
    assert_eq!(replaced.value()["case"]["version"], 2);

    let removed = app
        .send(
            Method::DELETE,
            &api(&format!("/cases/{id}/receipt")),
            Some(&h.editor_token),
            None::<&()>,
        )
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    let again = app
        .send(
            Method::DELETE,
            &api(&format!("/cases/{id}/receipt")),
            Some(&h.editor_token),
            None::<&()>,
        )
        .await;
    assert_eq!(again.status, StatusCode::NO_CONTENT);
    assert!(get_case(&h, &h.viewer_token, id).await["case"]["receipt_file_id"].is_null());
    // The file stays.
    let file = app
        .get_as(&format!("/api/v1/files/{second}"), &h.editor_token)
        .await;
    assert_eq!(file.status, StatusCode::OK);
}

/// A receipt is made for its return: the person's own new upload. Another
/// member's file, a label file or a file in use is refused and stays as it
/// was (its uploader keeps seeing and changing it). A purged case takes its
/// receipt with it and nothing else, not even a label file that was linked
/// as a receipt before this rule.
#[tokio::test]
async fn only_an_upload_made_for_it_becomes_a_receipt() {
    let h = household().await;
    let app = &h.app;
    let labelled = imported(app, &h.editor_token, h.home, "kept-label").await;
    let label_file: Uuid = labelled["label"]["file_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let id = case_id(&made);
    let upload = |token: String, name: &'static str, bytes: Vec<u8>| async move {
        let r = app.upload(&token, h.home, Some(name), &bytes).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text());
        r.value()["id"].as_str().unwrap().parse::<Uuid>().unwrap()
    };
    let editor = h.editor_token.as_str();
    let set = |case: Uuid, file: Uuid| async move {
        app.send(
            Method::PUT,
            &api(&format!("/cases/{case}/receipt")),
            Some(editor),
            Some(&json!({ "file_id": file })),
        )
        .await
    };
    let in_use = |r: &thuis_testkit::TestResponse| {
        assert_problem(r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
        assert_eq!(
            r.value()["reason"],
            "returns.receipt_in_use",
            "{}",
            r.text()
        );
        // PUT /receipt sends `file_id`; the app marks that field.
        assert_eq!(r.value()["params"]["field"], "file_id", "{}", r.text());
    };

    // Erin (no returns permissions) shares a warranty in Home; Partner
    // picks it by mistake.
    let warranty = upload(
        h.plain_token.clone(),
        "warranty-tv.pdf",
        samples::pdf("warranty"),
    )
    .await;
    in_use(&set(id, warranty).await);
    let hers = app
        .get_as(&format!("/api/v1/files/{warranty}"), &h.plain_token)
        .await;
    assert_eq!(hers.status, StatusCode::OK, "{}", hers.text());
    assert!(hers.value()["owner_kind"].is_null());
    let renamed = app
        .send_if_match(
            Method::PATCH,
            &format!("/api/v1/files/{warranty}"),
            &h.plain_token,
            1,
            Some(&json!({ "name": "warranty-tv-2026.pdf" })),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text());
    // Another case's label file is no receipt.
    in_use(&set(id, label_file).await);
    // Nor is an upload that something else already uses.
    let used = upload(h.editor_token.clone(), "used.png", samples::png(39, 60)).await;
    let page = upload(h.editor_token.clone(), "page.png", samples::png(38, 60)).await;
    let linked = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&h.editor_token),
            Some(&json!({
                "from": { "kind": "core.file", "id": page },
                "to": { "kind": "core.file", "id": used },
                "relation": "copy",
            })),
        )
        .await;
    assert_eq!(linked.status, StatusCode::CREATED, "{}", linked.text());
    in_use(&set(id, used).await);
    assert!(get_case(&h, &h.editor_token, id).await["case"]["receipt_file_id"].is_null());

    // Partner's own new upload is taken; setting it again is fine, and so
    // is putting it back after removing it.
    let receipt = upload(h.editor_token.clone(), "receipt.png", samples::png(40, 60)).await;
    for _ in 0..2 {
        let r = set(id, receipt).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        assert_eq!(r.value()["case"]["receipt_file_id"], json!(receipt));
    }
    let removed = app
        .send(
            Method::DELETE,
            &api(&format!("/cases/{id}/receipt")),
            Some(&h.editor_token),
            None::<&()>,
        )
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    let back = set(id, receipt).await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text());
    // It is this case's: not another one's.
    let other = case_id(&created(app, &h.editor_token, h.home, json!({})).await);
    in_use(&set(other, receipt).await);

    // Before this rule a label file could be linked as a receipt: make
    // such a link the old way, then purge the case.
    let db = app.db.scoped(h.editor.id, false);
    let mut tx = db.begin().await.unwrap();
    thuis_kernel::links::link(
        &mut tx,
        &thuis_kernel::links::NewLink {
            from: thuis_kernel::links::EntityRef::new("returns.case", id),
            to: thuis_kernel::links::EntityRef::new("core.file", label_file),
            relation: "receipt".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let detail = get_case(&h, &h.editor_token, id).await;
    let deleted = act(
        app,
        &h.editor_token,
        Method::DELETE,
        &format!("/cases/{id}"),
        version(&detail),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.text());
    sqlx::query("UPDATE returns.cases SET deleted_at = now() - interval '31 days' WHERE id = $1")
        .bind(id)
        .execute(app.db.superuser())
        .await
        .unwrap();
    thuis_kernel::jobs::purge_soft_deleted(app.db.database(), thuis_kernel::jobs::RETENTION)
        .await
        .unwrap();
    let gone = |file: Uuid| async move {
        sqlx::query_scalar::<_, bool>("SELECT deleted_at IS NOT NULL FROM core.files WHERE id = $1")
            .bind(file)
            .fetch_one(app.db.superuser())
            .await
            .unwrap()
    };
    assert!(gone(receipt).await, "the receipt goes with its case");
    assert!(!gone(warranty).await, "Erin's file stays");
    assert!(!gone(label_file).await, "the other case's label stays");
    assert!(!gone(used).await);
}

#[tokio::test]
async fn deleted_cases_disappear_and_come_back() {
    let h = household().await;
    let app = &h.app;
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let id = case_id(&made);
    let path = format!("/cases/{id}");
    let live = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("{path}/restore"),
        1,
        None,
    )
    .await;
    assert_problem(&live, StatusCode::CONFLICT, "conflict");
    let stale = act(app, &h.editor_token, Method::DELETE, &path, 9, None).await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let deleted = act(app, &h.editor_token, Method::DELETE, &path, 1, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = app.get_as(&api(&path), &h.editor_token).await;
    assert_problem(&gone, StatusCode::NOT_FOUND, "not_found");
    let list = app.get_as(&api("/cases?status=all"), &h.editor_token).await;
    assert!(list.value()["items"].as_array().unwrap().is_empty());
    let wrong = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("{path}/restore"),
        1,
        None,
    )
    .await;
    assert_problem(
        &wrong,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let back = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("{path}/restore"),
        2,
        None,
    )
    .await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text());
    assert_eq!(back.value()["case"]["version"], 3);
    let missing = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{}/restore", Uuid::nil()),
        1,
        None,
    )
    .await;
    assert_problem(&missing, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn who_handles_a_case() {
    let h = household().await;
    let app = &h.app;
    // A personal case belongs to the space's owner.
    let mine = created(app, &h.editor_token, h.editor.personal_space, json!({})).await;
    assert_eq!(mine["case"]["owner_id"], h.editor.id.to_string());
    let refused = app
        .send(
            Method::POST,
            &api("/cases"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.editor.personal_space, "title": "x", "owner_id": h.owner.id })),
        )
        .await;
    assert_problem(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // In Home, a member names themselves; only the admin names others.
    let other = app
        .send(
            Method::POST,
            &api("/cases"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.home, "title": "x", "owner_id": h.owner.id })),
        )
        .await;
    assert_problem(&other, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let by_admin = created(
        app,
        &h.admin_token,
        h.home,
        json!({ "owner_id": h.editor.id }),
    )
    .await;
    assert_eq!(by_admin["case"]["owner_id"], h.editor.id.to_string());
    for person in [h.plain.id, h.outsider.id] {
        let response = app
            .send(
                Method::POST,
                &api("/cases"),
                Some(&h.admin_token),
                Some(&json!({ "space_id": h.home, "title": "x", "owner_id": person })),
            )
            .await;
        assert_problem(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
    let id = case_id(&by_admin);
    let handed = act(
        app,
        &h.admin_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        1,
        Some(json!({ "owner_id": h.owner.id })),
    )
    .await;
    assert_eq!(handed.value()["case"]["owner_id"], h.owner.id.to_string());
}

/// The timeline and the case name the people, so members (not only the
/// admin) can show "Bob · Dropped off the parcel" and "handled by Bob";
/// automatic entries have no person.
#[tokio::test]
async fn the_timeline_and_the_case_name_the_people() {
    let h = household().await;
    let app = &h.app;
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let id = case_id(&made);
    assert_eq!(made["case"]["owner"]["display_name"], "Bob");
    assert_eq!(made["case"]["owner"]["id"], h.editor.id.to_string());
    let dropped = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/drop-off"),
        1,
        Some(json!({})),
    )
    .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.text());
    // An automatic entry, as the reminders make.
    sqlx::query(
        "INSERT INTO returns.timeline (space_id, case_id, kind, occurred_at, created_by, details) \
         VALUES ($1, $2, 'reminder_sent', now(), $3, '{\"reminder_kind\": \"refund_due\"}')",
    )
    .bind(h.home)
    .bind(id)
    .bind(thuis_kernel::acting::SYSTEM_USER_ID)
    .execute(app.db.superuser())
    .await
    .unwrap();
    // Seen by the viewer, who can't look people up.
    let entries = timeline(&h, &h.viewer_token, id).await;
    let by_bob: Vec<&Value> = entries
        .iter()
        .filter(|e| e["kind"] != "reminder_sent")
        .collect();
    assert!(!by_bob.is_empty());
    for entry in by_bob {
        assert_eq!(entry["actor"]["display_name"], "Bob", "{entry}");
    }
    let reminder = entries
        .iter()
        .find(|e| e["kind"] == "reminder_sent")
        .unwrap();
    assert!(reminder["actor"].is_null(), "{reminder}");
    let read = get_case(&h, &h.viewer_token, id).await;
    assert_eq!(read["case"]["owner"]["display_name"], "Bob");
}

/// Purged after 30 days, a case lets go of its label file, the label's
/// printed picture and its receipt: they are soft-deleted (and purged in
/// turn), not left behind.
#[tokio::test]
async fn a_purged_case_lets_go_of_its_files() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "purged").await;
    let id = case_id(&detail);
    let label_file: Uuid = detail["label"]["file_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let receipt: Uuid = app
        .upload(
            &h.editor_token,
            h.home,
            Some("receipt.png"),
            &samples::png(40, 60),
        )
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let dropped = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{id}/drop-off"),
        version(&detail),
        Some(json!({ "receipt_file_id": receipt })),
    )
    .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.text());
    // An ordinary file of the space, untouched.
    let other: Uuid = app
        .upload(&h.editor_token, h.home, Some("notes.txt"), b"hello")
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let deleted = act(
        app,
        &h.editor_token,
        Method::DELETE,
        &format!("/cases/{id}"),
        version(&dropped.value()),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.text());
    let gone = |file: Uuid| async move {
        sqlx::query_scalar::<_, bool>("SELECT deleted_at IS NOT NULL FROM core.files WHERE id = $1")
            .bind(file)
            .fetch_one(app.db.superuser())
            .await
            .unwrap()
    };
    // Soft-deleted: everything stays for a restore.
    assert!(!gone(label_file).await);
    assert!(!gone(receipt).await);
    sqlx::query("UPDATE returns.cases SET deleted_at = now() - interval '31 days' WHERE id = $1")
        .bind(id)
        .execute(app.db.superuser())
        .await
        .unwrap();
    thuis_kernel::jobs::purge_soft_deleted(app.db.database(), thuis_kernel::jobs::RETENTION)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM returns.cases WHERE id = $1")
        .bind(id)
        .fetch_one(app.db.superuser())
        .await
        .unwrap();
    assert_eq!(left, 0, "the case is purged");
    assert!(gone(label_file).await, "the label file goes with it");
    assert!(gone(receipt).await, "the receipt goes with it");
    assert!(!gone(other).await, "other files stay");
    let rendered: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM core.files WHERE space_id = $1 AND mime = 'image/png' AND deleted_at IS NULL \
           AND id <> $2",
    )
    .bind(h.home)
    .bind(receipt)
    .fetch_all(app.db.superuser())
    .await
    .unwrap();
    assert!(
        rendered.is_empty(),
        "rendered pictures go too: {rendered:?}"
    );
}

/// A deleted space's returns leave the list and the money waiting.
#[tokio::test]
async fn a_deleted_space_leaves_the_list_and_the_summary() {
    let h = household().await;
    let app = &h.app;
    created(
        app,
        &h.admin_token,
        h.home,
        json!({ "expected_amount_cents": 5000 }),
    )
    .await;
    let before = app
        .get_as(&api("/summary?scope=all"), &h.admin_token)
        .await
        .value();
    assert_eq!(before["open_cases"], 1);
    sqlx::query("UPDATE core.spaces SET deleted_at = now() WHERE id = $1")
        .bind(h.home)
        .execute(app.db.superuser())
        .await
        .unwrap();
    let after = app
        .get_as(&api("/summary?scope=all"), &h.admin_token)
        .await
        .value();
    assert_eq!(after["open_cases"], 0, "{after}");
    assert!(after["totals"].as_array().unwrap().is_empty());
    for sort in ["id", "due"] {
        let list = app
            .get_as(
                &api(&format!("/cases?scope=all&status=all&sort={sort}")),
                &h.admin_token,
            )
            .await;
        assert_eq!(list.status, StatusCode::OK, "{}", list.text());
        assert!(
            list.value()["items"].as_array().unwrap().is_empty(),
            "{sort}"
        );
    }
}

/// The drop-off deadline: the shop's days after the request until someone
/// sets a day; it follows a shop named later, a moved request day and a
/// change of the shop's days.
#[tokio::test]
async fn the_drop_off_day_follows_the_shop_until_someone_sets_it() {
    let h = household().await;
    let app = &h.app;
    let shop = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.home, "name": "bol", "drop_off_days": 7 })),
        )
        .await;
    assert_eq!(shop.status, StatusCode::CREATED, "{}", shop.text());
    let shop = shop.value();
    let made = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "requested_on": "2026-12-01" }),
    )
    .await;
    let id = case_id(&made);
    assert!(made["case"]["drop_off_by"].is_null());
    assert_eq!(made["case"]["drop_off_by_set"], false);
    // The shop named afterwards: its deadline.
    let named = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        1,
        Some(json!({ "shop_name": "Bol" })),
    )
    .await;
    assert_eq!(named.status, StatusCode::OK, "{}", named.text());
    let named = named.value();
    assert_eq!(named["case"]["drop_off_by"], "2026-12-08");
    // The request day moved: the deadline moves.
    let moved = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        version(&named),
        Some(json!({ "requested_on": "2026-12-03" })),
    )
    .await
    .value();
    assert_eq!(moved["case"]["drop_off_by"], "2026-12-10");
    // The shop's days change: open returns move with it.
    let changed = app
        .send_if_match(
            Method::PATCH,
            &api(&format!("/shops/{}", shop["id"].as_str().unwrap())),
            &h.editor_token,
            i32::try_from(shop["version"].as_i64().unwrap()).unwrap(),
            Some(&json!({ "drop_off_days": 10 })),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
    let read = get_case(&h, &h.editor_token, id).await;
    assert_eq!(read["case"]["drop_off_by"], "2026-12-13");
    // Set by a person: it stays.
    let set = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        version(&read),
        Some(json!({ "drop_off_by": "2026-12-20" })),
    )
    .await
    .value();
    assert_eq!(set["case"]["drop_off_by_set"], true);
    let again = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        version(&set),
        Some(json!({ "requested_on": "2026-12-04" })),
    )
    .await
    .value();
    assert_eq!(again["case"]["drop_off_by"], "2026-12-20");
    // Cleared: the shop's again.
    let cleared = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{id}"),
        version(&again),
        Some(json!({ "clear": ["drop_off_by"] })),
    )
    .await
    .value();
    assert_eq!(cleared["case"]["drop_off_by"], "2026-12-14");
    assert_eq!(cleared["case"]["drop_off_by_set"], false);
}

/// Drop-off days people chose before migration 4001 (which counted every
/// stored day as one from the shop) are marked as chosen by 4004, so a
/// moved request day or new shop days no longer replace or erase them.
#[tokio::test]
async fn drop_off_days_chosen_before_4001_stay() {
    let h = household().await;
    let app = &h.app;
    let token = h.editor_token.as_str();
    let zalando = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(token),
            Some(&json!({ "space_id": h.home, "name": "Zalando", "drop_off_days": 7 })),
        )
        .await;
    assert_eq!(zalando.status, StatusCode::CREATED, "{}", zalando.text());
    let zalando = zalando.value();
    let home = h.home;
    let make = |body: Value| async move { case_id(&created(app, token, home, body).await) };
    // bol has no drop-off days: a day there was always typed by someone.
    let chosen_bol = make(json!({
        "shop_name": "bol", "requested_on": "2026-12-01", "drop_off_by": "2026-12-20"
    }))
    .await;
    let chosen_zalando = make(json!({
        "shop_name": "Zalando", "requested_on": "2026-12-01", "drop_off_by": "2026-12-30"
    }))
    .await;
    let derived = make(json!({ "shop_name": "Zalando", "requested_on": "2026-12-01" })).await;
    let none = make(json!({ "shop_name": "bol", "requested_on": "2026-12-01" })).await;
    // As stored before 4001: nothing counted as chosen.
    sqlx::query("UPDATE returns.cases SET drop_off_by_set = false")
        .execute(app.db.superuser())
        .await
        .unwrap();
    // The migration, as the runner runs it.
    let mut owner = app.db.owner_connection().await;
    sqlx::raw_sql(include_str!(
        "../../migrations/4004_returns_drop_off_days_people_chose.sql"
    ))
    .execute(&mut owner)
    .await
    .unwrap();
    for (id, chosen, day) in [
        (chosen_bol, true, json!("2026-12-20")),
        (chosen_zalando, true, json!("2026-12-30")),
        (derived, false, json!("2026-12-08")),
        (none, false, Value::Null),
    ] {
        let case = get_case(&h, token, id).await;
        assert_eq!(case["case"]["drop_off_by_set"], chosen, "{id}");
        assert_eq!(case["case"]["drop_off_by"], day, "{id}");
    }
    // A moved request day: the chosen days stay, the shop's one follows.
    for (id, wanted) in [
        (chosen_bol, "2026-12-20"),
        (chosen_zalando, "2026-12-30"),
        (derived, "2026-12-10"),
    ] {
        let current = get_case(&h, token, id).await;
        let moved = act(
            app,
            token,
            Method::PATCH,
            &format!("/cases/{id}"),
            version(&current),
            Some(json!({ "requested_on": "2026-12-03" })),
        )
        .await;
        assert_eq!(moved.status, StatusCode::OK, "{}", moved.text());
        assert_eq!(moved.value()["case"]["drop_off_by"], wanted, "{id}");
    }
    // New shop days: the same.
    let changed = app
        .send_if_match(
            Method::PATCH,
            &api(&format!("/shops/{}", zalando["id"].as_str().unwrap())),
            token,
            i32::try_from(zalando["version"].as_i64().unwrap()).unwrap(),
            Some(&json!({ "drop_off_days": 10 })),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
    let household = &h;
    let read = |id: Uuid| async move {
        get_case(household, token, id).await["case"]["drop_off_by"].clone()
    };
    assert_eq!(read(chosen_zalando).await, "2026-12-30");
    assert_eq!(read(derived).await, "2026-12-13");
    // And the migration left no policy behind.
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_policies WHERE policyname LIKE '%backfill%'")
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(left, 0);
}

/// `?sort=due`: late refunds first (longest late first), then the next due
/// day, then open ones without a day, then finished ones newest first,
/// paged with `after` like the default order.
#[tokio::test]
async fn the_list_sorts_by_due_day_page_by_page() {
    let h = household().await;
    let app = &h.app;
    h.app.clock.set(
        chrono::DateTime::parse_from_rfc3339("2026-12-14T10:00:00+01:00")
            .unwrap()
            .with_timezone(&chrono::Utc),
    );
    let (token, home) = (h.editor_token.as_str(), h.home);
    let make = |title: &'static str, extra: Value| async move {
        let mut body = json!({ "title": title });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        case_id(&created(app, token, home, body).await)
    };
    let no_day = make("No day", json!({})).await;
    let drop_soon = make("Drop soon", json!({ "drop_off_by": "2026-12-16" })).await;
    let drop_later = make("Drop later", json!({ "drop_off_by": "2026-12-30" })).await;
    // Dropped off: refund due 14 days after the request.
    let drop = |id: Uuid, day: &'static str| async move {
        let r = act(
            app,
            token,
            Method::POST,
            &format!("/cases/{id}/drop-off"),
            1,
            Some(json!({ "dropped_off_on": day })),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        r.value()
    };
    let very_late = make("Very late", json!({ "requested_on": "2026-11-01" })).await;
    drop(very_late, "2026-11-02").await;
    let late = make("Late", json!({ "requested_on": "2026-11-25" })).await;
    drop(late, "2026-11-26").await;
    let due_soon = make("Due soon", json!({ "requested_on": "2026-12-05" })).await;
    drop(due_soon, "2026-12-06").await;
    let done = make("Done", json!({})).await;
    let cancelled = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{done}/cancel"),
        1,
        Some(json!({})),
    )
    .await;
    assert_eq!(cancelled.status, StatusCode::OK, "{}", cancelled.text());

    let mut order = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let mut path = "/cases?status=all&sort=due&limit=2".to_owned();
        if let Some(a) = &after {
            path.push_str(&format!("&after={a}"));
        }
        let page = app.get_as(&api(&path), &h.viewer_token).await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.text());
        let page = page.value();
        for item in page["items"].as_array().unwrap() {
            order.push(item["id"].as_str().unwrap().parse::<Uuid>().unwrap());
        }
        match page["next_after"].as_str() {
            Some(next) => after = Some(next.to_owned()),
            None => break,
        }
    }
    assert_eq!(
        order,
        vec![
            very_late, late, drop_soon, due_soon, drop_later, no_day, done
        ],
    );
    // Each case says what the person asking can do with it: the editor
    // everything the state allows, the viewer nothing.
    for (token, viewer) in [(&h.editor_token, false), (&h.viewer_token, true)] {
        let page = app
            .get_as(&api("/cases?status=all&sort=due"), token)
            .await
            .value();
        let actions = |id: Uuid| -> Vec<String> {
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["id"] == id.to_string())
                .unwrap()["actions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap().to_owned())
                .collect()
        };
        if viewer {
            for id in [no_day, late, done] {
                assert!(actions(id).is_empty(), "{:?}", actions(id));
            }
        } else {
            assert_eq!(actions(no_day), ["drop_off", "refund", "cancel"]);
            assert_eq!(actions(late), ["refund", "dispute", "cancel"]);
            assert_eq!(actions(done), ["reopen"]);
        }
    }
}

/// `sort=due` pages continue where the last page ended, even when the case
/// it ended on moves (dropped off: a later day) or leaves the list
/// (cancelled) before the next page: nothing in between is skipped.
#[tokio::test]
async fn due_pages_continue_after_the_last_case_moves() {
    let h = household().await;
    let app = &h.app;
    h.app.clock.set(
        chrono::DateTime::parse_from_rfc3339("2026-12-14T10:00:00+01:00")
            .unwrap()
            .with_timezone(&chrono::Utc),
    );
    let token = h.editor_token.as_str();
    let mut ids = Vec::new();
    for (title, day) in [
        ("A", "2026-12-15"),
        ("B", "2026-12-16"),
        ("C", "2026-12-18"),
        ("D", "2026-12-20"),
        ("E", "2026-12-22"),
    ] {
        let made = created(
            app,
            token,
            h.home,
            json!({ "title": title, "drop_off_by": day }),
        )
        .await;
        ids.push(case_id(&made));
    }
    let [a, b, c, d, e] = ids[..] else {
        unreachable!()
    };
    let page = |after: Option<String>| async move {
        let mut path = "/cases?status=open&sort=due&limit=2".to_owned();
        if let Some(after) = after {
            path.push_str(&format!("&after={after}"));
        }
        let page = app.get_as(&api(&path), token).await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.text());
        let page = page.value();
        let items: Vec<Uuid> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().parse().unwrap())
            .collect();
        (items, page["next_after"].as_str().map(str::to_owned))
    };

    let (first, next) = page(None).await;
    assert_eq!(first, [a, b]);
    // The person drops B off, the last row they see: its next day is now
    // the refund, on 28 December.
    let dropped = act(
        app,
        token,
        Method::POST,
        &format!("/cases/{b}/drop-off"),
        1,
        Some(json!({ "dropped_off_on": "2026-12-14" })),
    )
    .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.text());
    assert_eq!(dropped.value()["case"]["refund_due_on"], "2026-12-28");
    let (second, next) = page(next).await;
    assert_eq!(second, [c, d]);
    // And cancels D: it leaves the open list.
    let cancelled = act(
        app,
        token,
        Method::POST,
        &format!("/cases/{d}/cancel"),
        1,
        Some(json!({})),
    )
    .await;
    assert_eq!(cancelled.status, StatusCode::OK, "{}", cancelled.text());
    let (third, next) = page(next).await;
    // E is still there; B comes again at its new place.
    assert_eq!(third, [e, b]);
    assert_eq!(next, None);

    // A bare id is no place in the due order, and a due place no id: start
    // again.
    for path in [
        format!("/cases?sort=due&after={a}"),
        format!("/cases?sort=id&after={}", page(None).await.1.unwrap()),
        "/cases?sort=due&after=due.9.0.x".to_owned(),
    ] {
        let refused = app.get_as(&api(&path), token).await;
        assert_problem(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
        assert_eq!(refused.value()["reason"], "returns.list_restart", "{path}");
    }
}

/// `actions` is what the person asking may do: the state table, their
/// permissions and their role in the space, as the server checks them.
#[tokio::test]
async fn actions_are_what_the_person_asking_may_do() {
    let h = household().await;
    let app = &h.app;
    let made = imported(app, &h.editor_token, h.home, "actions").await;
    let id = case_id(&made);
    // An editor of Home who may change returns but not print them, and one
    // who may print them but not change them.
    let writer = app.db.user("Frank").await;
    let printer = app.db.user("Gina").await;
    for (person, permissions) in [
        (&writer, &["returns.read", "returns.write"][..]),
        (
            &printer,
            &["returns.read", "returns.print", "printing.print"][..],
        ),
    ] {
        app.db
            .add_member(h.home, person.id, thuis_kernel::SpaceRole::Editor, None)
            .await;
        for permission in permissions {
            app.db.grant_permission(person.id, permission).await;
        }
    }
    let writer_token = app.db.session(writer.id).await;
    let printer_token = app.db.session(printer.id).await;
    let everything = vec!["drop_off", "refund", "cancel", "print"];
    for (token, wanted) in [
        (&h.admin_token, everything.clone()),
        (&h.owner_token, everything.clone()),
        (&h.editor_token, everything),
        (&h.viewer_token, vec![]),
        (&writer_token, vec!["drop_off", "refund", "cancel"]),
        (&printer_token, vec!["print"]),
    ] {
        let detail = get_case(&h, token, id).await;
        assert_eq!(detail["case"]["actions"], json!(wanted), "the case");
        let list = app
            .get_as(&api("/cases?status=open&sort=due"), token)
            .await
            .value();
        let listed = list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id.to_string())
            .unwrap();
        assert_eq!(listed["actions"], json!(wanted), "the list");
    }
    // And the server refuses what is not offered.
    for token in [&h.viewer_token, &printer_token] {
        let refused = act(
            app,
            token,
            Method::POST,
            &format!("/cases/{id}/drop-off"),
            version(&made),
            Some(json!({})),
        )
        .await;
        assert_problem(&refused, StatusCode::FORBIDDEN, "forbidden");
    }
    let refused = print(app, &writer_token, id, Some("writer-1"), json!({})).await;
    assert_problem(&refused, StatusCode::FORBIDDEN, "forbidden");
    // In their own personal space the viewer of Home may do it all.
    let mine = created(app, &h.viewer_token, h.viewer.personal_space, json!({})).await;
    assert_eq!(
        mine["case"]["actions"],
        json!(["drop_off", "refund", "cancel"])
    );
}
