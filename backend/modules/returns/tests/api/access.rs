//! Who may do what: every endpoint for the admin, owner, editor, viewer,
//! a member of another space, a member without returns permissions, an
//! agent token and no token; and the row-level security rules underneath
//! (CONVENTIONS §7).

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use sqlx::Postgres;
use sqlx::postgres::PgArguments;
use sqlx::query::Query;
use thuis_kernel::db::ScopedDb;
use thuis_testkit::TestResponse;
use thuis_testkit::areas::platform::samples;
use uuid::Uuid;

use crate::common::*;

#[derive(Clone)]
enum Payload {
    Nothing,
    Json(Value),
    Raw(Vec<u8>),
}

#[derive(Clone)]
struct Endpoint {
    method: Method,
    path: String,
    payload: Payload,
    /// The row is found by id (404 for someone who can't see it); `false`
    /// for lists and space-wide reads.
    by_id: bool,
}

fn ep(method: Method, path: String, payload: Payload, by_id: bool) -> Endpoint {
    Endpoint {
        method,
        path: api(&path),
        payload,
        by_id,
    }
}

async fn call(h: &Household, endpoint: &Endpoint, token: Option<&str>) -> TestResponse {
    let mut builder = Request::builder()
        .method(endpoint.method.clone())
        .uri(&endpoint.path)
        .header(header::IF_MATCH, "\"1\"")
        .header("idempotency-key", format!("matrix-{}", Uuid::now_v7()));
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let body = match &endpoint.payload {
        Payload::Nothing => Body::empty(),
        Payload::Json(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        Payload::Raw(bytes) => {
            builder = builder
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .header(header::CONTENT_LENGTH, bytes.len());
            Body::from(bytes.clone())
        }
    };
    h.app.request(builder.body(body).unwrap()).await
}

#[tokio::test]
async fn every_endpoint_checks_who_is_asking() {
    let h = household().await;
    let app = &h.app;
    let case = imported(app, &h.editor_token, h.home, "matrix").await;
    let id = case_id(&case);
    let label = label_id(&case);
    let printed = print(app, &h.editor_token, id, Some("matrix-print"), json!({})).await;
    assert_eq!(printed.status, StatusCode::ACCEPTED, "{}", printed.text());
    let job = printed.value()["print"]["print_job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let template = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(&h.editor_token),
            Some(&json!({ "label_id": label, "name": "Matrix" })),
        )
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let shop = case["case"]["shop"]["id"].as_str().unwrap().to_owned();
    let photo = app
        .upload(
            &h.editor_token,
            h.home,
            Some("r.png"),
            &samples::png(10, 15),
        )
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let crop = json!({ "page_index": 0, "rect": { "x": 0, "y": 0, "width": 288, "height": 432 }, "rotation": 0 });

    let reads = vec![
        ep(Method::GET, "/cases".into(), Payload::Nothing, false),
        ep(Method::GET, format!("/cases/{id}"), Payload::Nothing, true),
        ep(
            Method::GET,
            format!("/cases/{id}/timeline"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::GET,
            format!("/cases/{id}/prints"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::GET,
            format!("/prints?print_job_id={job}"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::GET,
            format!("/labels/{label}"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::GET,
            format!("/labels/{label}/pages/0/preview"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::GET,
            format!("/labels/{label}/preview"),
            Payload::Nothing,
            true,
        ),
        ep(Method::GET, "/templates".into(), Payload::Nothing, false),
        ep(Method::GET, "/shops".into(), Payload::Nothing, false),
        ep(Method::GET, "/summary".into(), Payload::Nothing, false),
    ];
    let writes = vec![
        ep(
            Method::POST,
            format!("/cases/import?space_id={}", h.home),
            Payload::Raw(samples::pdf("w")),
            false,
        ),
        ep(
            Method::POST,
            "/cases".into(),
            Payload::Json(json!({ "space_id": h.home, "title": "x" })),
            false,
        ),
        ep(
            Method::PATCH,
            format!("/cases/{id}"),
            Payload::Json(json!({ "title": "y" })),
            true,
        ),
        ep(
            Method::DELETE,
            format!("/cases/{id}"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::POST,
            format!("/cases/{id}/restore"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::POST,
            format!("/cases/{id}/drop-off"),
            Payload::Json(json!({})),
            true,
        ),
        ep(
            Method::POST,
            format!("/cases/{id}/refund"),
            Payload::Json(json!({ "amount_cents": 1 })),
            true,
        ),
        ep(
            Method::POST,
            format!("/cases/{id}/dispute"),
            Payload::Json(json!({})),
            true,
        ),
        ep(
            Method::POST,
            format!("/cases/{id}/cancel"),
            Payload::Json(json!({})),
            true,
        ),
        ep(
            Method::POST,
            format!("/cases/{id}/reopen"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::PUT,
            format!("/cases/{id}/receipt"),
            Payload::Json(json!({ "file_id": photo })),
            true,
        ),
        ep(
            Method::DELETE,
            format!("/cases/{id}/receipt"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::POST,
            format!("/cases/{id}/print"),
            Payload::Json(json!({ "confirm": true })),
            true,
        ),
        ep(
            Method::POST,
            format!("/cases/{id}/labels"),
            Payload::Raw(samples::pdf("l")),
            true,
        ),
        ep(
            Method::PUT,
            format!("/labels/{label}/crop"),
            Payload::Json(crop.clone()),
            true,
        ),
        ep(
            Method::POST,
            "/templates".into(),
            Payload::Json(json!({ "label_id": label, "name": "T" })),
            true,
        ),
        ep(
            Method::PATCH,
            format!("/templates/{template}"),
            Payload::Json(json!({ "name": "U" })),
            true,
        ),
        ep(
            Method::DELETE,
            format!("/templates/{template}"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::POST,
            "/shops".into(),
            Payload::Json(json!({ "space_id": h.home, "name": "Shop" })),
            false,
        ),
        ep(
            Method::PATCH,
            format!("/shops/{shop}"),
            Payload::Json(json!({ "refund_days": 20 })),
            true,
        ),
        ep(
            Method::DELETE,
            format!("/shops/{shop}"),
            Payload::Nothing,
            true,
        ),
    ];
    assert_eq!(reads.len() + writes.len(), 32);

    for endpoint in reads.iter().chain(&writes) {
        let what = format!("{} {}", endpoint.method, endpoint.path);
        let anonymous = call(&h, endpoint, None).await;
        assert_eq!(
            anonymous.status,
            StatusCode::UNAUTHORIZED,
            "{what}: {}",
            anonymous.text()
        );
        let agent = call(&h, endpoint, Some(&h.agent_token)).await;
        assert_eq!(
            agent.status,
            StatusCode::FORBIDDEN,
            "{what}: {}",
            agent.text()
        );
        let plain = call(&h, endpoint, Some(&h.plain_token)).await;
        assert_eq!(
            plain.status,
            StatusCode::FORBIDDEN,
            "{what}: {}",
            plain.text()
        );
        let outsider = call(&h, endpoint, Some(&h.outsider_token)).await;
        if endpoint.by_id {
            assert_eq!(
                outsider.status,
                StatusCode::NOT_FOUND,
                "{what}: {}",
                outsider.text()
            );
        } else if endpoint.method == Method::GET {
            assert_eq!(
                outsider.status,
                StatusCode::OK,
                "{what}: {}",
                outsider.text()
            );
            let body = outsider.value();
            let empty =
                body["items"].as_array().is_some_and(Vec::is_empty) || body["open_cases"] == 0;
            assert!(empty, "{what}: an outsider sees {body}");
        } else {
            assert!(
                matches!(
                    outsider.status,
                    StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
                ),
                "{what}: {}",
                outsider.text()
            );
        }
    }
    for endpoint in &reads {
        let what = format!("{} {}", endpoint.method, endpoint.path);
        for token in [
            &h.viewer_token,
            &h.editor_token,
            &h.owner_token,
            &h.admin_token,
        ] {
            let response = call(&h, endpoint, Some(token)).await;
            assert_eq!(
                response.status,
                StatusCode::OK,
                "{what}: {}",
                response.text()
            );
        }
    }
    for endpoint in &writes {
        let what = format!("{} {}", endpoint.method, endpoint.path);
        let viewer = call(&h, endpoint, Some(&h.viewer_token)).await;
        assert_eq!(
            viewer.status,
            StatusCode::FORBIDDEN,
            "{what}: {}",
            viewer.text()
        );
    }

    // Now the writes succeed for the people allowed, in an order that
    // keeps each one possible.
    let ok = |r: &TestResponse, what: &str| {
        assert!(r.status.is_success(), "{what}: {} {}", r.status, r.text());
    };
    let v =
        |r: &TestResponse| i32::try_from(r.value()["case"]["version"].as_i64().unwrap()).unwrap();
    let send = |method: Method, path: String, token: &str, version: i32, body: Option<Value>| {
        let token = token.to_owned();
        async move {
            app.send_if_match(method, &api(&path), &token, version, body.as_ref())
                .await
        }
    };
    let r = import(app, &h.owner_token, h.home, &samples::pdf("owner"), None).await;
    ok(&r, "import as owner");
    let r = created(app, &h.admin_token, h.editor.personal_space, json!({})).await;
    assert_eq!(
        r["case"]["owner_id"],
        h.editor.id.to_string(),
        "the admin in a personal space"
    );
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let b = case_id(&made);
    let r = send(
        Method::PATCH,
        format!("/cases/{b}"),
        &h.owner_token,
        1,
        Some(json!({ "title": "B" })),
    )
    .await;
    ok(&r, "patch");
    let r = app
        .send(
            Method::PUT,
            &api(&format!("/cases/{b}/receipt")),
            Some(&h.editor_token),
            Some(&json!({ "file_id": photo })),
        )
        .await;
    ok(&r, "receipt set");
    let r = app
        .send(
            Method::DELETE,
            &api(&format!("/cases/{b}/receipt")),
            Some(&h.editor_token),
            None::<&()>,
        )
        .await;
    ok(&r, "receipt delete");
    let r = send(
        Method::POST,
        format!("/cases/{b}/drop-off"),
        &h.editor_token,
        2,
        Some(json!({})),
    )
    .await;
    ok(&r, "drop off");
    let r = send(
        Method::POST,
        format!("/cases/{b}/dispute"),
        &h.editor_token,
        v(&r),
        Some(json!({})),
    )
    .await;
    ok(&r, "dispute");
    let r = send(
        Method::POST,
        format!("/cases/{b}/refund"),
        &h.editor_token,
        v(&r),
        Some(json!({ "amount_cents": 5 })),
    )
    .await;
    ok(&r, "refund");
    let r = send(
        Method::POST,
        format!("/cases/{b}/reopen"),
        &h.editor_token,
        v(&r),
        None,
    )
    .await;
    ok(&r, "reopen");
    let r = send(
        Method::POST,
        format!("/cases/{b}/cancel"),
        &h.admin_token,
        v(&r),
        Some(json!({})),
    )
    .await;
    ok(&r, "cancel");
    let version = v(&r);
    let r = send(
        Method::DELETE,
        format!("/cases/{b}"),
        &h.editor_token,
        version,
        None,
    )
    .await;
    ok(&r, "delete");
    let r = send(
        Method::POST,
        format!("/cases/{b}/restore"),
        &h.editor_token,
        version + 1,
        None,
    )
    .await;
    ok(&r, "restore");
    let r = upload(
        app,
        &api(&format!("/cases/{id}/labels")),
        Some(&h.editor_token),
        &samples::pdf("next"),
        None,
    )
    .await;
    ok(&r, "label create");
    let new_label = r.value()["id"].as_str().unwrap().to_owned();
    let r = send(
        Method::PUT,
        format!("/labels/{new_label}/crop"),
        &h.editor_token,
        1,
        Some(crop),
    )
    .await;
    ok(&r, "crop");
    let r = print(
        app,
        &h.owner_token,
        id,
        Some("matrix-owner"),
        json!({ "confirm": true }),
    )
    .await;
    ok(&r, "print as owner");
    let r = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(&h.editor_token),
            Some(&json!({ "label_id": new_label, "name": "T2" })),
        )
        .await;
    ok(&r, "template create");
    // Matching labels counted as uses of the template: read its version.
    let templates = app
        .get_as(&api("/templates"), &h.editor_token)
        .await
        .value();
    let current = templates["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == template.as_str())
        .unwrap()["version"]
        .as_i64()
        .unwrap();
    let current = i32::try_from(current).unwrap();
    let r = send(
        Method::PATCH,
        format!("/templates/{template}"),
        &h.editor_token,
        current,
        Some(json!({ "name": "U" })),
    )
    .await;
    ok(&r, "template update");
    let r = send(
        Method::DELETE,
        format!("/templates/{template}"),
        &h.editor_token,
        current + 1,
        None,
    )
    .await;
    ok(&r, "template delete");
    let r = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(&h.editor_token),
            Some(&json!({ "space_id": h.home, "name": "Shop" })),
        )
        .await;
    ok(&r, "shop create");
    let r = send(
        Method::PATCH,
        format!("/shops/{shop}"),
        &h.editor_token,
        1,
        Some(json!({ "refund_days": 20 })),
    )
    .await;
    ok(&r, "shop update");
    let r = send(
        Method::DELETE,
        format!("/shops/{shop}"),
        &h.editor_token,
        2,
        None,
    )
    .await;
    ok(&r, "shop delete");
}

type Q = Query<'static, Postgres, PgArguments>;

async fn run(db: &ScopedDb, query: Q) -> Result<u64, sqlx::Error> {
    let mut tx = db.begin().await.unwrap();
    let n = query.execute(&mut *tx).await?.rows_affected();
    tx.commit().await.unwrap();
    Ok(n)
}

async fn count(db: &ScopedDb, table: &str) -> i64 {
    let mut tx = db.begin().await.unwrap();
    let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

fn code(err: &sqlx::Error) -> String {
    match err {
        sqlx::Error::Database(e) => e.code().unwrap_or_default().into_owned(),
        other => format!("{other}"),
    }
}

const TABLES: [&str; 7] = [
    "returns.cases",
    "returns.labels",
    "returns.timeline",
    "returns.prints",
    "returns.shops",
    "returns.templates",
    "returns.reminders_sent",
];

#[tokio::test]
async fn a_member_of_another_space_sees_and_changes_nothing() {
    let h = household().await;
    let app = &h.app;
    let case = imported(app, &h.editor_token, h.home, "rls").await;
    let label = label_id(&case);
    print(app, &h.editor_token, case_id(&case), Some("rls"), json!({})).await;
    app.send(
        Method::POST,
        &api("/templates"),
        Some(&h.editor_token),
        Some(&json!({ "label_id": label, "name": "RLS" })),
    )
    .await;
    sqlx::query(
        "INSERT INTO returns.reminders_sent (space_id, case_id, kind, sent_on, created_by) \
         VALUES ($1, $2, 'drop_off_due', '2027-01-01', $3)",
    )
    .bind(h.home)
    .bind(case_id(&case))
    .bind(h.editor.id)
    .execute(app.db.superuser())
    .await
    .unwrap();

    let outsider = app.db.scoped(h.outsider.id, false);
    let member = app.db.scoped(h.editor.id, false);
    for table in TABLES {
        assert!(count(&member, table).await > 0, "{table} has rows");
        assert_eq!(count(&outsider, table).await, 0, "{table}");
    }
    for statement in [
        "UPDATE returns.cases SET title = 'mine'",
        "UPDATE returns.labels SET crop_x = 1",
        "UPDATE returns.prints SET status = 'failed'",
        "UPDATE returns.shops SET refund_days = 1",
        "UPDATE returns.templates SET name = 'mine'",
        "DELETE FROM returns.cases",
        "DELETE FROM returns.labels",
        "DELETE FROM returns.shops",
    ] {
        let changed = run(&outsider, sqlx::query(statement)).await;
        assert_eq!(changed.unwrap(), 0, "{statement}");
    }
    // Timeline and reminder rows are never changed by people.
    for statement in [
        "UPDATE returns.timeline SET kind = 'edited'",
        "DELETE FROM returns.reminders_sent",
    ] {
        let err = run(&member, sqlx::query(statement)).await.unwrap_err();
        assert_eq!(code(&err), "42501", "{statement}: {err}");
    }
    // And nobody adds rows to a space they are not in.
    let err = run(
        &outsider,
        sqlx::query(
            "INSERT INTO returns.shops (space_id, name, normalized_name) VALUES ($1, 'X', 'x')",
        )
        .bind(h.home),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), "42501", "{err}");
}

#[tokio::test]
async fn a_viewer_cannot_write() {
    let h = household().await;
    let app = &h.app;
    imported(app, &h.editor_token, h.home, "viewer").await;
    let viewer = app.db.scoped(h.viewer.id, false);
    assert!(count(&viewer, "returns.cases").await > 0);
    for statement in [
        "UPDATE returns.cases SET title = 'mine'",
        "UPDATE returns.labels SET crop_x = 1",
        "DELETE FROM returns.cases",
    ] {
        assert_eq!(
            run(&viewer, sqlx::query(statement)).await.unwrap(),
            0,
            "{statement}"
        );
    }
    let err = run(
        &viewer,
        sqlx::query(
            "INSERT INTO returns.cases (space_id, owner_id, title, requested_on) \
             VALUES ($1, $2, 'x', '2026-12-01')",
        )
        .bind(h.home)
        .bind(h.viewer.id),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), "42501", "{err}");
}

#[tokio::test]
async fn created_by_cannot_be_forged_and_references_stay_in_their_space() {
    let h = household().await;
    let app = &h.app;
    let editor = app.db.scoped(h.editor.id, false);
    let inserted = run(
        &editor,
        sqlx::query(
            "INSERT INTO returns.cases (space_id, owner_id, title, requested_on, created_by) \
             VALUES ($1, $2, 'forged', '2026-12-01', $3)",
        )
        .bind(h.home)
        .bind(h.editor.id)
        .bind(h.owner.id),
    )
    .await
    .unwrap();
    assert_eq!(inserted, 1);
    let author: Uuid =
        sqlx::query_scalar("SELECT created_by FROM returns.cases WHERE title = 'forged'")
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(author, h.editor.id);
    let changed = run(
        &editor,
        sqlx::query("UPDATE returns.cases SET created_by = $1 WHERE title = 'forged'")
            .bind(h.owner.id),
    )
    .await
    .unwrap();
    assert_eq!(changed, 1);
    let author: Uuid =
        sqlx::query_scalar("SELECT created_by FROM returns.cases WHERE title = 'forged'")
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(author, h.editor.id);

    // A case in Bob's personal space; a timeline row in Home may not point at it.
    let mine = created(app, &h.editor_token, h.editor.personal_space, json!({})).await;
    let theirs = run(
        &editor,
        sqlx::query(
            "INSERT INTO returns.timeline (space_id, case_id, kind) VALUES ($1, $2, 'edited')",
        )
        .bind(h.home)
        .bind(case_id(&mine)),
    )
    .await
    .unwrap_err();
    let missing = run(
        &editor,
        sqlx::query(
            "INSERT INTO returns.timeline (space_id, case_id, kind) VALUES ($1, $2, 'edited')",
        )
        .bind(h.home)
        .bind(Uuid::now_v7()),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&theirs), "23503", "{theirs}");
    assert_eq!(code(&missing), "23503", "{missing}");
    // A shop of another space either.
    let inserted = run(
        &editor,
        sqlx::query(
            "INSERT INTO returns.shops (space_id, name, normalized_name) VALUES ($1, 'Mine', 'mine')",
        )
        .bind(h.editor.personal_space),
    )
    .await
    .unwrap();
    assert_eq!(inserted, 1);
    let shop: Uuid = sqlx::query_scalar("SELECT id FROM returns.shops WHERE name = 'Mine'")
        .fetch_one(app.db.superuser())
        .await
        .unwrap();
    let err = run(
        &editor,
        sqlx::query(
            "INSERT INTO returns.cases (space_id, owner_id, title, requested_on, shop_id) \
             VALUES ($1, $2, 'x', '2026-12-01', $3)",
        )
        .bind(h.home)
        .bind(h.editor.id)
        .bind(shop),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), "23503", "{err}");
    // A label file of another space.
    let file = app
        .upload(
            &h.editor_token,
            h.editor.personal_space,
            Some("x.pdf"),
            &samples::pdf("x"),
        )
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .parse::<Uuid>()
        .unwrap();
    let home_case = created(app, &h.editor_token, h.home, json!({})).await;
    let err = run(
        &editor,
        sqlx::query(
            "INSERT INTO returns.labels (space_id, case_id, file_id, media_type, page_count, pages, \
                                         crop_x, crop_y, crop_width, crop_height, crop_source) \
             VALUES ($1, $2, $3, 'application/pdf', 1, '[]', 0, 0, 288, 432, 'person')",
        )
        .bind(h.home)
        .bind(case_id(&home_case))
        .bind(file),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), "23503", "{err}");
}

#[tokio::test]
async fn the_api_says_what_is_missing() {
    let h = household().await;
    let app = &h.app;
    let list = app.get_as(&api("/cases"), &h.plain_token).await;
    assert_problem(&list, StatusCode::FORBIDDEN, "forbidden");
    assert!(
        list.value()["detail"]
            .as_str()
            .unwrap()
            .contains("returns.read")
    );
    let create = app
        .send(
            Method::POST,
            &api("/cases"),
            Some(&h.viewer_token),
            Some(&json!({ "space_id": h.home, "title": "x" })),
        )
        .await;
    assert_problem(&create, StatusCode::FORBIDDEN, "forbidden");
    // The admin may act in anyone's personal space.
    let theirs = created(app, &h.editor_token, h.editor.personal_space, json!({})).await;
    let read = app
        .get_as(
            &api(&format!("/cases/{}", case_id(&theirs))),
            &h.admin_token,
        )
        .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.text());
    // Someone else's personal case is invisible.
    let hidden = app
        .get_as(
            &api(&format!("/cases/{}", case_id(&theirs))),
            &h.owner_token,
        )
        .await;
    assert_problem(&hidden, StatusCode::NOT_FOUND, "not_found");
}

/// A label file and a receipt belong to returns: through the files API
/// (`/api/v1/files`) only people who may see returns in the space see
/// them, and only people who may change returns rename or delete them.
#[tokio::test]
async fn return_files_follow_the_returns_permissions() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "owned").await;
    let label_file = detail["label"]["file_id"].as_str().unwrap().to_owned();
    // A receipt uploaded as a plain file, then given to the case.
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let case = case_id(&made);
    let receipt = app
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
        .to_owned();
    let dropped = act(
        app,
        &h.editor_token,
        Method::POST,
        &format!("/cases/{case}/drop-off"),
        1,
        Some(json!({ "receipt_file_id": receipt })),
    )
    .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.text());

    // An editor of Home without returns permissions sees neither.
    let listed = app
        .get_as(
            &format!("/api/v1/files?space_id={}&limit=200", h.home),
            &h.plain_token,
        )
        .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text());
    let ids: Vec<String> = listed.value()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap().to_owned())
        .collect();
    for file in [&label_file, &receipt] {
        assert!(!ids.contains(file), "{file} listed: {ids:?}");
        for path in [
            format!("/api/v1/files/{file}"),
            format!("/api/v1/files/{file}/content"),
        ] {
            let read = app.get_as(&path, &h.plain_token).await;
            assert_eq!(
                read.status,
                StatusCode::NOT_FOUND,
                "{path}: {}",
                read.text()
            );
        }
        let renamed = app
            .send_if_match(
                Method::PATCH,
                &format!("/api/v1/files/{file}"),
                &h.plain_token,
                1,
                Some(&json!({ "name": "mine.pdf" })),
            )
            .await;
        assert_eq!(renamed.status, StatusCode::NOT_FOUND, "{}", renamed.text());
        let deleted = app
            .send_if_match(
                Method::DELETE,
                &format!("/api/v1/files/{file}"),
                &h.plain_token,
                1,
                None,
            )
            .await;
        assert_eq!(deleted.status, StatusCode::NOT_FOUND, "{}", deleted.text());
    }

    // Someone who may read returns but not change them: sees, can't delete.
    let reader = app.db.user("Reader").await;
    app.db
        .add_member(h.home, reader.id, thuis_kernel::SpaceRole::Editor, None)
        .await;
    app.db.grant_permission(reader.id, "returns.read").await;
    let reader_token = app.db.session(reader.id).await;
    let file = app
        .get_as(&format!("/api/v1/files/{label_file}"), &reader_token)
        .await;
    assert_eq!(file.status, StatusCode::OK, "{}", file.text());
    assert_eq!(file.value()["owner_kind"], "returns.case");
    let deleted = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{label_file}"),
            &reader_token,
            1,
            None,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::FORBIDDEN, "{}", deleted.text());
    // The receipt was adopted by the case when it was linked.
    let file = app
        .get_as(&format!("/api/v1/files/{receipt}"), &reader_token)
        .await;
    assert_eq!(file.value()["owner_kind"], "returns.case");
    // An ordinary file stays everyone's in the space.
    let plain_file = app
        .upload(&h.editor_token, h.home, Some("notes.txt"), b"hello")
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let seen = app
        .get_as(&format!("/api/v1/files/{plain_file}"), &h.plain_token)
        .await;
    assert_eq!(seen.status, StatusCode::OK, "{}", seen.text());
    assert!(seen.value()["owner_kind"].is_null());
}

