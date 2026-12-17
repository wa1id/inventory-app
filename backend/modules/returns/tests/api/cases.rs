//! Cases: read, list (waiting or all, newest first, page by page), the
//! note, the refund amount and the refund-received mark, delete and
//! restore, what each person may do, and the routes that are gone.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};
use thuis_testkit::TestResponse;
use uuid::Uuid;

use crate::common::*;

async fn get_case(h: &Household, token: &str, id: Uuid) -> Value {
    let response = h.app.get_as(&api(&format!("/cases/{id}")), token).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.value()
}

/// `PATCH /cases/{id}` with `If-Match: version`.
async fn patch(h: &Household, token: &str, id: Uuid, version: i32, body: Value) -> TestResponse {
    act(
        &h.app,
        token,
        Method::PATCH,
        &format!("/cases/{id}"),
        version,
        Some(body),
    )
    .await
}

/// `GET /cases{query}` as `token`: 200 and its body.
async fn list(h: &Household, token: &str, query: &str) -> Value {
    let response = h.app.get_as(&api(&format!("/cases{query}")), token).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    response.value()
}

fn ids(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_return_is_read_and_its_note_and_amount_edited() {
    let h = household().await;
    let app = &h.app;
    let made = new_case(app, &h.editor_token, h.home).await;
    let id = case_id(&made);
    let case = &made["case"];
    let keys: Vec<&str> = case
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut wanted = vec![
        "id",
        "space_id",
        "title",
        "notes",
        "expected_amount_cents",
        "currency",
        "refund_received_on",
        "printed_at",
        "label_id",
        "last_print",
        "last_print_current",
        "actions",
        "created_by",
        "created_at",
        "updated_at",
        "deleted_at",
        "version",
    ];
    let mut keys = keys;
    keys.sort_unstable();
    wanted.sort_unstable();
    assert_eq!(keys, wanted);

    let read = app
        .get_as(&api(&format!("/cases/{id}")), &h.viewer_token)
        .await;
    assert_eq!(read.status, StatusCode::OK);
    let version = version(&read.value());
    assert_eq!(read.header("etag"), Some(format!("\"{version}\"").as_str()));

    // Edits need the version.
    let missing = app
        .send(
            Method::PATCH,
            &api(&format!("/cases/{id}")),
            Some(&h.editor_token),
            Some(&json!({ "notes": "Coat" })),
        )
        .await;
    assert_problem(
        &missing,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
    );
    let edited = patch(
        &h,
        &h.editor_token,
        id,
        version,
        json!({ "notes": "  Winter coat, size M\nThe blue one \n", "expected_amount_cents": 8995 }),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text());
    assert_eq!(
        edited.header("etag"),
        Some(format!("\"{}\"", version + 1).as_str())
    );
    let edited = edited.value();
    assert_eq!(edited["case"]["notes"], "Winter coat, size M\nThe blue one");
    assert_eq!(edited["case"]["expected_amount_cents"], 8995);
    assert_eq!(edited["case"]["version"], version + 1);
    assert_eq!(edited["case"]["title"], made["case"]["title"]);
    let stale = patch(&h, &h.editor_token, id, version, json!({ "notes": "Old" })).await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );

    // Nothing to change: the same version, nothing written.
    let audits = audits_of(app, id).await.len();
    let events = events_of(app, id).await.len();
    for body in [
        json!({}),
        json!({ "notes": "Winter coat, size M\nThe blue one", "expected_amount_cents": 8995 }),
        json!({ "refund_received": false }),
    ] {
        let same = patch(&h, &h.editor_token, id, version + 1, body.clone()).await;
        assert_eq!(same.status, StatusCode::OK, "{body}: {}", same.text());
        assert_eq!(same.value()["case"]["version"], version + 1, "{body}");
    }
    assert_eq!(audits_of(app, id).await.len(), audits);
    assert_eq!(events_of(app, id).await.len(), events);

    // An amount of zero is an amount; clearing takes it away.
    let zero = patch(
        &h,
        &h.editor_token,
        id,
        version + 1,
        json!({ "expected_amount_cents": 0, "clear": ["notes"] }),
    )
    .await
    .value();
    assert_eq!(zero["case"]["expected_amount_cents"], 0);
    assert!(zero["case"]["notes"].is_null());
    // Only spaces and line breaks: no note.
    let blank = patch(
        &h,
        &h.editor_token,
        id,
        version + 2,
        json!({ "notes": " \n ", "clear": ["expected_amount_cents"] }),
    )
    .await
    .value();
    assert!(blank["case"]["notes"].is_null());
    assert!(blank["case"]["expected_amount_cents"].is_null());
    assert_eq!(blank["case"]["version"], version + 3);

    // What was recorded: the fields that changed, in a fixed order.
    let updated: Vec<Value> = audits_of(app, id)
        .await
        .into_iter()
        .filter(|(action, _)| action == "returns.case.updated")
        .map(|(_, details)| details["fields"].clone())
        .collect();
    assert_eq!(
        updated,
        [
            json!(["notes", "expected_amount_cents"]),
            json!(["notes", "expected_amount_cents"]),
            json!(["expected_amount_cents"]),
        ]
    );
    let events = events_of(app, id).await;
    let last = events.last().unwrap();
    assert_eq!(last.0, "returns.case.updated");
    assert_eq!(last.1, json!({ "id": id, "version": version + 3 }));
}

