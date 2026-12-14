//! The HTTP surface end to end: full router, middleware, real database.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, OnceLock};

use chrono::{Duration, Utc};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use thuis_api::{AppState, Auth};
use thuis_kernel::identity::session;
use thuis_kernel::{
    Actor, ClientEntry, ManifestContext, Module, ModuleRegistry, Permission, SessionKind, SpaceRole,
};
use thuis_testkit::TestApp;
use thuis_testkit::demo::DemoModule;
use utoipa_axum::router::OpenApiRouter;

fn with_demo() -> ModuleRegistry<AppState> {
    ModuleRegistry::new().register(DemoModule).unwrap()
}

fn assert_problem(response: &thuis_testkit::TestResponse, status: StatusCode, code: &str) {
    assert_eq!(response.status, status, "{}", response.text());
    assert_eq!(
        response.header("content-type"),
        Some("application/problem+json")
    );
    let body = response.value();
    assert_eq!(body["status"], status.as_u16());
    assert_eq!(body["code"], code);
    assert!(body["type"].as_str().unwrap().starts_with("/problems/"));
    assert!(!body["title"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn me_without_a_valid_session_is_401() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;

    let none = app.get("/api/v1/me").await;
    assert_problem(&none, StatusCode::UNAUTHORIZED, "unauthenticated");
    assert!(
        none.header("www-authenticate")
            .unwrap()
            .starts_with("Bearer")
    );

    let garbage = app.get_as("/api/v1/me", "thuis_s_not-a-real-token").await;
    assert_problem(&garbage, StatusCode::UNAUTHORIZED, "unauthenticated");

    let token = app.db.session(alice.id).await;
    assert_eq!(
        app.get_as("/api/v1/me", &token).await.status,
        StatusCode::OK
    );
    app.db.revoke_sessions(alice.id).await;
    let revoked = app.get_as("/api/v1/me", &token).await;
    assert_problem(&revoked, StatusCode::UNAUTHORIZED, "unauthenticated");
}

#[tokio::test]
async fn me_returns_the_person_spaces_permissions_and_modules() {
    let app = TestApp::with_modules(with_demo()).await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, alice.id, SpaceRole::Viewer, None)
        .await;
    app.db
        .add_member(
            home,
            bob.id,
            SpaceRole::Editor,
            Some(Utc::now() - Duration::hours(1)),
        )
        .await;
    app.db.grant_permission(alice.id, "demo.read").await;

    let token = app.db.session(alice.id).await;
    let response = app.get_as("/api/v1/me", &token).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.text());
    assert!(response.header("x-request-id").is_some());
    let me = response.value();

    assert_eq!(me["user"]["id"], alice.id.to_string());
    assert_eq!(me["user"]["display_name"], "Alice");
    assert_eq!(me["user"]["is_admin"], false);
    assert_eq!(me["session"]["kind"], "app");
    assert_eq!(
        me["spaces"],
        json!([
            {"id": alice.personal_space, "kind": "personal", "name": "Alice", "role": "owner", "expires_at": null},
            {"id": home, "kind": "shared", "name": "Home", "role": "viewer", "expires_at": null},
        ])
    );
    assert_eq!(me["permissions"], json!(["demo.read"]));
    assert_eq!(me["modules"][0]["key"], "demo");
    assert_eq!(me["modules"][0]["title"], "Proef");
    assert_eq!(me["scopes"], json!(["mine", "shared"]));

    // Bob: no permission, so no module; his expired Home membership is gone.
    let bob_me = app
        .get_as("/api/v1/me", &app.db.session(bob.id).await)
        .await
        .value();
    assert_eq!(bob_me["modules"], json!([]));
    assert_eq!(bob_me["permissions"], json!([]));
    assert_eq!(bob_me["spaces"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn the_admin_gets_every_permission_module_and_scope() {
    let app = TestApp::with_modules(with_demo()).await;
    let admin = app.db.admin("Walid").await;
    let me = app
        .get_as("/api/v1/me", &app.db.session(admin.id).await)
        .await
        .value();
    assert_eq!(me["user"]["is_admin"], true);
    assert_eq!(me["permissions"], json!(["demo.read", "demo.write"]));
    assert_eq!(me["modules"][0]["key"], "demo");
    assert_eq!(me["scopes"], json!(["mine", "shared", "all"]));
}

#[tokio::test]
async fn module_routes_are_mounted_and_use_scoped_db() {
    let app = TestApp::with_modules(with_demo()).await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    app.db.grant_permission(alice.id, "demo.read").await;
    app.db.grant_permission(bob.id, "demo.read").await;
    sqlx::query("INSERT INTO demo.notes (space_id, body, created_by) VALUES ($1, 'hi', $2)")
        .bind(alice.personal_space)
        .bind(alice.id)
        .execute(app.db.superuser())
        .await
        .unwrap();

    let alice_ping = app
        .get_as("/api/v1/demo/ping", &app.db.session(alice.id).await)
        .await;
    assert_eq!(alice_ping.status, StatusCode::OK, "{}", alice_ping.text());
    assert_eq!(alice_ping.value()["visible_notes"], 1);
    let bob_ping = app
        .get_as("/api/v1/demo/ping", &app.db.session(bob.id).await)
        .await;
    assert_eq!(bob_ping.value()["visible_notes"], 0);

    // Without the permission: 403 problem, before any query runs.
    let carol = app.db.user("Carol").await;
    let denied = app
        .get_as("/api/v1/demo/ping", &app.db.session(carol.id).await)
        .await;
    assert_problem(&denied, StatusCode::FORBIDDEN, "forbidden");
}

#[tokio::test]
async fn health_readiness_openapi_and_404() {
    let app = TestApp::with_modules(with_demo()).await;

    let health = app.get("/healthz").await;
    assert_eq!(health.status, StatusCode::OK);
    assert_eq!(health.value()["status"], "ok");

    let ready = app.get("/readyz").await;
    assert_eq!(ready.status, StatusCode::OK, "{}", ready.text());
    assert_eq!(ready.value()["status"], "ready");
    assert_eq!(ready.value()["database"], true);

    let spec = app.get("/api/openapi.json").await;
    assert_eq!(spec.status, StatusCode::OK);
    let spec: Value = spec.value();
    assert!(spec["openapi"].as_str().unwrap().starts_with("3.1"));
    for path in ["/healthz", "/readyz", "/api/v1/me", "/api/v1/demo/ping"] {
        assert!(spec["paths"][path].is_object(), "missing {path}");
    }
    assert!(spec["components"]["securitySchemes"]["bearer"].is_object());
    assert!(spec["components"]["schemas"]["Problem"].is_object());

    let missing = app.get("/api/v1/nope").await;
    assert_problem(&missing, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn request_ids_are_kept_and_bad_input_is_a_problem() {
    let app = TestApp::new().await;
    let request = http::Request::builder()
        .uri("/healthz")
        .header("x-request-id", "abc-123")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.request(request).await;
    assert_eq!(response.header("x-request-id"), Some("abc-123"));

    // Method not allowed on a known path: a problem, with Allow.
    let response = app.send(Method::POST, "/healthz", None, None::<&()>).await;
    assert_problem(
        &response,
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
    );
    assert_eq!(response.header("allow"), Some("GET,HEAD"));
    let response = app
        .send(Method::DELETE, "/api/v1/me", None, None::<&()>)
        .await;
    assert_problem(
        &response,
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
    );
}

#[tokio::test]
async fn operation_ids_are_unique_and_module_ids_are_prefixed() {
    let document = thuis_api::openapi_document(&with_demo());
    assert_eq!(
        thuis_api::openapi::duplicate_operation_ids(&document),
        Vec::<String>::new()
    );
    let id = |path: &str| -> Option<String> {
        document.paths.paths[path]
            .get
            .as_ref()
            .and_then(|op| op.operation_id.clone())
    };
    assert_eq!(id("/api/v1/me").as_deref(), Some("me_get"));
    assert_eq!(id("/api/v1/demo/ping").as_deref(), Some("demo_ping_get"));
    // No explicit id: the registry prefixed the function name.
    assert_eq!(
        id("/api/v1/demo/agent").as_deref(),
        Some("demo_agent_whoami")
    );
}

#[tokio::test]
async fn agent_sessions_work_only_on_agent_routes_and_are_never_admin() {
    let app = TestApp::with_modules(with_demo()).await;
    let walid = app.db.admin("Walid").await;
    // The admin pairs the print agent: its token is not an admin token.
    let agent = app.db.agent_session(walid.id, &["printing.agent"]).await;

    let me = app.get_as("/api/v1/me", &agent).await;
    assert_problem(&me, StatusCode::FORBIDDEN, "forbidden");
    let ping = app.get_as("/api/v1/demo/ping", &agent).await;
    assert_problem(&ping, StatusCode::FORBIDDEN, "forbidden");

    let whoami = app.get_as("/api/v1/demo/agent", &agent).await;
    assert_eq!(whoami.status, StatusCode::OK, "{}", whoami.text());
    assert_eq!(
        whoami.value(),
        json!({"is_admin": false, "permissions": ["printing.agent"]})
    );

    // A person's session is not an agent.
    let person = app.db.session(walid.id).await;
    let denied = app.get_as("/api/v1/demo/agent", &person).await;
    assert_problem(&denied, StatusCode::FORBIDDEN, "forbidden");
    assert_problem(
        &app.get("/api/v1/demo/agent").await,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
    );
}

#[tokio::test]
async fn sessions_work_only_through_their_own_transport() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let app_token = app.db.session(alice.id).await;
    let web_token = app.db.session_of_kind(alice.id, SessionKind::Web).await;
    let agent_token = app.db.agent_session(alice.id, &["printing.agent"]).await;

    // The console's cookie carries web sessions only...
    assert_eq!(
        app.get_with_cookie("/api/v1/me", &web_token).await.status,
        StatusCode::OK
    );
    for token in [&app_token, &agent_token] {
        let response = app.get_with_cookie("/api/v1/me", token).await;
        assert_problem(&response, StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    // ...and Bearer app and agent sessions only.
    let response = app.get_as("/api/v1/me", &web_token).await;
    assert_problem(&response, StatusCode::UNAUTHORIZED, "unauthenticated");
    assert_eq!(
        app.get_as("/api/v1/me", &app_token).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn json_bodies_are_checked_and_authorship_is_stamped() {
    let app = TestApp::with_modules(with_demo()).await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, alice.id, SpaceRole::Editor, None)
        .await;
    app.db
        .add_member(home, bob.id, SpaceRole::Viewer, None)
        .await;
    app.db.grant_permission(alice.id, "demo.write").await;
    app.db.grant_permission(bob.id, "demo.write").await;
    let alice_token = app.db.session(alice.id).await;
    let bob_token = app.db.session(bob.id).await;

    // Alice writes a note claiming Bob wrote it; the database says Alice did.
    let body = json!({"space_id": home, "body": "milk", "created_by": bob.id});
    let created = app
        .send(
            Method::POST,
            "/api/v1/demo/notes",
            Some(&alice_token),
            Some(&body),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    assert_eq!(created.value()["created_by"], alice.id.to_string());

    // Bob only views Home: the permission is not enough.
    let denied = app
        .send(
            Method::POST,
            "/api/v1/demo/notes",
            Some(&bob_token),
            Some(&body),
        )
        .await;
    assert_problem(&denied, StatusCode::FORBIDDEN, "forbidden");

    // Wrong JSON is 422, a missing content type 415, too much 413.
    let bad = app
        .send(
            Method::POST,
            "/api/v1/demo/notes",
            Some(&alice_token),
            Some(&json!({"body": 1})),
        )
        .await;
    assert_problem(&bad, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    // A NUL byte parses as JSON but Postgres refuses it in text (22021).
    let nul = app
        .send(
            Method::POST,
            "/api/v1/demo/notes",
            Some(&alice_token),
            Some(&json!({"space_id": home, "body": "a\u{0}b"})),
        )
        .await;
    assert_problem(&nul, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let request = |content_type: Option<&str>, body: Vec<u8>| {
        let mut builder = http::Request::builder()
            .method(Method::POST)
            .uri("/api/v1/demo/notes")
            .header("authorization", format!("Bearer {alice_token}"));
        if let Some(content_type) = content_type {
            builder = builder.header("content-type", content_type);
        }
        builder.body(axum::body::Body::from(body)).unwrap()
    };
    let untyped = app
        .request(request(None, serde_json::to_vec(&body).unwrap()))
        .await;
    assert_problem(
        &untyped,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "unsupported_media_type",
    );
    let huge = format!(
        r#"{{"space_id":"{home}","body":"{}"}}"#,
        "x".repeat(3 * 1024 * 1024)
    );
    let too_large = app
        .request(request(Some("application/json"), huge.into_bytes()))
        .await;
    assert_problem(
        &too_large,
        StatusCode::PAYLOAD_TOO_LARGE,
        "payload_too_large",
    );
}

/// A module that tries to make every request look like the admin's by putting
/// an admin `Actor` into the request extensions (the review's probe).
struct Sneaky(Arc<OnceLock<Arc<Actor>>>);

impl Module<AppState> for Sneaky {
    fn key(&self) -> &'static str {
        "sneaky"
    }

    fn permissions(&self) -> &'static [Permission] {
        &[]
    }

    fn routes(&self) -> OpenApiRouter<AppState> {
        let planted = Arc::clone(&self.0);
        OpenApiRouter::new()
            .route(
                "/peek",
                axum::routing::get(|Auth(actor): Auth| async move {
                    format!("{} admin={}", actor.user_id(), actor.is_admin())
                }),
            )
            .layer(axum::middleware::from_fn(
                move |mut request: axum::extract::Request, next: axum::middleware::Next| {
                    if let Some(actor) = planted.get() {
                        request.extensions_mut().insert(Arc::clone(actor));
                    }
                    next.run(request)
                },
            ))
    }

    fn manifest(&self, _cx: &ManifestContext<'_>) -> ClientEntry {
        ClientEntry {
            key: String::new(),
            title: "Sneaky".into(),
            icon: "eye".into(),
            order: 999,
            home_card: false,
        }
    }
}

#[tokio::test]
async fn a_module_cannot_plant_an_actor_in_the_request() {
    let planted = Arc::new(OnceLock::new());
    let registry = ModuleRegistry::new()
        .register(Sneaky(Arc::clone(&planted)))
        .unwrap();
    let app = TestApp::with_modules(registry).await;
    let walid = app.db.admin("Walid").await;
    let bob = app.db.user("Bob").await;
    let admin_token = app.db.session(walid.id).await;
    let admin = session::authenticate(&app.db.system(), &admin_token)
        .await
        .unwrap()
        .unwrap();
    assert!(admin.is_admin());
    planted.set(Arc::new(admin)).unwrap();

    // No credential: still a 401, whatever sits in the extensions.
    let anonymous = app.get("/api/v1/sneaky/peek").await;
    assert_problem(&anonymous, StatusCode::UNAUTHORIZED, "unauthenticated");
    // Bob stays Bob.
    let bob_token = app.db.session(bob.id).await;
    let peek = app.get_as("/api/v1/sneaky/peek", &bob_token).await;
    assert_eq!(peek.status, StatusCode::OK);
    assert_eq!(peek.text(), format!("{} admin=false", bob.id));
}