/// The links API makes no receipts and takes none away. A `receipt` link
/// it makes from a case to a plain upload is not the case's receipt: the
/// file stays a plain file of the space, and returns does not show it. A
/// file that belongs to returns is never linked or unlinked there, and its
/// links stay hidden from members without `returns.read`.
#[tokio::test]
async fn the_links_api_makes_no_receipts() {
    let h = household().await;
    let app = &h.app;
    let made = created(app, &h.editor_token, h.home, json!({})).await;
    let case = case_id(&made);
    let upload = |token: String, name: &'static str, width: u32| async move {
        let r = app
            .upload(&token, h.home, Some(name), &samples::png(width, 60))
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text());
        r.value()["id"].as_str().unwrap().parse::<Uuid>().unwrap()
    };
    let link = |token: String, from: Value, to: Value| async move {
        app.send(
            Method::POST,
            "/api/v1/links",
            Some(&token),
            Some(&json!({ "from": from, "to": to, "relation": "receipt" })),
        )
        .await
    };
    let case_ref = json!({ "kind": "returns.case", "id": case });
    let file_ref = |id: Uuid| json!({ "kind": "core.file", "id": id });
    let editor = h.editor_token.as_str();
    let receipt_of = |id: Uuid| async move {
        let r = app.get_as(&api(&format!("/cases/{id}")), editor).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        r.value()["case"]["receipt_file_id"].clone()
    };

    // Partner uploads a photo and links it as the receipt through the
    // links API (the earlier way round the module).
    let plain = upload(h.editor_token.clone(), "receipt.jpg", 40).await;
    let linked = link(h.editor_token.clone(), case_ref.clone(), file_ref(plain)).await;
    assert_eq!(linked.status, StatusCode::CREATED, "{}", linked.text());
    assert!(receipt_of(case).await.is_null(), "not the case's receipt");
    let file = app
        .get_as(&format!("/api/v1/files/{plain}"), &h.plain_token)
        .await;
    assert_eq!(file.status, StatusCode::OK, "{}", file.text());
    assert!(file.value()["owner_kind"].is_null(), "still a plain file");

    // The receipt set through returns belongs to returns.
    let real = upload(h.editor_token.clone(), "receipt.png", 41).await;
    let set = app
        .send(
            Method::PUT,
            &api(&format!("/cases/{case}/receipt")),
            Some(&h.editor_token),
            Some(&json!({ "file_id": real })),
        )
        .await;
    assert_eq!(set.status, StatusCode::OK, "{}", set.text());
    assert_eq!(receipt_of(case).await, json!(real));
    let hidden = app
        .get_as(&format!("/api/v1/files/{real}"), &h.plain_token)
        .await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND, "{}", hidden.text());

    // The links API neither links it to another case nor unlinks it.
    let other = case_id(&created(app, &h.editor_token, h.home, json!({})).await);
    let again = link(
        h.editor_token.clone(),
        json!({ "kind": "returns.case", "id": other }),
        file_ref(real),
    )
    .await;
    assert_problem(&again, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert!(receipt_of(other).await.is_null());
    let links = app
        .get_as(
            &format!("/api/v1/links?kind=core.file&id={real}"),
            &h.editor_token,
        )
        .await;
    assert_eq!(links.status, StatusCode::OK, "{}", links.text());
    let items = links.value()["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "{items:?}");
    let unlinked = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/links/{}", items[0]["id"].as_str().unwrap()),
            &h.editor_token,
            1,
            None,
        )
        .await;
    assert_problem(&unlinked, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(receipt_of(case).await, json!(real));

    // A member without returns permissions cannot see it there either.
    let listed = app
        .get_as(
            &format!("/api/v1/links?kind=core.file&id={real}"),
            &h.plain_token,
        )
        .await;
    assert_problem(&listed, StatusCode::NOT_FOUND, "not_found");
    let mine = upload(h.plain_token.clone(), "notes.png", 42).await;
    let reached = link(h.plain_token.clone(), file_ref(mine), file_ref(real)).await;
    assert_problem(&reached, StatusCode::NOT_FOUND, "not_found");
}

/// Receipts replaced or removed before migration 1401 stayed plain files;
/// migration 4003 gives `returns.case` to those made for their return (the
/// linking person's own upload, used by nothing else), as a receipt
/// replaced since keeps it. Another member's file that was linked once
/// stays theirs.
#[tokio::test]
async fn receipts_removed_before_the_owner_kind_get_it() {
    let h = household().await;
    let app = &h.app;
    let case = case_id(&created(app, &h.editor_token, h.home, json!({})).await);
    let upload = |token: String, name: &'static str, width: u32| async move {
        let r = app
            .upload(&token, h.home, Some(name), &samples::png(width, 60))
            .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text());
        r.value()["id"].as_str().unwrap().parse::<Uuid>().unwrap()
    };
    let own = upload(h.editor_token.clone(), "receipt.png", 40).await;
    let erins = upload(h.plain_token.clone(), "warranty.png", 41).await;
    let unrelated = upload(h.editor_token.clone(), "notes.png", 42).await;
    // As linked and removed before 1401 (when any visible file could be a
    // receipt): both were the case's receipt once.
    let db = app.db.scoped(h.editor.id, false);
    let mut tx = db.begin().await.unwrap();
    for file in [own, erins] {
        let (link, _) = thuis_kernel::links::link(
            &mut tx,
            &thuis_kernel::links::NewLink {
                from: thuis_kernel::links::EntityRef::new("returns.case", case),
                to: thuis_kernel::links::EntityRef::new("core.file", file),
                relation: "receipt".into(),
            },
        )
        .await
        .unwrap();
        thuis_kernel::links::unlink(&mut tx, link.id).await.unwrap();
    }
    tx.commit().await.unwrap();
    let kind = |file: Uuid| async move {
        sqlx::query_scalar::<_, Option<String>>("SELECT owner_kind FROM core.files WHERE id = $1")
            .bind(file)
            .fetch_one(app.db.superuser())
            .await
            .unwrap()
    };
    assert_eq!(kind(own).await, None);
    // The migration, as the runner runs it.
    let mut owner = app.db.owner_connection().await;
    sqlx::raw_sql(include_str!(
        "../../migrations/4003_returns_receipts_made_for_the_case.sql"
    ))
    .execute(&mut owner)
    .await
    .unwrap();
    assert_eq!(kind(own).await.as_deref(), Some("returns.case"));
    assert_eq!(
        kind(erins).await,
        None,
        "another member's file stays theirs"
    );
    assert_eq!(kind(unrelated).await, None, "a plain upload stays plain");
    let hidden = app
        .get_as(&format!("/api/v1/files/{own}"), &h.plain_token)
        .await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND, "{}", hidden.text());
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_policies WHERE policyname LIKE '%backfill%'")
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(left, 0);
}

