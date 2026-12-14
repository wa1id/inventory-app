//! Files: upload, download, access, limits, dedupe, names.

use std::collections::HashMap;

use axum::body::Body;
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use thuis_kernel::files::{ContentHash, FileRecord};
use thuis_kernel::{ModuleRegistry, SpaceRole};
use thuis_testkit::TestApp;
use thuis_testkit::areas::platform::samples;

use crate::assert_problem;

#[tokio::test]
async fn upload_then_download_with_safe_headers() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let token = app.db.session(alice.id).await;
    let pdf = samples::pdf("receipt");

    let created = app
        .upload(&token, alice.personal_space, Some("Bon €3.pdf"), &pdf)
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    assert_eq!(created.header("etag"), Some("\"1\""));
    let file: FileRecord = created.json();
    assert_eq!(file.name, "Bon €3.pdf");
    assert_eq!(file.mime, "application/pdf");
    assert_eq!(file.bytes, i64::try_from(pdf.len()).unwrap());
    assert_eq!(file.sha256, ContentHash::of(&pdf).to_hex());
    assert_eq!(file.space_id, alice.personal_space);
    assert_eq!(file.created_by, Some(alice.id));

    let meta = app
        .get_as(&format!("/api/v1/files/{}", file.id), &token)
        .await;
    assert_eq!(meta.status, StatusCode::OK);
    assert_eq!(meta.json::<FileRecord>(), file);

    let path = format!("/api/v1/files/{}/content", file.id);
    let download = app.get_as(&path, &token).await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(download.body.as_ref(), pdf.as_slice());
    assert_eq!(download.header("content-type"), Some("application/pdf"));
    assert_eq!(
        download.header("content-length"),
        Some(pdf.len().to_string().as_str())
    );
    let disposition = download.header("content-disposition").unwrap();
    assert!(disposition.starts_with("attachment; "), "{disposition}");
    assert!(
        disposition.contains("filename*=UTF-8''Bon%20%E2%82%AC3.pdf"),
        "{disposition}"
    );
    let etag = format!("\"{}\"", file.sha256);
    assert_eq!(download.header("etag"), Some(etag.as_str()));
    assert_eq!(download.header("x-content-type-options"), Some("nosniff"));
    let csp = download.header("content-security-policy").unwrap();
    assert!(csp.contains("default-src 'none'") && csp.contains("sandbox"));

    let again = app
        .request(
            Request::get(&path)
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert!(again.body.is_empty());

    let text = app
        .upload(
            &token,
            alice.personal_space,
            None,
            &samples::text("melk\neieren\n"),
        )
        .await;
    let text: FileRecord = text.json();
    assert_eq!(text.name, "file.txt");
    let download = app
        .get_as(&format!("/api/v1/files/{}/content", text.id), &token)
        .await;
    assert_eq!(
        download.header("content-type"),
        Some("text/plain; charset=utf-8")
    );

    let png = app
        .upload(
            &token,
            alice.personal_space,
            Some("foto"),
            &samples::png(640, 480),
        )
        .await;
    let png: FileRecord = png.json();
    assert_eq!(
        (png.mime.as_str(), png.width, png.height),
        ("image/png", Some(640), Some(480))
    );
    assert_eq!(png.name, "foto.png");

    let listed = app.get_as("/api/v1/files", &token).await;
    let ids: Vec<Value> = listed.value()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].clone())
        .collect();
    assert_eq!(ids, vec![json!(file.id), json!(text.id), json!(png.id)]);
}

#[tokio::test]
async fn files_of_another_space_are_invisible() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let alice_token = app.db.session(alice.id).await;
    let bob_token = app.db.session(bob.id).await;

    let file: FileRecord = app
        .upload(
            &alice_token,
            alice.personal_space,
            Some("a.pdf"),
            &samples::pdf("a"),
        )
        .await
        .json();

    for path in [
        format!("/api/v1/files/{}", file.id),
        format!("/api/v1/files/{}/content", file.id),
    ] {
        let response = app.get_as(&path, &bob_token).await;
        assert_problem(&response, StatusCode::NOT_FOUND, "not_found");
    }
    let rename = app
        .send_if_match(
            Method::PATCH,
            &format!("/api/v1/files/{}", file.id),
            &bob_token,
            1,
            Some(&json!({ "name": "mine.pdf" })),
        )
        .await;
    assert_problem(&rename, StatusCode::NOT_FOUND, "not_found");
    let delete = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{}", file.id),
            &bob_token,
            1,
            None,
        )
        .await;
    assert_problem(&delete, StatusCode::NOT_FOUND, "not_found");

    // Uploading into someone else's space is refused before the body is read.
    let upload = app
        .upload(
            &bob_token,
            alice.personal_space,
            Some("x.pdf"),
            &samples::pdf("x"),
        )
        .await;
    assert_problem(&upload, StatusCode::FORBIDDEN, "forbidden");

    let by_space = app
        .get_as(
            &format!("/api/v1/files?space_id={}", alice.personal_space),
            &bob_token,
        )
        .await;
    assert_eq!(by_space.status, StatusCode::OK);
    assert_eq!(by_space.value()["items"], json!([]));
    let all = app.get_as("/api/v1/files?scope=all", &bob_token).await;
    assert_eq!(all.value()["items"], json!([]));

    // Row-level security on its own, as thuis_app: Bob's context sees no row.
    let mut tx = app.db.scoped(bob.id, false).begin().await.unwrap();
    let seen = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM core.files WHERE id = $1"#,
        file.id
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(seen, 0);
    let updated = sqlx::query!(
        "UPDATE core.files SET original_name = 'stolen' WHERE id = $1",
        file.id
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(updated.rows_affected(), 0);
    let hash = ContentHash::of(b"x");
    let insert = sqlx::query!(
        "INSERT INTO core.files (space_id, sha256, mime, bytes) VALUES ($1, $2, 'application/pdf', 1)",
        alice.personal_space,
        hash.as_bytes().as_slice(),
    )
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert_eq!(crate::sqlstate(&insert).as_deref(), Some("42501"));
}

