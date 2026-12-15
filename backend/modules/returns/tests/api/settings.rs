//! Shops, templates, money waiting, the manifest entry, the OpenAPI
//! document and the events open apps receive.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use thuis_testkit::TestApp;
use thuis_testkit::areas::events::SseReader;
use uuid::Uuid;

use crate::common::*;

#[tokio::test]
async fn shops_are_unique_by_name_and_keep_their_cases() {
    let h = household().await;
    let app = &h.app;
    let made = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.home, "name": "Décathlon", "refund_days": 30 })),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.text());
    assert_eq!(made.header("etag"), Some("\"1\""));
    let shop = made.value();
    assert_eq!(shop["effective_refund_days"], 30);
    assert_eq!(shop["open_cases"], 0);
    let id = shop["id"].as_str().unwrap().to_owned();
    let twin = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.home, "name": "DECATHLON" })),
        )
        .await;
    assert_problem(&twin, StatusCode::CONFLICT, "conflict");
    assert_eq!(
        twin.value()["detail"],
        "A shop with this name already exists."
    );
    let other = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.home, "name": "Zara", "drop_off_days": 30 })),
        )
        .await
        .value();
    let renamed = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/shops/{}", other["id"].as_str().unwrap()),
        1,
        Some(json!({ "name": "decathlon" })),
    )
    .await;
    assert_problem(&renamed, StatusCode::CONFLICT, "conflict");
    for body in [
        json!({ "refund_days": 400 }),
        json!({ "refund_days": 10, "clear": ["refund_days"] }),
        json!({ "name": "" }),
    ] {
        let response = act(
            app,
            &h.editor_token,
            Method::PATCH,
            &format!("/shops/{id}"),
            1,
            Some(body),
        )
        .await;
        assert_problem(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }

    created(
        app,
        &h.editor_token,
        h.home,
        json!({ "shop_name": "decathlon" }),
    )
    .await;
    let list = app.get_as(&api("/shops"), &h.viewer_token).await.value();
    let first = &list["items"][0];
    assert_eq!(first["name"], "Décathlon");
    assert_eq!(first["open_cases"], 1);
    let cleared = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/shops/{id}"),
        1,
        Some(json!({ "clear": ["refund_days"] })),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.text());
    assert!(cleared.value()["refund_days"].is_null());
    assert_eq!(cleared.value()["effective_refund_days"], 14);
    let deleted = act(
        app,
        &h.editor_token,
        Method::DELETE,
        &format!("/shops/{id}"),
        2,
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let cases = app.get_as(&api("/cases"), &h.viewer_token).await.value();
    assert_eq!(cases["items"][0]["shop"]["name"], "Décathlon");
    let list = app.get_as(&api("/shops"), &h.viewer_token).await.value();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    // The name is free again.
    let again = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.home, "name": "Decathlon" })),
        )
        .await;
    assert_eq!(again.status, StatusCode::CREATED, "{}", again.text());
}

#[tokio::test]
async fn templates_are_renamed_moved_between_shops_and_deleted() {
    let h = household().await;
    let app = &h.app;
    let case = imported(app, &h.editor_token, h.home, "tpl").await;
    let label = label_id(&case);
    let template = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(&h.editor_token),
            Some(&json!({ "label_id": label, "name": "  ", "shop_name": "Zara" })),
        )
        .await;
    assert_problem(&template, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let template = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(&h.editor_token),
            Some(&json!({ "label_id": label, "name": "Zara A6", "shop_name": "Zara" })),
        )
        .await
        .value();
    assert_eq!(template["shop"]["name"], "Zara");
    let id = template["id"].as_str().unwrap().to_owned();
    let path = format!("/templates/{id}");
    let both = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &path,
        1,
        Some(json!({ "shop_name": "x", "clear": ["shop"] })),
    )
    .await;
    assert_problem(&both, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let moved = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &path,
        1,
        Some(json!({ "name": "Zalando A6", "shop_name": "Zalando" })),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text());
    assert_eq!(moved.header("etag"), Some("\"2\""));
    assert_eq!(moved.value()["shop"]["name"], "Zalando");
    let cleared = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &path,
        2,
        Some(json!({ "clear": ["shop"] })),
    )
    .await;
    assert!(cleared.value()["shop"].is_null());
    let stale = act(app, &h.editor_token, Method::DELETE, &path, 1, None).await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let deleted = act(app, &h.editor_token, Method::DELETE, &path, 3, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let list = app
        .get_as(&api("/templates"), &h.viewer_token)
        .await
        .value();
    assert!(list["items"].as_array().unwrap().is_empty());
    // The next import is suggested again.
    let next = imported(app, &h.editor_token, h.home, "tpl2").await;
    assert_eq!(next["label"]["crop"]["source"], "suggested");
}

