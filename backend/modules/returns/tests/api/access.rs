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
    let crop = json!({ "page_index": 0, "rect": { "x": 0, "y": 0, "width": 288, "height": 432 }, "rotation": 0 });

    let reads = vec![
        ep(Method::GET, "/cases".into(), Payload::Nothing, false),
        ep(Method::GET, format!("/cases/{id}"), Payload::Nothing, true),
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
            format!("/labels/{label}/pages/0/suggestion"),
            Payload::Nothing,
            true,
        ),
        ep(
            Method::GET,
            format!("/labels/{label}/preview"),
            Payload::Nothing,
            true,
        ),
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
            Method::PATCH,
            format!("/cases/{id}"),
            Payload::Json(json!({ "notes": "y" })),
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
    ];
    // Every operation of the module.
    assert_eq!(reads.len() + writes.len(), 17);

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
                body["items"].as_array().is_some_and(Vec::is_empty) || body["waiting_cases"] == 0;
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
    let r = import(
        app,
        &h.admin_token,
        h.editor.personal_space,
        &samples::pdf("admin"),
        None,
    )
    .await;
    ok(&r, "import as the admin in a personal space");
    let made = new_case(app, &h.editor_token, h.home).await;
    let b = case_id(&made);
    let r = send(
        Method::PATCH,
        format!("/cases/{b}"),
        &h.owner_token,
        version(&made),
        Some(json!({ "notes": "B" })),
    )
    .await;
    ok(&r, "patch");
    let r = send(
        Method::PATCH,
        format!("/cases/{b}"),
        &h.admin_token,
        v(&r),
        Some(json!({ "refund_received": true })),
    )
    .await;
    ok(&r, "refund received");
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

const TABLES: [&str; 4] = [
    "returns.cases",
    "returns.labels",
    "returns.prints",
    "returns.templates",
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

    let outsider = app.db.scoped(h.outsider.id, false);
    let member = app.db.scoped(h.editor.id, false);
    for table in TABLES {
        assert!(count(&member, table).await > 0, "{table} has rows");
        assert_eq!(count(&outsider, table).await, 0, "{table}");
    }
    for statement in [
        "UPDATE returns.cases SET notes = 'mine'",
        "UPDATE returns.cases SET refund_received_on = '2026-12-01'",
        "UPDATE returns.labels SET crop_x = 1",
        "UPDATE returns.prints SET status = 'failed'",
        "UPDATE returns.templates SET name = 'mine'",
        "DELETE FROM returns.cases",
        "DELETE FROM returns.labels",
        "DELETE FROM returns.templates",
    ] {
        let changed = run(&outsider, sqlx::query(statement)).await;
        assert_eq!(changed.unwrap(), 0, "{statement}");
    }
    // And nobody adds rows to a space they are not in.
    let err = run(
        &outsider,
        sqlx::query("INSERT INTO returns.cases (space_id, title) VALUES ($1, 'x')").bind(h.home),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&err), "42501", "{err}");
    // The tables of statuses, shops, receipts, reminders and the timeline
    // are gone.
    for table in [
        "returns.timeline",
        "returns.shops",
        "returns.reminders_sent",
    ] {
        let exists: Option<String> = sqlx::query_scalar("SELECT to_regclass($1)::text")
            .bind(table)
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
        assert!(exists.is_none(), "{table}");
    }
    let _ = member;
}