#[tokio::test]
async fn bad_changes_are_refused_with_reasons() {
    let h = household().await;
    let made = new_case(&h.app, &h.editor_token, h.home).await;
    let id = case_id(&made);
    let version = version(&made);
    // 2000 characters (not bytes) is the most a note may have.
    let longest = "é".repeat(2000);
    let fits = patch(
        &h,
        &h.editor_token,
        id,
        version,
        json!({ "notes": longest }),
    )
    .await;
    assert_eq!(fits.status, StatusCode::OK, "{}", fits.text());
    let version = version + 1;
    for (body, reason, field) in [
        (
            json!({ "notes": "é".repeat(2001) }),
            "returns.too_long",
            "notes",
        ),
        (
            json!({ "expected_amount_cents": -1 }),
            "returns.amount_negative",
            "expected_amount_cents",
        ),
        (
            json!({ "notes": "x", "clear": ["notes"] }),
            "returns.set_and_cleared",
            "notes",
        ),
        (
            json!({ "expected_amount_cents": 5, "clear": ["expected_amount_cents"] }),
            "returns.set_and_cleared",
            "expected_amount_cents",
        ),
    ] {
        let refused = patch(&h, &h.editor_token, id, version, body.clone()).await;
        assert_problem(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
        let problem = refused.value();
        assert_eq!(problem["reason"], reason, "{body}");
        assert_eq!(problem["params"]["field"], field, "{body}");
        if reason == "returns.too_long" {
            assert_eq!(problem["params"]["max"], "2000");
        }
    }
    // What the old app sent is not understood any more.
    for body in [
        json!({ "title": "Lamp" }),
        json!({ "shop_name": "Zara" }),
        json!({ "clear": ["shop"] }),
        json!({ "refund_received": "yes" }),
    ] {
        let refused = patch(&h, &h.editor_token, id, version, body.clone()).await;
        assert_eq!(
            refused.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {}",
            refused.text()
        );
    }
    assert_eq!(
        get_case(&h, &h.viewer_token, id).await["case"]["version"],
        version
    );
}

#[tokio::test]
async fn the_refund_received_mark_is_set_kept_and_undone() {
    let h = household().await;
    let app = &h.app;
    let made = new_case(app, &h.editor_token, h.home).await;
    let id = case_id(&made);
    let v = version(&made);
    let received = patch(
        &h,
        &h.editor_token,
        id,
        v,
        json!({ "refund_received": true }),
    )
    .await;
    assert_eq!(received.status, StatusCode::OK, "{}", received.text());
    let received = received.value();
    // Today in Brussels.
    assert_eq!(received["case"]["refund_received_on"], "2026-12-13");
    assert_eq!(received["case"]["version"], v + 1);
    // Set again a day later: the day it came stays, nothing changes.
    app.clock.advance(chrono::Duration::days(1));
    let again = patch(
        &h,
        &h.editor_token,
        id,
        v + 1,
        json!({ "refund_received": true }),
    )
    .await
    .value();
    assert_eq!(again["case"]["refund_received_on"], "2026-12-13");
    assert_eq!(again["case"]["version"], v + 1);
    // Undone.
    let undone = patch(
        &h,
        &h.editor_token,
        id,
        v + 1,
        json!({ "refund_received": false }),
    )
    .await
    .value();
    assert!(undone["case"]["refund_received_on"].is_null());
    assert_eq!(undone["case"]["version"], v + 2);
    let fields: Vec<Value> = audits_of(app, id)
        .await
        .into_iter()
        .filter(|(action, _)| action == "returns.case.updated")
        .map(|(_, details)| details["fields"].clone())
        .collect();
    assert_eq!(
        fields,
        [json!(["refund_received"]), json!(["refund_received"])]
    );
    // A viewer may not set it.
    let viewer = patch(
        &h,
        &h.viewer_token,
        id,
        v + 2,
        json!({ "refund_received": true }),
    )
    .await;
    assert_problem(&viewer, StatusCode::FORBIDDEN, "forbidden");
}

#[tokio::test]
async fn the_list_shows_waiting_or_all_newest_first_page_by_page() {
    let h = household().await;
    let app = &h.app;
    let first = new_case(app, &h.editor_token, h.home).await;
    let second = new_case(app, &h.editor_token, h.home).await;
    let third = new_case(app, &h.editor_token, h.home).await;
    let id = |detail: &Value| case_id(detail).to_string();
    // The second one's refund came.
    let received = patch(
        &h,
        &h.editor_token,
        case_id(&second),
        version(&second),
        json!({ "refund_received": true }),
    )
    .await;
    assert_eq!(received.status, StatusCode::OK, "{}", received.text());

    let all = list(&h, &h.viewer_token, "").await;
    assert_eq!(ids(&all), [id(&third), id(&second), id(&first)]);
    assert!(all["next_after"].is_null());
    assert_eq!(
        ids(&list(&h, &h.viewer_token, "?filter=all").await),
        ids(&all)
    );
    let waiting = list(&h, &h.viewer_token, "?filter=waiting").await;
    assert_eq!(ids(&waiting), [id(&third), id(&first)]);
    // The list's cases are the detail's.
    assert_eq!(
        all["items"][1],
        get_case(&h, &h.viewer_token, case_id(&second)).await["case"]
    );

    // Page by page.
    let page = list(&h, &h.viewer_token, "?limit=2").await;
    assert_eq!(ids(&page), [id(&third), id(&second)]);
    assert_eq!(page["next_after"], id(&second));
    let rest = list(
        &h,
        &h.viewer_token,
        &format!("?limit=2&after={}", page["next_after"].as_str().unwrap()),
    )
    .await;
    assert_eq!(ids(&rest), [id(&first)]);
    assert!(rest["next_after"].is_null());
    let waiting_page = list(&h, &h.viewer_token, "?filter=waiting&limit=1").await;
    assert_eq!(ids(&waiting_page), [id(&third)]);
    let waiting_rest = list(
        &h,
        &h.viewer_token,
        &format!(
            "?filter=waiting&limit=1&after={}",
            waiting_page["next_after"].as_str().unwrap()
        ),
    )
    .await;
    assert_eq!(ids(&waiting_rest), [id(&first)]);

    // A place in a list that no longer exists (an old app's due order):
    // start again.
    for after in ["2026-12-01~0193a0b0-0000-7000-8000-000000000000", "due"] {
        let restart = app
            .get_as(&api(&format!("/cases?after={after}")), &h.viewer_token)
            .await;
        assert_problem(&restart, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
        assert_eq!(restart.value()["reason"], "returns.list_restart");
        assert_eq!(restart.value()["params"]["field"], "after");
    }
    let refused = app
        .get_as(&api("/cases?filter=open"), &h.viewer_token)
        .await;
    assert_eq!(
        refused.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        refused.text()
    );
    // Only the spaces asked for.
    let mine = new_case(app, &h.editor_token, h.editor.personal_space).await;
    let shared = list(&h, &h.editor_token, "?scope=shared").await;
    assert!(!ids(&shared).contains(&id(&mine)));
    let personal = list(
        &h,
        &h.editor_token,
        &format!("?space_id={}", h.editor.personal_space),
    )
    .await;
    assert_eq!(ids(&personal), [id(&mine)]);
    let viewer = list(&h, &h.viewer_token, "").await;
    assert!(!ids(&viewer).contains(&id(&mine)));
}

#[tokio::test]
async fn deleted_cases_disappear_and_come_back() {
    let h = household().await;
    let app = &h.app;
    let made = new_case(app, &h.editor_token, h.home).await;
    let id = case_id(&made);
    let v = version(&made);
    let path = format!("/cases/{id}");
    let live = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("{path}/restore"),
        v,
        None,
    )
    .await;
    assert_problem(&live, StatusCode::CONFLICT, "conflict");
    assert_eq!(live.value()["reason"], "returns.not_deleted");
    let stale = act(app, &h.editor_token, Method::DELETE, &path, v + 9, None).await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let viewer = act(app, &h.viewer_token, Method::DELETE, &path, v, None).await;
    assert_problem(&viewer, StatusCode::FORBIDDEN, "forbidden");
    let deleted = act(app, &h.editor_token, Method::DELETE, &path, v, None).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = app.get_as(&api(&path), &h.editor_token).await;
    assert_problem(&gone, StatusCode::NOT_FOUND, "not_found");
    assert!(ids(&list(&h, &h.editor_token, "?filter=all").await).is_empty());
    let wrong = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("{path}/restore"),
        v,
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
        v + 1,
        None,
    )
    .await;
    assert_eq!(back.status, StatusCode::OK, "{}", back.text());
    assert_eq!(back.value()["case"]["version"], v + 2);
    assert_eq!(back.value()["label"]["id"], made["label"]["id"]);
    let kinds: Vec<String> = events_of(app, id)
        .await
        .into_iter()
        .map(|(kind, _)| kind)
        .collect();
    assert_eq!(
        kinds,
        [
            "returns.case.created",
            "returns.case.deleted",
            "returns.case.restored"
        ]
    );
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
        version(&detail),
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
    assert!(!gone(other).await, "other files stay");
    let rendered: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM core.files WHERE space_id = $1 AND mime = 'image/png' AND deleted_at IS NULL",
    )
    .bind(h.home)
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
    let made = new_case(app, &h.admin_token, h.home).await;
    let amount = patch(
        &h,
        &h.admin_token,
        case_id(&made),
        version(&made),
        json!({ "expected_amount_cents": 5000 }),
    )
    .await;
    assert_eq!(amount.status, StatusCode::OK, "{}", amount.text());
    let before = app
        .get_as(&api("/summary?scope=all"), &h.admin_token)
        .await
        .value();
    assert_eq!(
        before,
        json!({
            "totals": [{ "currency": "EUR", "waiting_cents": 5000 }],
            "waiting_cases": 1,
            "cases_without_amount": 0,
        })
    );
    sqlx::query("UPDATE core.spaces SET deleted_at = now() WHERE id = $1")
        .bind(h.home)
        .execute(app.db.superuser())
        .await
        .unwrap();
    let after = app
        .get_as(&api("/summary?scope=all"), &h.admin_token)
        .await
        .value();
    assert_eq!(
        after,
        json!({ "totals": [], "waiting_cases": 0, "cases_without_amount": 0 })
    );
    for filter in ["all", "waiting"] {
        let page = list(&h, &h.admin_token, &format!("?scope=all&filter={filter}")).await;
        assert!(ids(&page).is_empty(), "{filter}");
    }
}