/// Label files stored before migration 1401 named no owner kind; migration
/// 4002 gives them `returns.case`, so the `/files` checks cover them too. An
/// unrelated upload stays plain.
#[tokio::test]
async fn label_files_from_before_the_owner_kind_get_it() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "old-label").await;
    let label_file: Uuid = detail["label"]["file_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let plain: Uuid = app
        .upload(&h.editor_token, h.home, Some("notes.txt"), b"hello")
        .await
        .value()["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    // As stored before 1401.
    let mut superuser = app.db.superuser_connection().await;
    for sql in [
        "ALTER TABLE core.files DISABLE TRIGGER files_keep_owner",
        "UPDATE core.files SET owner_kind = NULL",
        "ALTER TABLE core.files ENABLE TRIGGER files_keep_owner",
    ] {
        sqlx::raw_sql(sql).execute(&mut superuser).await.unwrap();
    }
    let kinds = |label: Uuid| async move {
        sqlx::query_scalar::<_, Option<String>>("SELECT owner_kind FROM core.files WHERE id = $1")
            .bind(label)
            .fetch_one(app.db.superuser())
            .await
            .unwrap()
    };
    assert_eq!(kinds(label_file).await, None);
    // The migration, as the runner runs it.
    let mut owner = app.db.owner_connection().await;
    sqlx::raw_sql(include_str!("../../migrations/4002_returns_file_owner.sql"))
        .execute(&mut owner)
        .await
        .unwrap();
    assert_eq!(kinds(label_file).await.as_deref(), Some("returns.case"));
    let rendered: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT f.owner_kind FROM returns.labels l \
           JOIN core.files f ON f.id = l.rendered_file_id",
    )
    .fetch_all(app.db.superuser())
    .await
    .unwrap();
    assert!(!rendered.is_empty());
    assert!(
        rendered
            .iter()
            .all(|k| k.as_deref() == Some("returns.case"))
    );
    assert_eq!(kinds(plain).await, None, "a plain upload stays plain");
    // The plain member now gets a 404 for the old label too.
    let file = app
        .get_as(&format!("/api/v1/files/{label_file}"), &h.plain_token)
        .await;
    assert_eq!(file.status, StatusCode::NOT_FOUND, "{}", file.text());
    // And the migration left no policy behind.
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_policies WHERE policyname LIKE '%backfill%'")
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(left, 0);
}