#[tokio::test]
async fn money_waiting_per_currency_and_space() {
    let h = household().await;
    let app = &h.app;
    created(
        app,
        &h.editor_token,
        h.home,
        json!({ "expected_amount_cents": 5000 }),
    )
    .await;
    let late = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "expected_amount_cents": 2500, "requested_on": "2026-11-01" }),
    )
    .await;
    act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{}/drop-off", case_id(&late)),
        1,
        Some(json!({ "dropped_off_on": "2026-11-02" })),
    )
    .await;
    created(
        app,
        &h.editor_token,
        h.editor.personal_space,
        json!({ "expected_amount_cents": 1000, "currency": "USD", "drop_off_by": "2026-12-14" }),
    )
    .await;
    created(app, &h.editor_token, h.editor.personal_space, json!({})).await;

    let summary = app.get_as(&api("/summary"), &h.editor_token).await;
    assert_eq!(summary.status, StatusCode::OK, "{}", summary.text());
    let summary = summary.value();
    assert_eq!(summary["open_cases"], 4);
    assert_eq!(summary["overdue_cases"], 1);
    assert_eq!(summary["to_drop_off"], 3);
    assert_eq!(summary["drop_off_soon"], 1);
    assert_eq!(summary["next_drop_off_by"], "2026-12-14");
    assert_eq!(summary["cases_without_amount"], 1);
    assert_eq!(
        summary["totals"],
        json!([
            { "currency": "EUR", "waiting_cents": 7500, "overdue_cents": 2500 },
            { "currency": "USD", "waiting_cents": 1000, "overdue_cents": 0 },
        ])
    );
    assert_eq!(summary["spaces"][0]["kind"], "personal");
    assert_eq!(summary["spaces"][0]["open_cases"], 2);
    assert_eq!(summary["spaces"][1]["kind"], "shared");
    assert_eq!(summary["spaces"][1]["space_id"], h.home.to_string());
    let shared = app
        .get_as(&api("/summary?scope=shared"), &h.editor_token)
        .await
        .value();
    assert_eq!(shared["open_cases"], 2);
    // The viewer sees Home only.
    let viewer = app.get_as(&api("/summary"), &h.viewer_token).await.value();
    assert_eq!(viewer["open_cases"], 2);
}

/// `GET /summary` with this query, as `token`: 200 and its body.
async fn summary_of(app: &TestApp, token: &str, query: &str) -> Value {
    let response = app.get_as(&api(&format!("/summary{query}")), token).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.value()
}