#[tokio::test]
async fn a_viewer_cannot_write() {
    let h = household().await;
    let app = &h.app;
    imported(app, &h.editor_token, h.home, "viewer").await;
    let viewer = app.db.scoped(h.viewer.id, false);
    assert!(count(&viewer, "returns.cases").await > 0);
    for statement in [
        "UPDATE returns.cases SET notes = 'mine'",
        "UPDATE returns.cases SET refund_received_on = '2026-12-01'",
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
        sqlx::query("INSERT INTO returns.cases (space_id, title) VALUES ($1, 'x')").bind(h.home),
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
            "INSERT INTO returns.cases (space_id, title, created_by) VALUES ($1, 'forged', $2)",
        )
        .bind(h.home)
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

    // A case in Bob's personal space; a print in Home may not point at it.
    let mine = new_case(app, &h.editor_token, h.editor.personal_space).await;
    let home_case = new_case(app, &h.editor_token, h.home).await;
    let theirs = run(
        &editor,
        sqlx::query(
            "INSERT INTO returns.prints (space_id, case_id, label_id, idempotency_key, copies) \
             VALUES ($1, $2, $3, 'cross', 1)",
        )
        .bind(h.home)
        .bind(case_id(&mine))
        .bind(label_id(&home_case)),
    )
    .await
    .unwrap_err();
    let missing = run(
        &editor,
        sqlx::query(
            "INSERT INTO returns.prints (space_id, case_id, label_id, idempotency_key, copies) \
             VALUES ($1, $2, $3, 'missing', 1)",
        )
        .bind(h.home)
        .bind(Uuid::now_v7())
        .bind(label_id(&home_case)),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&theirs), "23503", "{theirs}");
    assert_eq!(code(&missing), "23503", "{missing}");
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
    let create = import(app, &h.viewer_token, h.home, &samples::pdf("x"), None).await;
    assert_problem(&create, StatusCode::FORBIDDEN, "forbidden");
    assert!(
        create.value()["detail"]
            .as_str()
            .unwrap()
            .contains("returns.write")
            || create.value()["detail"]
                .as_str()
                .unwrap()
                .contains("editor"),
        "{}",
        create.text()
    );
    // The admin may act in anyone's personal space.
    let theirs = new_case(app, &h.editor_token, h.editor.personal_space).await;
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

/// A label file belongs to returns: through the files API
/// (`/api/v1/files`) only people who may see returns in the space see it,
/// and only people who may change returns rename or delete it.
#[tokio::test]
async fn return_files_follow_the_returns_permissions() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "owned").await;
    let label_file = detail["label"]["file_id"].as_str().unwrap().to_owned();

    // An editor of Home without returns permissions does not see it.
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
    assert!(!ids.contains(&label_file), "{label_file} listed: {ids:?}");
    for path in [
        format!("/api/v1/files/{label_file}"),
        format!("/api/v1/files/{label_file}/content"),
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
            &format!("/api/v1/files/{label_file}"),
            &h.plain_token,
            1,
            Some(&json!({ "name": "mine.pdf" })),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::NOT_FOUND, "{}", renamed.text());
    let deleted = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{label_file}"),
            &h.plain_token,
            1,
            None,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::NOT_FOUND, "{}", deleted.text());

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

/// The links API gives returns no files and takes none away. A link it
/// makes from a case to a plain upload leaves the file a plain file of the
/// space. A file that belongs to returns is never linked there, and its
/// links stay hidden from members without `returns.read`.
#[tokio::test]
async fn the_links_api_leaves_return_files_alone() {
    let h = household().await;
    let app = &h.app;
    let made = new_case(app, &h.editor_token, h.home).await;
    let case = case_id(&made);
    let label_file: Uuid = made["label"]["file_id"].as_str().unwrap().parse().unwrap();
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
    let file_ref = |id: Uuid| json!({ "kind": "core.file", "id": id });

    let plain = upload(h.editor_token.clone(), "receipt.jpg", 40).await;
    let linked = link(
        h.editor_token.clone(),
        json!({ "kind": "returns.case", "id": case }),
        file_ref(plain),
    )
    .await;
    assert_eq!(linked.status, StatusCode::CREATED, "{}", linked.text());
    let file = app
        .get_as(&format!("/api/v1/files/{plain}"), &h.plain_token)
        .await;
    assert_eq!(file.status, StatusCode::OK, "{}", file.text());
    assert!(file.value()["owner_kind"].is_null(), "still a plain file");

    // The label file is not linked to another case.
    let other = case_id(&new_case(app, &h.editor_token, h.home).await);
    let again = link(
        h.editor_token.clone(),
        json!({ "kind": "returns.case", "id": other }),
        file_ref(label_file),
    )
    .await;
    assert_problem(&again, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // A member without returns permissions cannot reach it there either.
    let listed = app
        .get_as(
            &format!("/api/v1/links?kind=core.file&id={label_file}"),
            &h.plain_token,
        )
        .await;
    assert_problem(&listed, StatusCode::NOT_FOUND, "not_found");
    let mine = upload(h.plain_token.clone(), "notes.png", 42).await;
    let reached = link(h.plain_token.clone(), file_ref(mine), file_ref(label_file)).await;
    assert_problem(&reached, StatusCode::NOT_FOUND, "not_found");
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