#[tokio::test]
async fn a_viewer_can_download_but_not_upload_or_change() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, alice.id, SpaceRole::Editor, None)
        .await;
    app.db
        .add_member(home, bob.id, SpaceRole::Viewer, None)
        .await;
    let alice_token = app.db.session(alice.id).await;
    let bob_token = app.db.session(bob.id).await;
    let pdf = samples::pdf("manual");

    let file: FileRecord = app
        .upload(&alice_token, home, Some("manual.pdf"), &pdf)
        .await
        .json();

    let download = app
        .get_as(&format!("/api/v1/files/{}/content", file.id), &bob_token)
        .await;
    assert_eq!(download.status, StatusCode::OK);
    assert_eq!(download.body.as_ref(), pdf.as_slice());

    let upload = app
        .upload(&bob_token, home, Some("mine.pdf"), &samples::pdf("bob"))
        .await;
    assert_problem(&upload, StatusCode::FORBIDDEN, "forbidden");
    assert!(
        upload.value()["detail"]
            .as_str()
            .unwrap()
            .contains("viewer"),
        "{}",
        upload.text()
    );
    let rename = app
        .send_if_match(
            Method::PATCH,
            &format!("/api/v1/files/{}", file.id),
            &bob_token,
            1,
            Some(&json!({ "name": "renamed" })),
        )
        .await;
    assert_problem(&rename, StatusCode::FORBIDDEN, "forbidden");
    let delete = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{}", file.id),
            &bob_token,
            1,
            None,
        )
        .await;
    assert_problem(&delete, StatusCode::FORBIDDEN, "forbidden");

    // An expired editor membership grants nothing.
    let carol = app.db.user("Carol").await;
    let expired = chrono::Utc::now() - chrono::Duration::hours(1);
    app.db
        .add_member(home, carol.id, SpaceRole::Editor, Some(expired))
        .await;
    let carol_token = app.db.session(carol.id).await;
    let upload = app
        .upload(&carol_token, home, Some("late.pdf"), &samples::pdf("carol"))
        .await;
    assert_problem(&upload, StatusCode::FORBIDDEN, "forbidden");

    // The editor renames and deletes, with If-Match.
    let missing = app
        .send(
            Method::DELETE,
            &format!("/api/v1/files/{}", file.id),
            Some(&alice_token),
            None::<&Value>,
        )
        .await;
    assert_problem(
        &missing,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
    );
    let renamed = app
        .send_if_match(
            Method::PATCH,
            &format!("/api/v1/files/{}", file.id),
            &alice_token,
            1,
            Some(&json!({ "name": "../../Handleiding" })),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text());
    assert_eq!(renamed.header("etag"), Some("\"2\""));
    assert_eq!(renamed.value()["name"], "Handleiding.pdf");
    let stale = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{}", file.id),
            &alice_token,
            1,
            None,
        )
        .await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let deleted = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{}", file.id),
            &alice_token,
            2,
            None,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let gone = app
        .get_as(&format!("/api/v1/files/{}/content", file.id), &alice_token)
        .await;
    assert_problem(&gone, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn size_and_type_limits() {
    let env: HashMap<String, String> = [("THUIS_FILES_MAX_MB".to_owned(), "1".to_owned())].into();
    let app = TestApp::with_modules_and_env(ModuleRegistry::new(), env).await;
    let alice = app.db.user("Alice").await;
    let token = app.db.session(alice.id).await;

    let mut big = samples::pdf("big");
    big.resize(1024 * 1024 + 1, b' ');
    // Refused from Content-Length, before reading.
    let declared = app
        .upload(&token, alice.personal_space, Some("big.pdf"), &big)
        .await;
    assert_problem(
        &declared,
        StatusCode::PAYLOAD_TOO_LARGE,
        "payload_too_large",
    );
    // Without Content-Length: refused while streaming.
    let streamed = app
        .request(
            Request::post(format!("/api/v1/files?space_id={}", alice.personal_space))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from_stream(futures_util::stream::iter(
                    big.chunks(64 * 1024)
                        .map(|c| Ok::<_, std::io::Error>(c.to_vec()))
                        .collect::<Vec<_>>(),
                )))
                .unwrap(),
        )
        .await;
    assert_problem(
        &streamed,
        StatusCode::PAYLOAD_TOO_LARGE,
        "payload_too_large",
    );
    // Exactly at the limit is fine.
    big.truncate(1024 * 1024);
    let at_limit = app
        .upload(&token, alice.personal_space, Some("big.pdf"), &big)
        .await;
    assert_eq!(at_limit.status, StatusCode::CREATED, "{}", at_limit.text());

    let zip = app
        .upload(&token, alice.personal_space, Some("a.zip"), &samples::zip())
        .await;
    assert_problem(
        &zip,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "unsupported_media_type",
    );
    // A declared PDF content type does not help: the bytes decide.
    let html = app
        .upload(
            &token,
            alice.personal_space,
            Some("page.pdf"),
            &samples::binary_text(),
        )
        .await;
    assert_problem(
        &html,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "unsupported_media_type",
    );
    let empty = app
        .upload(&token, alice.personal_space, Some("empty.pdf"), b"")
        .await;
    assert_problem(&empty, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // Nothing refused left a temp file or a blob behind.
    let tmp = std::fs::read_dir(app.files_dir().join("tmp"))
        .unwrap()
        .count();
    assert_eq!(tmp, 0);
    assert_eq!(app.blob_count(), 1);
}

#[tokio::test]
async fn identical_content_is_stored_once() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, alice.id, SpaceRole::Owner, None)
        .await;
    let token = app.db.session(alice.id).await;
    let pdf = samples::pdf("same");

    let first: FileRecord = app
        .upload(&token, alice.personal_space, Some("one.pdf"), &pdf)
        .await
        .json();
    let second: FileRecord = app.upload(&token, home, Some("two.pdf"), &pdf).await.json();
    assert_ne!(first.id, second.id);
    assert_eq!(first.sha256, second.sha256);
    assert_eq!(app.blob_count(), 1);
    let blob = app.file_store().blob_path(&ContentHash::of(&pdf));
    assert!(blob.starts_with(app.files_dir()));
    assert_eq!(std::fs::read(blob).unwrap(), pdf);

    let other: FileRecord = app
        .upload(&token, home, Some("three.pdf"), &samples::pdf("other"))
        .await
        .json();
    assert_ne!(other.sha256, first.sha256);
    assert_eq!(app.blob_count(), 2);
}