/// `?space_id=`: every figure describes that one space. A space outside the
/// caller's scope (not theirs to see, not in the `scope` asked for, or
/// unknown) counts nothing, as the case list shows nothing for it.
#[tokio::test]
async fn money_waiting_of_one_space() {
    let h = household().await;
    let app = &h.app;
    // Home: a refund that is late, and a case without an amount.
    let late = created(
        app,
        &h.editor_token,
        h.home,
        json!({ "expected_amount_cents": 2500, "requested_on": "2026-11-01" }),
    )
    .await;
    act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{}/drop-off", case_id(&late)),
        1,
        Some(json!({ "dropped_off_on": "2026-11-02" })),
    )
    .await;
    created(app, &h.editor_token, h.home, json!({})).await;
    // Bob's own space: two to drop off, one of them soon.
    created(
        app,
        &h.editor_token,
        h.editor.personal_space,
        json!({ "expected_amount_cents": 1000, "currency": "USD", "drop_off_by": "2026-12-14" }),
    )
    .await;
    created(
        app,
        &h.editor_token,
        h.editor.personal_space,
        json!({ "expected_amount_cents": 4000, "drop_off_by": "2026-12-30" }),
    )
    .await;

    let both = summary_of(app, &h.editor_token, "").await;
    assert_eq!(both["open_cases"], 4);
    assert_eq!(both["spaces"].as_array().unwrap().len(), 2);

    let home = summary_of(app, &h.editor_token, &format!("?space_id={}", h.home)).await;
    assert_eq!(
        home,
        json!({
            "totals": [{ "currency": "EUR", "waiting_cents": 2500, "overdue_cents": 2500 }],
            "open_cases": 2,
            "overdue_cases": 1,
            "to_drop_off": 1,
            "drop_off_soon": 0,
            "next_drop_off_by": null,
            "cases_without_amount": 1,
            "spaces": [{
                "space_id": h.home,
                "kind": "shared",
                "totals": [{ "currency": "EUR", "waiting_cents": 2500, "overdue_cents": 2500 }],
                "open_cases": 2,
                "overdue_cases": 1,
                "cases_without_amount": 1,
            }],
        })
    );
    let mine = summary_of(
        app,
        &h.editor_token,
        &format!("?space_id={}", h.editor.personal_space),
    )
    .await;
    assert_eq!(
        mine,
        json!({
            "totals": [
                { "currency": "EUR", "waiting_cents": 4000, "overdue_cents": 0 },
                { "currency": "USD", "waiting_cents": 1000, "overdue_cents": 0 },
            ],
            "open_cases": 2,
            "overdue_cases": 0,
            "to_drop_off": 2,
            "drop_off_soon": 1,
            "next_drop_off_by": "2026-12-14",
            "cases_without_amount": 0,
            "spaces": [{
                "space_id": h.editor.personal_space,
                "kind": "personal",
                "totals": [
                    { "currency": "EUR", "waiting_cents": 4000, "overdue_cents": 0 },
                    { "currency": "USD", "waiting_cents": 1000, "overdue_cents": 0 },
                ],
                "open_cases": 2,
                "overdue_cases": 0,
                "cases_without_amount": 0,
            }],
        })
    );
    // The viewer, in Home too, gets the same figures for it.
    let viewer = summary_of(app, &h.viewer_token, &format!("?space_id={}", h.home)).await;
    assert_eq!(viewer, home);

    // Outside the scope: zeros, and an empty page from the case list.
    let nothing = json!({
        "totals": [],
        "open_cases": 0,
        "overdue_cases": 0,
        "to_drop_off": 0,
        "drop_off_soon": 0,
        "next_drop_off_by": null,
        "cases_without_amount": 0,
        "spaces": [],
    });
    let unknown = Uuid::now_v7();
    for (who, token, query) in [
        // Not a member of Home.
        (
            "outsider",
            &h.outsider_token,
            format!("space_id={}", h.home),
        ),
        // Someone else's personal space.
        (
            "viewer",
            &h.viewer_token,
            format!("space_id={}", h.editor.personal_space),
        ),
        // Their own space, but not in the scope asked for.
        (
            "editor",
            &h.editor_token,
            format!("scope=shared&space_id={}", h.editor.personal_space),
        ),
        // The admin's default scope leaves out other people's spaces.
        (
            "admin",
            &h.admin_token,
            format!("space_id={}", h.editor.personal_space),
        ),
        // No such space.
        ("editor", &h.editor_token, format!("space_id={unknown}")),
    ] {
        let summary = summary_of(app, token, &format!("?{query}")).await;
        assert_eq!(summary, nothing, "{who} ?{query}");
        let list = app.get_as(&api(&format!("/cases?{query}")), token).await;
        assert_eq!(
            list.status,
            StatusCode::OK,
            "{who} ?{query}: {}",
            list.text()
        );
        assert_eq!(list.value()["items"], json!([]), "{who} ?{query}");
    }
    // With `scope=all` the admin sees that space.
    let admin = summary_of(
        app,
        &h.admin_token,
        &format!("?scope=all&space_id={}", h.editor.personal_space),
    )
    .await;
    assert_eq!(admin, mine);

    // Not an id: 422, as for the list.
    for path in ["/summary?space_id=home", "/cases?space_id=home"] {
        let bad = app.get_as(&api(path), &h.editor_token).await;
        assert_problem(&bad, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
}

#[tokio::test]
async fn the_tab_shows_for_people_with_a_returns_permission() {
    let h = household().await;
    let me = h.app.get_as("/api/v1/me", &h.editor_token).await.value();
    let tab = me["modules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["key"] == "returns")
        .unwrap()
        .clone();
    assert_eq!(tab["title"], "Retouren");
    assert_eq!(tab["icon"], "shippingbox.and.arrow.backward");
    assert_eq!(tab["order"], 20);
    assert_eq!(tab["home_card"], true);
    let plain = h.app.get_as("/api/v1/me", &h.plain_token).await.value();
    assert!(
        plain["modules"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["key"] != "returns")
    );
}

#[tokio::test]
async fn the_openapi_document_names_every_operation() {
    let h = household().await;
    let doc = h.app.get("/api/openapi.json").await.value();
    let mut ids = BTreeSet::new();
    for (path, item) in doc["paths"].as_object().unwrap() {
        if !path.starts_with("/api/v1/returns/") {
            continue;
        }
        for (_, op) in item.as_object().unwrap() {
            if let Some(id) = op.get("operationId") {
                ids.insert(id.as_str().unwrap().to_owned());
            }
        }
    }
    let expected: BTreeSet<String> = [
        "returns_case_list",
        "returns_case_import",
        "returns_case_create",
        "returns_case_get",
        "returns_case_update",
        "returns_case_delete",
        "returns_case_restore",
        "returns_case_drop_off",
        "returns_case_refund",
        "returns_case_dispute",
        "returns_case_cancel",
        "returns_case_reopen",
        "returns_case_receipt_set",
        "returns_case_receipt_delete",
        "returns_case_timeline",
        "returns_case_print",
        "returns_print_list",
        "returns_print_find",
        "returns_label_create",
        "returns_label_get",
        "returns_label_crop_set",
        "returns_label_page_preview",
        "returns_label_page_suggestion",
        "returns_label_preview",
        "returns_template_list",
        "returns_template_create",
        "returns_template_update",
        "returns_template_delete",
        "returns_shop_list",
        "returns_shop_create",
        "returns_shop_update",
        "returns_shop_delete",
        "returns_summary_get",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(ids, expected);
    let schemas = doc["components"]["schemas"].as_object().unwrap();
    for name in [
        "ReturnsCase",
        "ReturnsCaseDetail",
        "ReturnsLabel",
        "ReturnsPrintResult",
        "ReturnsSummary",
        "ReturnsTimelineEntry",
    ] {
        assert!(schemas.contains_key(name), "{name}");
    }
}

#[tokio::test]
async fn open_apps_hear_about_changes() {
    let h = household().await;
    let mut stream = SseReader::open(&h.app, &h.viewer_token, None).await;
    let made = created(&h.app, &h.editor_token, h.home, json!({})).await;
    let id = case_id(&made).to_string();
    let mut seen = Vec::new();
    while let Some(frame) = stream.next_event(Duration::from_secs(10)).await {
        let event = frame.json();
        let kind = frame.event.clone().unwrap_or_default();
        seen.push(kind.clone());
        if kind == "returns.case.created" {
            assert_eq!(event["entity_id"], id);
            assert_eq!(event["payload"]["status"], "imported");
            assert_eq!(event["payload"]["version"], 1);
            return;
        }
    }
    panic!("no returns.case.created event; saw {seen:?}");
}
