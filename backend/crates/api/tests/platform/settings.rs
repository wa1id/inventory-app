//! Settings: scopes, who may change what, If-Match.

use http::{Method, StatusCode};
use serde_json::{Value, json};
use thuis_kernel::SpaceRole;
use thuis_kernel::settings::{self, SettingValue};
use thuis_testkit::TestApp;

use crate::assert_problem;

#[tokio::test]
async fn household_settings_are_changed_by_the_admin_with_if_match() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Admin").await;
    let alice = app.db.user("Alice").await;
    let admin_token = app.db.session(admin.id).await;
    let alice_token = app.db.session(alice.id).await;
    let path = "/api/v1/settings/global/household.name";

    let all: Vec<SettingValue> = app
        .get_as("/api/v1/settings/global", &alice_token)
        .await
        .json();
    let name = all.iter().find(|s| s.key == "household.name").unwrap();
    assert_eq!(
        (name.value.clone(), name.is_default, name.version),
        (json!("Thuis"), true, 0)
    );
    let one = app.get_as(path, &alice_token).await;
    assert_eq!(one.header("etag"), Some("\"0\""));

    let body = json!({ "value": "De Vos" });
    let member = app
        .send_if_match(Method::PUT, path, &alice_token, 0, Some(&body))
        .await;
    assert_problem(&member, StatusCode::FORBIDDEN, "forbidden");
    let missing = app
        .send(Method::PUT, path, Some(&admin_token), Some(&body))
        .await;
    assert_problem(
        &missing,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
    );
    let invalid = app
        .send_if_match(
            Method::PUT,
            path,
            &admin_token,
            0,
            Some(&json!({ "value": 42 })),
        )
        .await;
    assert_problem(&invalid, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert!(
        invalid.value()["detail"]
            .as_str()
            .unwrap()
            .contains("1 to 80")
    );

    let saved = app
        .send_if_match(Method::PUT, path, &admin_token, 0, Some(&body))
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    assert_eq!(saved.header("etag"), Some("\"1\""));
    let saved: SettingValue = saved.json();
    assert_eq!(
        (saved.value, saved.is_default, saved.updated_by),
        (json!("De Vos"), false, Some(admin.id))
    );
    // Someone else's change in between: 412, nothing overwritten.
    let lost = app
        .send_if_match(
            Method::PUT,
            path,
            &admin_token,
            0,
            Some(&json!({ "value": "Other" })),
        )
        .await;
    assert_problem(
        &lost,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let seen: SettingValue = app.get_as(path, &alice_token).await.json();
    assert_eq!(seen.value, json!("De Vos"));

    let unknown = app
        .get_as("/api/v1/settings/global/household.color", &alice_token)
        .await;
    assert_problem(&unknown, StatusCode::NOT_FOUND, "not_found");
    let wrong_scope = app
        .get_as("/api/v1/settings/global/space.color", &alice_token)
        .await;
    assert_problem(&wrong_scope, StatusCode::NOT_FOUND, "not_found");

    let reset = app
        .send_if_match(Method::DELETE, path, &admin_token, 1, None)
        .await;
    assert_eq!(reset.status, StatusCode::OK);
    assert_eq!(reset.json::<SettingValue>().value, json!("Thuis"));

    // Agents have no settings.
    let agent = app
        .db
        .agent_session(admin.id, &["system.backup_report"])
        .await;
    let denied = app.get_as("/api/v1/settings/global", &agent).await;
    assert_problem(&denied, StatusCode::FORBIDDEN, "forbidden");
}

#[tokio::test]
async fn space_settings_follow_space_roles() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Admin").await;
    let owner = app.db.user("Owner").await;
    let editor = app.db.user("Editor").await;
    let outsider = app.db.user("Outsider").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, owner.id, SpaceRole::Owner, None)
        .await;
    app.db
        .add_member(home, editor.id, SpaceRole::Editor, None)
        .await;
    let path = format!("/api/v1/settings/spaces/{home}/space.color");
    let owner_token = app.db.session(owner.id).await;
    let editor_token = app.db.session(editor.id).await;
    let outsider_token = app.db.session(outsider.id).await;
    let admin_token = app.db.session(admin.id).await;

    let read: SettingValue = app.get_as(&path, &editor_token).await.json();
    assert_eq!(read.value, json!("blue"));
    let outsider_read = app.get_as(&path, &outsider_token).await;
    assert_problem(&outsider_read, StatusCode::FORBIDDEN, "forbidden");
    let outsider_list = app
        .get_as(&format!("/api/v1/settings/spaces/{home}"), &outsider_token)
        .await;
    assert_problem(&outsider_list, StatusCode::FORBIDDEN, "forbidden");

    let green = json!({ "value": "green" });
    let by_editor = app
        .send_if_match(Method::PUT, &path, &editor_token, 0, Some(&green))
        .await;
    assert_problem(&by_editor, StatusCode::FORBIDDEN, "forbidden");
    let by_owner = app
        .send_if_match(Method::PUT, &path, &owner_token, 0, Some(&green))
        .await;
    assert_eq!(by_owner.status, StatusCode::OK, "{}", by_owner.text());
    let bad = app
        .send_if_match(
            Method::PUT,
            &path,
            &owner_token,
            1,
            Some(&json!({ "value": "#00ff00" })),
        )
        .await;
    assert_problem(&bad, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let by_admin = app
        .send_if_match(
            Method::PUT,
            &path,
            &admin_token,
            1,
            Some(&json!({ "value": "teal" })),
        )
        .await;
    assert_eq!(by_admin.status, StatusCode::OK);

    // Row-level security on its own: the editor cannot write the row, the
    // outsider cannot read it.
    let mut tx = app.db.scoped(editor.id, false).begin().await.unwrap();
    let changed = sqlx::query!(
        "UPDATE core.settings SET value = '\"red\"' WHERE space_id = $1",
        home
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(changed.rows_affected(), 0);
    drop(tx);
    let mut tx = app.db.scoped(outsider.id, false).begin().await.unwrap();
    let visible = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM core.settings WHERE space_id = $1"#,
        home
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(visible, 0);
    drop(tx);

    // Kernel code reads the value that applies.
    let mut tx = app.db.scoped(editor.id, false).begin().await.unwrap();
    let color: String = settings::effective_as(&mut tx, "space.color", Some(home), None)
        .await
        .unwrap();
    assert_eq!(color, "teal");
    let other: String =
        settings::effective_as(&mut tx, "space.color", Some(editor.personal_space), None)
            .await
            .unwrap();
    assert_eq!(other, "blue");
    let name: String =
        settings::effective_as(&mut tx, "household.name", Some(home), Some(editor.id))
            .await
            .unwrap();
    assert_eq!(name, "Thuis");
}

#[tokio::test]
async fn personal_settings_belong_to_their_person() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let home = app.db.shared_space("Home").await;
    let alice_token = app.db.session(alice.id).await;
    let bob_token = app.db.session(bob.id).await;
    let path = "/api/v1/settings/me/person.home_space";

    let saved = app
        .send_if_match(
            Method::PUT,
            path,
            &alice_token,
            0,
            Some(&json!({ "value": home.to_string() })),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    let mine: Vec<SettingValue> = app.get_as("/api/v1/settings/me", &alice_token).await.json();
    assert_eq!(mine[0].value, json!(home.to_string()));
    let bobs: SettingValue = app.get_as(path, &bob_token).await.json();
    assert_eq!((bobs.value, bobs.is_default), (Value::Null, true));
    let invalid = app
        .send_if_match(
            Method::PUT,
            path,
            &bob_token,
            0,
            Some(&json!({ "value": "kitchen" })),
        )
        .await;
    assert_problem(&invalid, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let unknown_field = app
        .send_if_match(
            Method::PUT,
            path,
            &bob_token,
            0,
            Some(&json!({ "value": null, "x": 1 })),
        )
        .await;
    assert_problem(&unknown_field, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    let mut tx = app.db.scoped(bob.id, false).begin().await.unwrap();
    let visible = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM core.settings WHERE user_id = $1"#,
        alice.id
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(visible, 0);
    drop(tx);

    let reset = app
        .send_if_match(Method::DELETE, path, &alice_token, 1, None)
        .await;
    assert_eq!(reset.status, StatusCode::OK);
    // Resetting a default is a no-op.
    let again = app
        .send_if_match(Method::DELETE, path, &alice_token, 1, None)
        .await;
    assert_eq!(again.status, StatusCode::OK);
}