#[tokio::test]
async fn actions_are_what_the_person_asking_may_do() {
    let h = household().await;
    let app = &h.app;
    let made = new_case(app, &h.editor_token, h.home).await;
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
    for (token, wanted) in [
        (&h.admin_token, vec!["edit", "print"]),
        (&h.owner_token, vec!["edit", "print"]),
        (&h.editor_token, vec!["edit", "print"]),
        (&h.viewer_token, vec![]),
        (&writer_token, vec!["edit"]),
        (&printer_token, vec!["print"]),
    ] {
        let detail = get_case(&h, token, id).await;
        assert_eq!(detail["case"]["actions"], json!(wanted), "the case");
        let page = list(&h, token, "").await;
        let listed = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id.to_string())
            .unwrap();
        assert_eq!(listed["actions"], json!(wanted), "the list");
    }
    // And the server refuses what is not offered.
    for token in [&h.viewer_token, &printer_token] {
        let refused = patch(&h, token, id, version(&made), json!({ "notes": "x" })).await;
        assert_problem(&refused, StatusCode::FORBIDDEN, "forbidden");
    }
    let refused = print(app, &writer_token, id, Some("writer-1"), json!({})).await;
    assert_problem(&refused, StatusCode::FORBIDDEN, "forbidden");
    // Someone outside Home does not see it at all.
    let hidden = app
        .get_as(&api(&format!("/cases/{id}")), &h.outsider_token)
        .await;
    assert_problem(&hidden, StatusCode::NOT_FOUND, "not_found");
    // In their own personal space the viewer of Home may do it all.
    let mine = new_case(app, &h.viewer_token, h.viewer.personal_space).await;
    assert_eq!(mine["case"]["actions"], json!(["edit", "print"]));
    // A case without a label has nothing to print.
    let bare = without_label(app, h.editor.id, h.home).await;
    let bare = get_case(&h, &h.editor_token, bare).await;
    assert_eq!(bare["case"]["actions"], json!(["edit"]));
    assert!(bare["label"].is_null());
}