#[tokio::test]
async fn names_cannot_reach_outside_the_store_or_into_headers() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let token = app.db.session(alice.id).await;

    for (raw, stored) in [
        ("../../etc/passwd", "passwd.pdf"),
        ("..\\..\\windows\\boot.ini", "boot.ini"),
        ("/var/lib/thuis/files/aa/bb/x", "x.pdf"),
        ("..", "file.pdf"),
        (".bashrc", "bashrc.pdf"),
        ("evil\"\r\nSet-Cookie: a=b", "evil\"Set-Cookie: a=b.pdf"),
    ] {
        let response = app
            .upload(&token, alice.personal_space, Some(raw), &samples::pdf(raw))
            .await;
        assert_eq!(
            response.status,
            StatusCode::CREATED,
            "{raw}: {}",
            response.text()
        );
        let file: FileRecord = response.json();
        assert_eq!(file.name, stored, "{raw}");
        let download = app
            .get_as(&format!("/api/v1/files/{}/content", file.id), &token)
            .await;
        let disposition = download.header("content-disposition").unwrap();
        assert!(
            !disposition.contains('\r') && !disposition.contains('\n'),
            "{disposition}"
        );
        assert!(
            disposition.starts_with("attachment; filename=\""),
            "{disposition}"
        );
    }
    // Only blobs and the temp directory exist under the root; nothing was
    // written where a name pointed.
    for entry in std::fs::read_dir(app.files_dir()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert!(
            name == "tmp" || (name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())),
            "{name}"
        );
    }
    assert_eq!(app.blob_count(), 6);

    let bad_header = app
        .request(
            Request::post(format!("/api/v1/files?space_id={}", alice.personal_space))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header("x-file-name", "%FF%FE.pdf")
                .body(Body::from(samples::pdf("x")))
                .unwrap(),
        )
        .await;
    assert_problem(&bad_header, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
}

#[tokio::test]
async fn agents_cannot_use_files() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Admin").await;
    let agent = app.db.agent_session(admin.id, &["printing.agent"]).await;
    let response = app.get_as("/api/v1/files", &agent).await;
    assert_problem(&response, StatusCode::FORBIDDEN, "forbidden");
    let none = app.get("/api/v1/files").await;
    assert_problem(&none, StatusCode::UNAUTHORIZED, "unauthenticated");
}
