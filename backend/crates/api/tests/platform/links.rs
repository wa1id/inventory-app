//! Entity links: same space only, row-level security, registered kinds.

use http::{Method, StatusCode};
use serde_json::{Value, json};
use thuis_kernel::SpaceRole;
use thuis_kernel::files::FileRecord;
use thuis_kernel::links::{self, EntityRef, Link, NewLink};
use thuis_testkit::TestApp;
use thuis_testkit::areas::platform::samples;

use crate::assert_problem;

fn link_body(from: uuid::Uuid, to: uuid::Uuid, relation: &str) -> Value {
    json!({
        "from": { "kind": "core.file", "id": from },
        "to": { "kind": "core.file", "id": to },
        "relation": relation,
    })
}

#[tokio::test]
async fn links_join_records_of_one_space() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let carol = app.db.user("Carol").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, alice.id, SpaceRole::Editor, None)
        .await;
    app.db
        .add_member(home, bob.id, SpaceRole::Viewer, None)
        .await;
    let alice_token = app.db.session(alice.id).await;
    let bob_token = app.db.session(bob.id).await;
    let carol_token = app.db.session(carol.id).await;

    let upload = |space, marker: &'static str| {
        let app = &app;
        let token = alice_token.clone();
        async move {
            app.upload(&token, space, Some(marker), &samples::pdf(marker))
                .await
                .json::<FileRecord>()
        }
    };
    let label = upload(home, "label").await;
    let receipt = upload(home, "receipt").await;
    let private = upload(alice.personal_space, "private").await;

    let created = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&alice_token),
            Some(&link_body(label.id, receipt.id, "receipt")),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    let link: Link = created.json();
    assert_eq!(link.space_id, home);
    assert_eq!(link.created_by, Some(alice.id));
    // The same link again: the existing one.
    let again = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&alice_token),
            Some(&link_body(label.id, receipt.id, "receipt")),
        )
        .await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json::<Link>().id, link.id);

    // Across spaces, to itself, unknown kinds, bad relations: refused.
    let across = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&alice_token),
            Some(&link_body(label.id, private.id, "receipt")),
        )
        .await;
    assert_problem(&across, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let itself = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&alice_token),
            Some(&link_body(label.id, label.id, "copy")),
        )
        .await;
    assert_problem(&itself, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let unknown = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&alice_token),
            Some(&json!({
                "from": { "kind": "core.users", "id": alice.id },
                "to": { "kind": "core.file", "id": label.id },
                "relation": "owner",
            })),
        )
        .await;
    assert_problem(&unknown, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let relation = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&alice_token),
            Some(&link_body(label.id, receipt.id, "Drop Table")),
        )
        .await;
    assert_problem(&relation, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // A viewer sees links but cannot make or remove them.
    let listed = app
        .get_as(
            &format!("/api/v1/links?kind=core.file&id={}", receipt.id),
            &bob_token,
        )
        .await;
    assert_eq!(listed.status, StatusCode::OK, "{}", listed.text());
    assert_eq!(listed.value()["items"][0]["id"], json!(link.id));
    let viewer_link = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&bob_token),
            Some(&link_body(receipt.id, label.id, "label")),
        )
        .await;
    assert_problem(&viewer_link, StatusCode::FORBIDDEN, "forbidden");
    let viewer_unlink = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/links/{}", link.id),
            &bob_token,
            1,
            None,
        )
        .await;
    assert_problem(&viewer_unlink, StatusCode::FORBIDDEN, "forbidden");

    // Outsiders cannot see the records, so cannot link or list them.
    let outsider = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&carol_token),
            Some(&link_body(label.id, receipt.id, "copy")),
        )
        .await;
    assert_problem(&outsider, StatusCode::NOT_FOUND, "not_found");
    let outsider_list = app
        .get_as(
            &format!("/api/v1/links?kind=core.file&id={}", receipt.id),
            &carol_token,
        )
        .await;
    assert_problem(&outsider_list, StatusCode::NOT_FOUND, "not_found");
    let outsider_unlink = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/links/{}", link.id),
            &carol_token,
            1,
            None,
        )
        .await;
    assert_problem(&outsider_unlink, StatusCode::NOT_FOUND, "not_found");
    let mut tx = app.db.scoped(carol.id, false).begin().await.unwrap();
    let rows = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.entity_links"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(rows, 0);
    drop(tx);

    // The editor unlinks with If-Match.
    let stale = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/links/{}", link.id),
            &alice_token,
            7,
            None,
        )
        .await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let unlinked = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/links/{}", link.id),
            &alice_token,
            1,
            None,
        )
        .await;
    assert_eq!(unlinked.status, StatusCode::NO_CONTENT);
    let listed = app
        .get_as(
            &format!("/api/v1/links?kind=core.file&id={}", label.id),
            &alice_token,
        )
        .await;
    assert_eq!(listed.value()["items"], json!([]));

    // A deleted record cannot be linked.
    let deleted = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{}", receipt.id),
            &alice_token,
            1,
            None,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let to_deleted = app
        .send(
            Method::POST,
            "/api/v1/links",
            Some(&alice_token),
            Some(&link_body(label.id, receipt.id, "receipt")),
        )
        .await;
    assert_problem(&to_deleted, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn the_kernel_api_links_from_module_code() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let token = app.db.session(alice.id).await;
    let a: FileRecord = app
        .upload(&token, alice.personal_space, Some("a"), &samples::pdf("a"))
        .await
        .json();
    let b: FileRecord = app
        .upload(&token, alice.personal_space, Some("b"), &samples::pdf("b"))
        .await
        .json();

    let mut tx = app.db.scoped(alice.id, false).begin().await.unwrap();
    let new = NewLink {
        from: EntityRef::new("core.file", a.id),
        to: EntityRef::new("core.file", b.id),
        relation: "page".into(),
    };
    let (link, created) = links::link(&mut tx, &new).await.unwrap();
    assert!(created);
    let (same, created) = links::link(&mut tx, &new).await.unwrap();
    assert!(!created);
    assert_eq!(same.id, link.id);
    assert_eq!(
        links::links_of(&mut tx, &EntityRef::new("core.file", b.id))
            .await
            .unwrap(),
        vec![link.clone()]
    );
    assert!(links::unlink(&mut tx, link.id).await.unwrap());
    assert!(!links::unlink(&mut tx, link.id).await.unwrap());
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn entity_kinds_are_read_only_for_the_app() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let mut tx = app.db.scoped(alice.id, false).begin().await.unwrap();
    let kinds = sqlx::query_scalar!("SELECT kind FROM core.entity_kinds ORDER BY kind")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert!(kinds.contains(&"core.file".to_owned()));
    let err = sqlx::query!(
        "INSERT INTO core.entity_kinds (kind, table_name) VALUES ('core.user', 'core.users')"
    )
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert_eq!(crate::sqlstate(&err).as_deref(), Some("42501"));
    drop(tx);

    let mut tx = app.db.system().begin().await.unwrap();
    let err = sqlx::query!("UPDATE core.entity_kinds SET table_name = 'core.users'")
        .execute(&mut *tx)
        .await
        .unwrap_err();
    assert_eq!(crate::sqlstate(&err).as_deref(), Some("42501"));
}
