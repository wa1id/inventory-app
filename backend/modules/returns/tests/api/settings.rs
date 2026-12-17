//! The money waiting, the manifest entry, the OpenAPI document and the
//! events open apps receive.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use thuis_testkit::TestApp;
use thuis_testkit::areas::events::SseReader;
use uuid::Uuid;

use crate::common::*;

/// `GET /summary` with this query, as `token`: 200 and its body.
async fn summary_of(app: &TestApp, token: &str, query: &str) -> Value {
    let response = app.get_as(&api(&format!("/summary{query}")), token).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.value()
}

/// A new return in `space` with this refund amount (or none); its detail.
async fn waiting(h: &Household, space: Uuid, cents: Option<i64>) -> Value {
    let made = new_case(&h.app, &h.editor_token, space).await;
    let Some(cents) = cents else {
        return made;
    };
    let edited = act(
        &h.app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{}", case_id(&made)),
        version(&made),
        Some(json!({ "expected_amount_cents": cents })),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text());
    edited.value()
}

/// The refunds still to come per currency: a return whose refund came, or
/// that was deleted, counts no more; one without an amount is counted
/// apart; an amount of zero is an amount.
#[tokio::test]
async fn money_waiting_per_currency_and_space() {
    let h = household().await;
    let app = &h.app;
    let nothing = json!({ "totals": [], "waiting_cases": 0, "cases_without_amount": 0 });
    assert_eq!(summary_of(app, &h.editor_token, "").await, nothing);
    // Home: 50 euro, one without an amount, one of zero, one whose refund
    // came and one deleted.
    waiting(&h, h.home, Some(5000)).await;
    waiting(&h, h.home, None).await;
    waiting(&h, h.home, Some(0)).await;
    let came = waiting(&h, h.home, Some(2500)).await;
    let received = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{}", case_id(&came)),
        version(&came),
        Some(json!({ "refund_received": true })),
    )
    .await;
    assert_eq!(received.status, StatusCode::OK, "{}", received.text());
    let gone = waiting(&h, h.home, Some(9900)).await;
    let deleted = act(
        app,
        &h.editor_token,
        Method::DELETE,
        &format!("/cases/{}", case_id(&gone)),
        version(&gone),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    // Bob's own space: 10 dollars (only an older row can have another
    // currency).
    let dollars = waiting(&h, h.editor.personal_space, Some(1000)).await;
    sqlx::query("UPDATE returns.cases SET currency = 'USD' WHERE id = $1")
        .bind(case_id(&dollars))
        .execute(app.db.superuser())
        .await
        .unwrap();

    let home = json!({
        "totals": [{ "currency": "EUR", "waiting_cents": 5000 }],
        "waiting_cases": 3,
        "cases_without_amount": 1,
    });
    let mine = json!({
        "totals": [{ "currency": "USD", "waiting_cents": 1000 }],
        "waiting_cases": 1,
        "cases_without_amount": 0,
    });
    assert_eq!(
        summary_of(app, &h.editor_token, "").await,
        json!({
            "totals": [
                { "currency": "EUR", "waiting_cents": 5000 },
                { "currency": "USD", "waiting_cents": 1000 },
            ],
            "waiting_cases": 4,
            "cases_without_amount": 1,
        })
    );
    assert_eq!(
        summary_of(app, &h.editor_token, "?scope=shared").await,
        home
    );
    assert_eq!(
        summary_of(app, &h.editor_token, &format!("?space_id={}", h.home)).await,
        home
    );
    assert_eq!(
        summary_of(
            app,
            &h.editor_token,
            &format!("?space_id={}", h.editor.personal_space)
        )
        .await,
        mine
    );
    // The viewer, in Home too, gets the same figures for it.
    assert_eq!(summary_of(app, &h.viewer_token, "").await, home);

    // Outside the scope: zeros, and an empty page from the case list.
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
    // Someone without the returns permission: refused.
    let plain = app.get_as(&api("/summary"), &h.plain_token).await;
    assert_problem(&plain, StatusCode::FORBIDDEN, "forbidden");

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
        "returns_case_get",
        "returns_case_update",
        "returns_case_delete",
        "returns_case_restore",
        "returns_case_print",
        "returns_print_list",
        "returns_print_find",
        "returns_label_create",
        "returns_label_get",
        "returns_label_crop_set",
        "returns_label_page_preview",
        "returns_label_page_suggestion",
        "returns_label_preview",
        "returns_template_create",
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
        "ReturnsCaseUpdate",
        "ReturnsCaseFilter",
        "ReturnsLabel",
        "ReturnsPrintResult",
        "ReturnsSummary",
        "ReturnsTemplateCreate",
    ] {
        assert!(schemas.contains_key(name), "{name}");
    }
    for name in [
        "ReturnsStatus",
        "ReturnsCarrier",
        "ReturnsShop",
        "ReturnsTimelineEntry",
        "ReturnsCaseCreate",
        "ReturnsCaseSort",
        "ReturnsReceipt",
        "ReturnsSpaceSummary",
        "ReturnsTemplateUpdate",
    ] {
        assert!(!schemas.contains_key(name), "{name}");
    }
    let case = &schemas["ReturnsCase"]["properties"];
    assert!(case.get("refund_received_on").is_some(), "{case}");
    assert!(case.get("status").is_none(), "{case}");
    let label = &schemas["ReturnsLabel"]["properties"];
    assert!(label.get("has_saved_position").is_some(), "{label}");
    assert!(label.get("fields").is_none(), "{label}");
    // The list is filtered, not sorted or by status.
    let params: Vec<&str> = doc["paths"]["/api/v1/returns/cases"]["get"]["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(params.contains(&"filter"), "{params:?}");
    assert!(
        !params.contains(&"status") && !params.contains(&"sort"),
        "{params:?}"
    );
}

#[tokio::test]
async fn open_apps_hear_about_changes() {
    let h = household().await;
    let mut stream = SseReader::open(&h.app, &h.viewer_token, None).await;
    let made = new_case(&h.app, &h.editor_token, h.home).await;
    let id = case_id(&made).to_string();
    let mut seen = Vec::new();
    while let Some(frame) = stream.next_event(Duration::from_secs(10)).await {
        let event = frame.json();
        let kind = frame.event.clone().unwrap_or_default();
        seen.push(kind.clone());
        if kind == "returns.case.created" {
            assert_eq!(event["entity_id"], id);
            assert_eq!(
                event["payload"],
                json!({ "id": id, "version": made["case"]["version"] })
            );
            return;
        }
    }
    panic!("no returns.case.created event; saw {seen:?}");
}
