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