/// The operations of statuses, receipts, the timeline, shops and the
/// template list are gone: 404, or 405 where the path still serves another
/// method (`GET /cases`, `POST /templates`).
#[tokio::test]
async fn the_removed_routes_are_gone() {
    let h = household().await;
    let app = &h.app;
    let made = new_case(app, &h.editor_token, h.home).await;
    let id = case_id(&made);
    let template = Uuid::now_v7();
    let shop = Uuid::now_v7();
    let body = json!({});
    let gone = StatusCode::NOT_FOUND;
    let other_method = StatusCode::METHOD_NOT_ALLOWED;
    for (method, path, status) in [
        (Method::POST, "/cases".to_owned(), other_method),
        (Method::POST, format!("/cases/{id}/drop-off"), gone),
        (Method::POST, format!("/cases/{id}/refund"), gone),
        (Method::POST, format!("/cases/{id}/dispute"), gone),
        (Method::POST, format!("/cases/{id}/cancel"), gone),
        (Method::POST, format!("/cases/{id}/reopen"), gone),
        (Method::PUT, format!("/cases/{id}/receipt"), gone),
        (Method::DELETE, format!("/cases/{id}/receipt"), gone),
        (Method::GET, format!("/cases/{id}/timeline"), gone),
        (Method::GET, "/templates".to_owned(), other_method),
        (Method::PATCH, format!("/templates/{template}"), gone),
        (Method::DELETE, format!("/templates/{template}"), gone),
        (Method::GET, "/shops".to_owned(), gone),
        (Method::POST, "/shops".to_owned(), gone),
        (Method::PATCH, format!("/shops/{shop}"), gone),
        (Method::DELETE, format!("/shops/{shop}"), gone),
    ] {
        let response = app
            .send(
                method.clone(),
                &api(&path),
                Some(&h.editor_token),
                Some(&body),
            )
            .await;
        assert_eq!(
            response.status,
            status,
            "{method} {path}: {}",
            response.text()
        );
    }
    // The case is as it was.
    assert_eq!(
        get_case(&h, &h.editor_token, id).await["case"]["version"],
        made["case"]["version"]
    );
}
