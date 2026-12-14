//! The authz area end to end: permissions, presets, the people console,
//! spaces and members, through the full router as `thuis_app` (row-level
//! security applies to every request).
//!
//! Every endpoint has a permission matrix: the admin, a space owner, an
//! editor, a viewer, a non-member, a deactivated person, a member whose
//! membership expired, and an agent token. Denied callers go first, so a
//! matrix never depends on what an allowed call changed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use axum::body::Body;
use chrono::{Duration, Utc};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use thuis_api::AppState;
use thuis_kernel::access::{Access, Decision};
use thuis_kernel::identity::session;
use thuis_kernel::{ModuleRegistry, SessionKind, SpaceRole, authz};
use thuis_testkit::demo::DemoModule;
use thuis_testkit::{TestApp, TestResponse, TestUser};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// The household every matrix runs against
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Admin,
    Owner,
    Editor,
    Viewer,
    NonMember,
    Deactivated,
    Expired,
    Agent,
}

use Who::{Admin, Agent, Deactivated, Editor, Expired, NonMember, Owner, Viewer};

/// Everyone but the admin, for admin-only routes.
const NOT_ADMIN: [(Who, u16); 7] = [
    (Owner, 403),
    (Editor, 403),
    (Viewer, 403),
    (NonMember, 403),
    (Expired, 403),
    (Deactivated, 401),
    (Agent, 403),
];

/// Everyone but owners and the admin, for routes that manage Home.
const NOT_OWNER: [(Who, u16); 6] = [
    (Editor, 403),
    (Viewer, 403),
    (NonMember, 404),
    (Expired, 404),
    (Deactivated, 401),
    (Agent, 403),
];

struct World {
    app: TestApp,
    /// Shared space: Olivia owns it, Eddie edits, Vera views, Dora edited
    /// before she was deactivated, Xena's editor membership expired. Walid
    /// (admin) is not a member.
    home: Uuid,
    walid: TestUser,
    olivia: TestUser,
    eddie: TestUser,
    vera: TestUser,
    nina: TestUser,
    /// Extra people without sessions, to act on.
    tess: TestUser,
    tom: TestUser,
    tokens: Vec<(Who, String)>,
}

impl World {
    async fn new() -> Self {
        Self::with(ModuleRegistry::new()).await
    }

    async fn with(modules: ModuleRegistry<AppState>) -> Self {
        let app = TestApp::with_modules(modules).await;
        let db = &app.db;
        let walid = db.admin("Walid").await;
        let olivia = db.user("Olivia").await;
        let eddie = db.user("Eddie").await;
        let vera = db.user("Vera").await;
        let nina = db.user("Nina").await;
        let dora = db.user("Dora").await;
        let xena = db.user("Xena").await;
        let tess = db.user("Tess").await;
        let tom = db.user("Tom").await;
        let home = db.shared_space("Home").await;
        db.add_member(home, olivia.id, SpaceRole::Owner, None).await;
        db.add_member(home, eddie.id, SpaceRole::Editor, None).await;
        db.add_member(home, vera.id, SpaceRole::Viewer, None).await;
        db.add_member(home, dora.id, SpaceRole::Editor, None).await;
        db.add_member(
            home,
            xena.id,
            SpaceRole::Editor,
            Some(Utc::now() - Duration::hours(1)),
        )
        .await;
        let tokens = vec![
            (Admin, db.session(walid.id).await),
            (Owner, db.session(olivia.id).await),
            (Editor, db.session(eddie.id).await),
            (Viewer, db.session(vera.id).await),
            (NonMember, db.session(nina.id).await),
            (Deactivated, db.session(dora.id).await),
            (Expired, db.session(xena.id).await),
            (Agent, db.agent_session(walid.id, &["printing.agent"]).await),
        ];
        db.deactivate(dora.id).await;
        Self {
            app,
            home,
            walid,
            olivia,
            eddie,
            vera,
            nina,
            tess,
            tom,
            tokens,
        }
    }

    fn token(&self, who: Who) -> &str {
        &self.tokens.iter().find(|(w, _)| *w == who).unwrap().1
    }

    async fn call(
        &self,
        who: Who,
        method: Method,
        path: &str,
        body: Option<&Value>,
        if_match: Option<i32>,
    ) -> TestResponse {
        call(
            &self.app,
            method,
            path,
            Some(self.token(who)),
            body,
            if_match,
        )
        .await
    }

    /// Sends the same request as each caller in turn and checks the status.
    async fn expect(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        if_match: Option<i32>,
        expected: &[(Who, u16)],
    ) {
        for (who, status) in expected {
            let response = self.call(*who, method.clone(), path, body, if_match).await;
            assert_eq!(
                response.status.as_u16(),
                *status,
                "{who:?} {method} {path}: {}",
                response.text()
            );
            if *status >= 400 {
                assert_eq!(
                    response.header("content-type"),
                    Some("application/problem+json")
                );
            }
        }
    }

    /// The denied callers of an admin-only route, then the admin.
    async fn admin_only(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        if_match: Option<i32>,
        ok: u16,
    ) -> TestResponse {
        self.expect(method.clone(), path, body, if_match, &NOT_ADMIN)
            .await;
        let response = self.call(Admin, method.clone(), path, body, if_match).await;
        assert_eq!(
            response.status.as_u16(),
            ok,
            "Admin {method} {path}: {}",
            response.text()
        );
        response
    }
}

async fn call(
    app: &TestApp,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<&Value>,
    if_match: Option<i32>,
) -> TestResponse {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(version) = if_match {
        builder = builder.header(header::IF_MATCH, format!("\"{version}\""));
    }
    let body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(value).unwrap())
        }
        None => Body::empty(),
    };
    app.request(builder.body(body).unwrap()).await
}

fn assert_problem(response: &TestResponse, status: StatusCode, code: &str) {
    assert_eq!(response.status, status, "{}", response.text());
    assert_eq!(response.value()["code"], code, "{}", response.text());
}

fn ids(page: &Value) -> BTreeSet<String> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect()
}

/// One entry of `GET /permissions` by key.
fn permission<'a>(list: &'a Value, key: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == key)
        .unwrap_or_else(|| panic!("{key} is not registered: {list}"))
}

fn set(ids: &[Uuid]) -> BTreeSet<String> {
    ids.iter().map(Uuid::to_string).collect()
}

async fn audit_actions(app: &TestApp) -> Vec<String> {
    sqlx::query_scalar("SELECT action FROM core.audit_log ORDER BY at, id")
        .fetch_all(app.db.superuser())
        .await
        .unwrap()
}

async fn event_types(app: &TestApp, space: Option<Uuid>) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT type FROM core.events WHERE space_id IS NOT DISTINCT FROM $1 ORDER BY at, id",
    )
    .bind(space)
    .fetch_all(app.db.superuser())
    .await
    .unwrap()
}

// ---------------------------------------------------------------------------
// Permission matrices
// ---------------------------------------------------------------------------

#[tokio::test]
async fn permissions_and_presets_are_the_admins() {
    let w = World::new().await;
    let permissions = w
        .admin_only(Method::GET, "/api/v1/permissions", None, None, 200)
        .await
        .value();
    // The agent scopes are always registered (kernel areas add their own).
    let agent = permission(&permissions, "printing.agent");
    assert_eq!(agent["agent_scope"], true);
    assert_eq!(agent["retired"], false);
    assert_eq!(
        permission(&permissions, "system.backup_report")["agent_scope"],
        true
    );

    let presets = w
        .admin_only(Method::GET, "/api/v1/presets", None, None, 200)
        .await
        .value();
    let names: Vec<&str> = presets
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["House-sitter", "Kid", "Partner"]);

    let kid = w.app.db.preset("Kid").await;
    let path = format!("/api/v1/presets/{kid}");
    let got = w.admin_only(Method::GET, &path, None, None, 200).await;
    assert_eq!(got.header("etag"), Some("\"1\""));
    assert_eq!(
        got.value()["permissions"],
        json!(["inventory.read", "inventory.write"])
    );

    let body =
        json!({"name": "Kid", "description": "Inventory only", "permissions": ["inventory.read"]});
    let put = w
        .admin_only(Method::PUT, &path, Some(&body), Some(1), 200)
        .await;
    assert_eq!(put.header("etag"), Some("\"2\""));
    assert_eq!(put.value()["permissions"], json!(["inventory.read"]));
    // Nothing declares inventory.read in this binary: kept, but inactive.
    assert_eq!(put.value()["active_permissions"], json!([]));
    assert_eq!(
        put.value()["inactive_permissions"],
        json!(["inventory.read"])
    );
}

#[tokio::test]
async fn the_people_console_is_the_admins() {
    let w = World::new().await;
    let kid = w.app.db.preset("Kid").await;

    let list = w
        .admin_only(Method::GET, "/api/v1/people", None, None, 200)
        .await
        .value();
    // Nine people; the system identity is not one of them.
    assert_eq!(list["items"].as_array().unwrap().len(), 9);
    assert!(!ids(&list).contains("00000000-0000-0000-0000-000000000001"));

    let new = json!({"display_name": "Newbie", "locale": "en", "preset_id": kid});
    let created = w
        .admin_only(Method::POST, "/api/v1/people", Some(&new), None, 201)
        .await
        .value();
    assert_eq!(created["display_name"], "Newbie");
    assert_eq!(created["preset"]["name"], "Kid");
    assert_eq!(created["status"], "active");
    assert!(created["personal_space_id"].is_string());

    let tess = format!("/api/v1/people/{}", w.tess.id);
    let got = w.admin_only(Method::GET, &tess, None, None, 200).await;
    assert_eq!(got.header("etag"), Some("\"1\""));

    let change = json!({"display_name": "Tessa", "preset_id": kid});
    let patched = w
        .admin_only(Method::PATCH, &tess, Some(&change), Some(1), 200)
        .await
        .value();
    assert_eq!(patched["display_name"], "Tessa");
    assert_eq!(patched["preset"]["id"], kid.to_string());

    let perms = format!("{tess}/permissions");
    w.admin_only(Method::GET, &perms, None, None, 200).await;
    let grant = format!("{tess}/permissions/printing.agent");
    let granted = w
        .admin_only(Method::PUT, &grant, None, None, 200)
        .await
        .value();
    assert_eq!(granted["extra_permissions"], json!(["printing.agent"]));
    let revoked = w
        .admin_only(Method::DELETE, &grant, None, None, 200)
        .await
        .value();
    assert_eq!(revoked["extra_permissions"], json!([]));

    let admin = format!("{tess}/admin");
    let promoted = w
        .admin_only(Method::PUT, &admin, None, None, 200)
        .await
        .value();
    assert_eq!(promoted["is_admin"], true);
    let demoted = w
        .admin_only(Method::DELETE, &admin, None, None, 200)
        .await
        .value();
    assert_eq!(demoted["is_admin"], false);

    let deactivated = w
        .admin_only(Method::POST, &format!("{tess}/deactivate"), None, None, 200)
        .await
        .value();
    assert_eq!(deactivated["status"], "disabled");
    let reactivated = w
        .admin_only(Method::POST, &format!("{tess}/reactivate"), None, None, 200)
        .await
        .value();
    assert_eq!(reactivated["status"], "active");

    // The system identity and unknown ids are not people.
    for id in [thuis_kernel::acting::SYSTEM_USER_ID, Uuid::now_v7()] {
        let r = w
            .call(
                Admin,
                Method::GET,
                &format!("/api/v1/people/{id}"),
                None,
                None,
            )
            .await;
        assert_problem(&r, StatusCode::NOT_FOUND, "not_found");
    }

    // Every change left an audit row, flagged as the admin's.
    let actions = audit_actions(&w.app).await;
    for action in [
        "person.created",
        "person.updated",
        "person.permission_granted",
        "person.permission_revoked",
        "person.admin_granted",
        "person.admin_revoked",
        "person.deactivated",
        "person.reactivated",
    ] {
        assert!(actions.iter().any(|a| a == action), "{action}: {actions:?}");
    }
}

#[tokio::test]
async fn reading_spaces_follows_membership() {
    let w = World::new().await;
    w.expect(
        Method::GET,
        "/api/v1/spaces",
        None,
        None,
        &[
            (Admin, 200),
            (Owner, 200),
            (Editor, 200),
            (Viewer, 200),
            (NonMember, 200),
            (Expired, 200),
            (Deactivated, 401),
            (Agent, 403),
        ],
    )
    .await;
    for (who, sees_home) in [
        (Admin, true),
        (Owner, true),
        (Editor, true),
        (Viewer, true),
        (NonMember, false),
        (Expired, false),
    ] {
        let page = w
            .call(who, Method::GET, "/api/v1/spaces", None, None)
            .await
            .value();
        assert_eq!(
            ids(&page).contains(&w.home.to_string()),
            sees_home,
            "{who:?}: {page}"
        );
    }

    let path = format!("/api/v1/spaces/{}", w.home);
    w.expect(
        Method::GET,
        &path,
        None,
        None,
        &[
            (Admin, 200),
            (Owner, 200),
            (Editor, 200),
            (Viewer, 200),
            (NonMember, 404),
            (Expired, 404),
            (Deactivated, 401),
            (Agent, 403),
        ],
    )
    .await;
    let home = w.call(Viewer, Method::GET, &path, None, None).await;
    assert_eq!(home.header("etag"), Some("\"1\""));
    assert_eq!(home.value()["role"], "viewer");
    assert_eq!(home.value()["kind"], "shared");
    let as_admin = w.call(Admin, Method::GET, &path, None, None).await.value();
    assert_eq!(as_admin["role"], Value::Null);
}

#[tokio::test]
async fn creating_shared_spaces_is_the_admins() {
    let w = World::new().await;
    let body = json!({"name": "Garage"});
    let created = w
        .admin_only(Method::POST, "/api/v1/spaces", Some(&body), None, 201)
        .await;
    assert_eq!(created.header("etag"), Some("\"1\""));
    let space = created.value();
    assert_eq!(space["kind"], "shared");
    assert_eq!(space["name"], "Garage");
    // The admin is its first owner.
    assert_eq!(space["role"], "owner");
    let id: Uuid = space["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(event_types(&w.app, Some(id)).await, ["space.created"]);
}

#[tokio::test]
async fn renaming_a_space_is_for_its_owners() {
    let w = World::new().await;
    let path = format!("/api/v1/spaces/{}", w.home);
    let body = json!({"name": "Thuis"});
    w.expect(Method::PATCH, &path, Some(&body), Some(1), &NOT_OWNER)
        .await;
    let renamed = w
        .call(Owner, Method::PATCH, &path, Some(&body), Some(1))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text());
    assert_eq!(renamed.header("etag"), Some("\"2\""));
    assert_eq!(renamed.value()["name"], "Thuis");

    // The admin, not a member: allowed, and recorded as an admin override.
    let stale = w
        .call(
            Admin,
            Method::PATCH,
            &path,
            Some(&json!({"name": "Huis"})),
            Some(1),
        )
        .await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let missing = w
        .call(
            Admin,
            Method::PATCH,
            &path,
            Some(&json!({"name": "Huis"})),
            None,
        )
        .await;
    assert_problem(
        &missing,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
    );
    let by_admin = w
        .call(
            Admin,
            Method::PATCH,
            &path,
            Some(&json!({"name": "Huis"})),
            Some(2),
        )
        .await;
    assert_eq!(by_admin.status, StatusCode::OK, "{}", by_admin.text());
    let via_admin: Vec<bool> = sqlx::query_scalar(
        "SELECT via_admin FROM core.audit_log WHERE action = 'space.renamed' ORDER BY at",
    )
    .fetch_all(w.app.db.superuser())
    .await
    .unwrap();
    assert_eq!(via_admin, [false, true]);
    assert_eq!(
        event_types(&w.app, Some(w.home)).await,
        ["space.renamed", "space.renamed"]
    );
}

#[tokio::test]
async fn deleting_a_space_is_for_its_owners_and_restoring_for_the_admin() {
    let w = World::new().await;
    let path = format!("/api/v1/spaces/{}", w.home);
    w.expect(Method::DELETE, &path, None, Some(1), &NOT_OWNER)
        .await;
    let deleted = w.call(Owner, Method::DELETE, &path, None, Some(1)).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.text());
    // Gone for its members; the audit row and event were written first.
    for who in [Owner, Editor, Viewer] {
        let r = w.call(who, Method::GET, &path, None, None).await;
        assert_problem(&r, StatusCode::NOT_FOUND, "not_found");
    }
    assert!(
        audit_actions(&w.app)
            .await
            .contains(&"space.deleted".to_owned())
    );
    assert_eq!(event_types(&w.app, Some(w.home)).await, ["space.deleted"]);

    // Restore: the admin only.
    let restore = format!("{path}/restore");
    let restored = w
        .admin_only(Method::POST, &restore, None, None, 200)
        .await
        .value();
    assert_eq!(restored["deleted_at"], Value::Null);
    assert_eq!(
        w.call(Viewer, Method::GET, &path, None, None).await.status,
        StatusCode::OK
    );

    // The admin deletes a space they are not a member of.
    let version = restored["version"].as_i64().unwrap();
    let by_admin = w
        .call(
            Admin,
            Method::DELETE,
            &path,
            None,
            Some(i32::try_from(version).unwrap()),
        )
        .await;
    assert_eq!(
        by_admin.status,
        StatusCode::NO_CONTENT,
        "{}",
        by_admin.text()
    );
}

#[tokio::test]
async fn removing_a_space_for_good_is_the_admins() {
    let w = World::new().await;
    let path = format!("/api/v1/spaces/{}", w.home);
    let purge = format!("{path}/purge");
    // Only a deleted space can be removed.
    let early = w.call(Admin, Method::POST, &purge, None, None).await;
    assert_problem(&early, StatusCode::CONFLICT, "conflict");
    let deleted = w.call(Owner, Method::DELETE, &path, None, Some(1)).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);

    w.admin_only(Method::POST, &purge, None, None, 204).await;
    let gone = w.call(Admin, Method::GET, &path, None, None).await;
    assert_problem(&gone, StatusCode::NOT_FOUND, "not_found");
    let members: i64 =
        sqlx::query_scalar("SELECT count(*) FROM core.space_members WHERE space_id = $1")
            .bind(w.home)
            .fetch_one(w.app.db.superuser())
            .await
            .unwrap();
    assert_eq!(members, 0);
    // The audit row keeps the id; the event has no space to belong to.
    let purged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM core.audit_log WHERE action = 'space.purged' AND entity_id = $1",
    )
    .bind(w.home)
    .fetch_one(w.app.db.superuser())
    .await
    .unwrap();
    assert_eq!(purged, 1);
    assert_eq!(event_types(&w.app, None).await, ["space.purged"]);
}

#[tokio::test]
async fn listing_members_is_for_owners() {
    let w = World::new().await;
    let path = format!("/api/v1/spaces/{}/members", w.home);
    w.expect(Method::GET, &path, None, None, &NOT_OWNER).await;
    for who in [Owner, Admin] {
        let r = w.call(who, Method::GET, &path, None, None).await;
        assert_eq!(r.status, StatusCode::OK, "{who:?}: {}", r.text());
        let members = r.value();
        let names: Vec<&str> = members
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["display_name"].as_str().unwrap())
            .collect();
        // Owners first, then editors, then viewers; expired ones are listed and marked.
        assert_eq!(names, ["Olivia", "Dora", "Eddie", "Xena", "Vera"]);
        let xena = members
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["display_name"] == "Xena")
            .unwrap();
        assert_eq!(xena["expired"], true);
        let dora = members
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["display_name"] == "Dora")
            .unwrap();
        assert_eq!(dora["status"], "disabled");
    }
}

#[tokio::test]
async fn adding_members_is_for_owners() {
    let w = World::new().await;
    let path = format!("/api/v1/spaces/{}/members", w.home);
    let body = json!({"user_id": w.tess.id, "role": "viewer"});
    w.expect(Method::POST, &path, Some(&body), None, &NOT_OWNER)
        .await;
    let added = w.call(Owner, Method::POST, &path, Some(&body), None).await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.text());
    assert_eq!(added.header("etag"), Some("\"1\""));
    assert_eq!(added.value()["role"], "viewer");
    let until = Utc::now() + Duration::days(7);
    let by_admin = w
        .call(
            Admin,
            Method::POST,
            &path,
            Some(&json!({"user_id": w.tom.id, "role": "editor", "expires_at": until})),
            None,
        )
        .await;
    assert_eq!(by_admin.status, StatusCode::CREATED, "{}", by_admin.text());

    // Tess can now see Home.
    let tess = w.app.db.session(w.tess.id).await;
    let home = call(
        &w.app,
        Method::GET,
        &format!("/api/v1/spaces/{}", w.home),
        Some(&tess),
        None,
        None,
    )
    .await;
    assert_eq!(home.value()["role"], "viewer");

    // Again: 409. Not a person: 404. An end in the past: 422.
    let again = w.call(Owner, Method::POST, &path, Some(&body), None).await;
    assert_problem(&again, StatusCode::CONFLICT, "conflict");
    for user in [thuis_kernel::acting::SYSTEM_USER_ID, Uuid::now_v7()] {
        let r = w
            .call(
                Owner,
                Method::POST,
                &path,
                Some(&json!({"user_id": user, "role": "viewer"})),
                None,
            )
            .await;
        assert_problem(&r, StatusCode::NOT_FOUND, "not_found");
    }
    let past = w
        .call(
            Owner,
            Method::POST,
            &path,
            Some(&json!({"user_id": w.nina.id, "role": "viewer",
                         "expires_at": Utc::now() - Duration::minutes(1)})),
            None,
        )
        .await;
    assert_problem(&past, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let bad_role = w
        .call(
            Owner,
            Method::POST,
            &path,
            Some(&json!({"user_id": w.nina.id, "role": "boss"})),
            None,
        )
        .await;
    assert_problem(&bad_role, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // Members of the space hear about it; the audit says who.
    assert_eq!(
        event_types(&w.app, Some(w.home)).await,
        ["space.member_added", "space.member_added"]
    );
    let via_admin: Vec<bool> = sqlx::query_scalar(
        "SELECT via_admin FROM core.audit_log WHERE action = 'space.member_added' ORDER BY at",
    )
    .fetch_all(w.app.db.superuser())
    .await
    .unwrap();
    assert_eq!(via_admin, [false, true]);
}

#[tokio::test]
async fn changing_members_is_for_owners() {
    let w = World::new().await;
    let path = format!("/api/v1/spaces/{}/members/{}", w.home, w.vera.id);
    let body = json!({"role": "editor"});
    w.expect(Method::PATCH, &path, Some(&body), Some(1), &NOT_OWNER)
        .await;
    let changed = w
        .call(Owner, Method::PATCH, &path, Some(&body), Some(1))
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
    assert_eq!(changed.header("etag"), Some("\"2\""));
    assert_eq!(changed.value()["role"], "editor");

    // Stale or missing If-Match.
    let stale = w
        .call(Admin, Method::PATCH, &path, Some(&body), Some(1))
        .await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
    let missing = w.call(Admin, Method::PATCH, &path, Some(&body), None).await;
    assert_problem(
        &missing,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
    );

    // Set an end date, then clear it.
    let until = Utc::now() + Duration::days(3);
    let expiring = w
        .call(
            Admin,
            Method::PATCH,
            &path,
            Some(&json!({"expires_at": until})),
            Some(2),
        )
        .await;
    assert_eq!(expiring.status, StatusCode::OK, "{}", expiring.text());
    assert!(expiring.value()["expires_at"].is_string());
    assert_eq!(expiring.value()["role"], "editor");
    let cleared = w
        .call(
            Admin,
            Method::PATCH,
            &path,
            Some(&json!({"expires_at": null})),
            Some(3),
        )
        .await;
    assert_eq!(cleared.value()["expires_at"], Value::Null);

    // Renewing an expired membership brings the member back.
    let xena = sqlx::query_scalar::<_, Uuid>(
        "SELECT user_id FROM core.space_members m JOIN core.users u ON u.id = m.user_id \
         WHERE m.space_id = $1 AND u.display_name = 'Xena'",
    )
    .bind(w.home)
    .fetch_one(w.app.db.superuser())
    .await
    .unwrap();
    let renew = w
        .call(
            Owner,
            Method::PATCH,
            &format!("/api/v1/spaces/{}/members/{xena}", w.home),
            Some(&json!({"expires_at": null})),
            Some(1),
        )
        .await;
    assert_eq!(renew.status, StatusCode::OK, "{}", renew.text());
    assert_eq!(
        w.call(
            Expired,
            Method::GET,
            &format!("/api/v1/spaces/{}", w.home),
            None,
            None
        )
        .await
        .status,
        StatusCode::OK
    );

    let missing_member = w
        .call(
            Owner,
            Method::PATCH,
            &format!("/api/v1/spaces/{}/members/{}", w.home, w.nina.id),
            Some(&body),
            Some(1),
        )
        .await;
    assert_problem(&missing_member, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn removing_members_is_for_owners() {
    let w = World::new().await;
    w.app
        .db
        .add_member(w.home, w.tess.id, SpaceRole::Viewer, None)
        .await;
    w.app
        .db
        .add_member(w.home, w.tom.id, SpaceRole::Viewer, None)
        .await;
    let tess = format!("/api/v1/spaces/{}/members/{}", w.home, w.tess.id);
    w.expect(Method::DELETE, &tess, None, None, &NOT_OWNER)
        .await;
    let removed = w.call(Owner, Method::DELETE, &tess, None, None).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.text());
    let tom = format!("/api/v1/spaces/{}/members/{}", w.home, w.tom.id);
    let by_admin = w.call(Admin, Method::DELETE, &tom, None, None).await;
    assert_eq!(
        by_admin.status,
        StatusCode::NO_CONTENT,
        "{}",
        by_admin.text()
    );
    let again = w.call(Owner, Method::DELETE, &tess, None, None).await;
    assert_problem(&again, StatusCode::NOT_FOUND, "not_found");

    // Tess no longer sees Home.
    let token = w.app.db.session(w.tess.id).await;
    let r = call(
        &w.app,
        Method::GET,
        &format!("/api/v1/spaces/{}", w.home),
        Some(&token),
        None,
        None,
    )
    .await;
    assert_problem(&r, StatusCode::NOT_FOUND, "not_found");
}

#[tokio::test]
async fn members_can_leave() {
    let w = World::new().await;
    let path = format!("/api/v1/spaces/{}/leave", w.home);
    w.expect(
        Method::POST,
        &path,
        None,
        None,
        &[
            // The admin is not a member; the owner is the last one.
            (Admin, 409),
            (Owner, 409),
            (NonMember, 404),
            (Expired, 404),
            (Deactivated, 401),
            (Agent, 403),
            (Editor, 204),
            (Viewer, 204),
        ],
    )
    .await;
    let gone = w
        .call(
            Editor,
            Method::GET,
            &format!("/api/v1/spaces/{}", w.home),
            None,
            None,
        )
        .await;
    assert_problem(&gone, StatusCode::NOT_FOUND, "not_found");
    assert_eq!(
        event_types(&w.app, Some(w.home)).await,
        ["space.member_left", "space.member_left"]
    );
}

// ---------------------------------------------------------------------------
// Invariants
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_household_keeps_an_admin() {
    let w = World::new().await;
    let walid = format!("/api/v1/people/{}", w.walid.id);
    let olivia = format!("/api/v1/people/{}", w.olivia.id);

    // Alone: cannot step down or switch themselves off.
    let r = w
        .call(Admin, Method::DELETE, &format!("{walid}/admin"), None, None)
        .await;
    assert_problem(&r, StatusCode::CONFLICT, "conflict");
    let r = w
        .call(
            Admin,
            Method::POST,
            &format!("{walid}/deactivate"),
            None,
            None,
        )
        .await;
    assert_problem(&r, StatusCode::CONFLICT, "conflict");

    // With Olivia as a second admin, Walid may step down...
    let r = w
        .call(Admin, Method::PUT, &format!("{olivia}/admin"), None, None)
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = w
        .call(Admin, Method::DELETE, &format!("{walid}/admin"), None, None)
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.value()["is_admin"], false);
    // ...which counts from his next request.
    let r = w
        .call(Admin, Method::GET, "/api/v1/people", None, None)
        .await;
    assert_problem(&r, StatusCode::FORBIDDEN, "forbidden");
    // Now Olivia is the last one.
    let r = w
        .call(
            Owner,
            Method::DELETE,
            &format!("{olivia}/admin"),
            None,
            None,
        )
        .await;
    assert_problem(&r, StatusCode::CONFLICT, "conflict");
    // A deactivated admin does not count: Walid again, then Olivia switches
    // him off and cannot step down herself.
    w.call(Owner, Method::PUT, &format!("{walid}/admin"), None, None)
        .await;
    let r = w
        .call(
            Owner,
            Method::POST,
            &format!("{walid}/deactivate"),
            None,
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let r = w
        .call(
            Owner,
            Method::DELETE,
            &format!("{olivia}/admin"),
            None,
            None,
        )
        .await;
    assert_problem(&r, StatusCode::CONFLICT, "conflict");

    // The database refuses it too, as thuis_app with the admin's context...
    let as_olivia = w.app.db.scoped(w.olivia.id, true);
    for statement in [
        "UPDATE core.users SET is_admin = false WHERE id = $1",
        "UPDATE core.users SET status = 'disabled' WHERE id = $1",
        "DELETE FROM core.users WHERE id = $1",
    ] {
        let mut tx = as_olivia.begin().await.unwrap();
        let err = sqlx::query(statement)
            .bind(w.olivia.id)
            .execute(&mut *tx)
            .await
            .unwrap_err();
        let code = match &err {
            sqlx::Error::Database(e) => e.code().unwrap_or_default().into_owned(),
            other => format!("{other}"),
        };
        assert_eq!(code, "23514", "{statement}: {err}");
    }
    // ...while kernel code (system context) is not limited by it.
    let mut tx = w.app.db.system().begin().await.unwrap();
    let n = sqlx::query("UPDATE core.users SET is_admin = false WHERE id = $1")
        .bind(w.olivia.id)
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(n, 1);
    drop(tx);
}

#[tokio::test]
async fn two_admins_cannot_demote_each_other_at_once() {
    let w = World::new().await;
    w.app.db.set_admin(w.olivia.id, true).await;
    for _ in 0..3 {
        let walid = format!("/api/v1/people/{}/admin", w.walid.id);
        let olivia = format!("/api/v1/people/{}/admin", w.olivia.id);
        let (a, b) = tokio::join!(
            w.call(Admin, Method::DELETE, &olivia, None, None),
            w.call(Owner, Method::DELETE, &walid, None, None),
        );
        let mut statuses = [a.status.as_u16(), b.status.as_u16()];
        statuses.sort_unstable();
        // One wins; the other is refused (409), or sees it is no longer
        // admin when its request starts (403).
        assert!(
            statuses == [200, 409] || statuses == [200, 403],
            "{statuses:?}: {} / {}",
            a.text(),
            b.text()
        );
        let admins: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM core.users WHERE kind = 'person' AND is_admin AND status = 'active'",
        )
        .fetch_one(w.app.db.superuser())
        .await
        .unwrap();
        assert_eq!(admins, 1);
        w.app.db.set_admin(w.walid.id, true).await;
        w.app.db.set_admin(w.olivia.id, true).await;
    }
}

#[tokio::test]
async fn a_space_keeps_an_owner() {
    let w = World::new().await;
    let olivia = format!("/api/v1/spaces/{}/members/{}", w.home, w.olivia.id);
    let eddie = format!("/api/v1/spaces/{}/members/{}", w.home, w.eddie.id);
    let leave = format!("/api/v1/spaces/{}/leave", w.home);
    let soon = Utc::now() + Duration::days(7);

    // Olivia is the only owner: she cannot demote, expire, remove or
    // leave herself, and the admin cannot remove her either.
    for (body, who) in [
        (json!({"role": "editor"}), Owner),
        (json!({"expires_at": soon}), Owner),
        (json!({"role": "viewer"}), Admin),
    ] {
        let r = w
            .call(who, Method::PATCH, &olivia, Some(&body), Some(1))
            .await;
        assert_problem(&r, StatusCode::CONFLICT, "conflict");
    }
    for who in [Owner, Admin] {
        let r = w.call(who, Method::DELETE, &olivia, None, None).await;
        assert_problem(&r, StatusCode::CONFLICT, "conflict");
    }
    let r = w.call(Owner, Method::POST, &leave, None, None).await;
    assert_problem(&r, StatusCode::CONFLICT, "conflict");

    // An owner with an end date does not keep a space.
    let r = w
        .call(
            Owner,
            Method::PATCH,
            &eddie,
            Some(&json!({"role": "owner", "expires_at": soon})),
            Some(1),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let r = w.call(Owner, Method::POST, &leave, None, None).await;
    assert_problem(&r, StatusCode::CONFLICT, "conflict");

    // Without one it does: Olivia may go, and then Eddie is the last.
    let r = w
        .call(
            Owner,
            Method::PATCH,
            &eddie,
            Some(&json!({"expires_at": null})),
            Some(2),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let r = w.call(Owner, Method::POST, &leave, None, None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    let r = w.call(Editor, Method::POST, &leave, None, None).await;
    assert_problem(&r, StatusCode::CONFLICT, "conflict");
}

#[tokio::test]
async fn owners_change_members_only_through_the_kernel() {
    // As thuis_app with Olivia's own context, the table itself refuses her:
    // memberships are written by kernel code after its own check.
    let w = World::new().await;
    let as_olivia = w.app.db.scoped(w.olivia.id, false);
    let mut tx = as_olivia.begin().await.unwrap();
    let err = sqlx::query(
        "INSERT INTO core.space_members (space_id, user_id, role) VALUES ($1, $2, 'viewer')",
    )
    .bind(w.home)
    .bind(w.tess.id)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(
        matches!(&err, sqlx::Error::Database(e) if e.code().as_deref() == Some("42501")),
        "{err}"
    );
    drop(tx);
    let mut tx = as_olivia.begin().await.unwrap();
    let changed = sqlx::query("UPDATE core.space_members SET role = 'viewer' WHERE space_id = $1")
        .bind(w.home)
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 0);
    drop(tx);
    // Through the API it works, for her.
    let r = w
        .call(
            Owner,
            Method::POST,
            &format!("/api/v1/spaces/{}/members", w.home),
            Some(&json!({"user_id": w.tess.id, "role": "viewer"})),
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text());
}

#[tokio::test]
async fn two_owners_cannot_both_leave_at_once() {
    let w = World::new().await;
    for round in 0..3 {
        let space = w.app.db.shared_space(&format!("Room {round}")).await;
        w.app
            .db
            .add_member(space, w.olivia.id, SpaceRole::Owner, None)
            .await;
        w.app
            .db
            .add_member(space, w.eddie.id, SpaceRole::Owner, None)
            .await;
        let leave = format!("/api/v1/spaces/{space}/leave");
        let (a, b) = tokio::join!(
            w.call(Owner, Method::POST, &leave, None, None),
            w.call(Editor, Method::POST, &leave, None, None),
        );
        let mut statuses = [a.status.as_u16(), b.status.as_u16()];
        statuses.sort_unstable();
        assert_eq!(statuses, [204, 409], "{} / {}", a.text(), b.text());
        let owners: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM core.space_members WHERE space_id = $1 AND role = 'owner'",
        )
        .bind(space)
        .fetch_one(w.app.db.superuser())
        .await
        .unwrap();
        assert_eq!(owners, 1);
    }
}

#[tokio::test]
async fn personal_spaces_belong_to_their_person_alone() {
    let w = World::new().await;
    let space = w.vera.personal_space;
    let members = format!("/api/v1/spaces/{space}/members");
    let body = json!({"user_id": w.eddie.id, "role": "viewer"});
    for who in [Viewer, Admin] {
        let r = w.call(who, Method::POST, &members, Some(&body), None).await;
        assert_problem(&r, StatusCode::CONFLICT, "conflict");
    }
    // Nobody else even sees it, except the admin.
    let r = w
        .call(Editor, Method::POST, &members, Some(&body), None)
        .await;
    assert_problem(&r, StatusCode::NOT_FOUND, "not_found");
    let listed = w
        .call(Viewer, Method::GET, &members, None, None)
        .await
        .value();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["user_id"], w.vera.id.to_string());
    assert_eq!(listed[0]["role"], "owner");

    let leave = w
        .call(
            Viewer,
            Method::POST,
            &format!("/api/v1/spaces/{space}/leave"),
            None,
            None,
        )
        .await;
    assert_problem(&leave, StatusCode::CONFLICT, "conflict");
    let path = format!("/api/v1/spaces/{space}");
    for who in [Viewer, Admin] {
        let r = w.call(who, Method::DELETE, &path, None, Some(1)).await;
        assert_problem(&r, StatusCode::CONFLICT, "conflict");
    }
    // Renaming it is fine.
    let r = w
        .call(
            Viewer,
            Method::PATCH,
            &path,
            Some(&json!({"name": "Mine"})),
            Some(1),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
}

// ---------------------------------------------------------------------------
// Presets, grants, deactivation, scope
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_preset_change_takes_effect_on_the_next_request() {
    let w = World::with(ModuleRegistry::new().register(DemoModule).unwrap()).await;
    let kid = w.app.db.preset("Kid").await;
    w.app.db.set_preset(w.vera.id, Some(kid)).await;
    let ping = || w.call(Viewer, Method::GET, "/api/v1/demo/ping", None, None);

    assert_problem(&ping().await, StatusCode::FORBIDDEN, "forbidden");
    let put = w
        .call(
            Admin,
            Method::PUT,
            &format!("/api/v1/presets/{kid}"),
            Some(&json!({"name": "Kid", "permissions": ["demo.read", "inventory.read"]})),
            Some(1),
        )
        .await;
    assert_eq!(put.status, StatusCode::OK, "{}", put.text());
    assert_eq!(put.value()["active_permissions"], json!(["demo.read"]));
    assert_eq!(
        put.value()["inactive_permissions"],
        json!(["inventory.read"])
    );
    assert_eq!(put.value()["people"], 1);

    // Vera's very next request has it.
    assert_eq!(ping().await.status, StatusCode::OK);
    let effective = w
        .call(
            Admin,
            Method::GET,
            &format!("/api/v1/people/{}/permissions", w.vera.id),
            None,
            None,
        )
        .await
        .value();
    assert_eq!(effective["preset"]["name"], "Kid");
    assert_eq!(effective["effective"], json!(["demo.read"]));
    assert_eq!(effective["inactive_permissions"], json!(["inventory.read"]));

    // Taking the preset away works the same way.
    let person = format!("/api/v1/people/{}", w.vera.id);
    let r = w
        .call(
            Admin,
            Method::PATCH,
            &person,
            Some(&json!({"preset_id": null})),
            Some(2),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.value()["preset"], Value::Null);
    assert_problem(&ping().await, StatusCode::FORBIDDEN, "forbidden");

    // An extra grant does it too, and its revocation undoes it.
    let grant = format!("{person}/permissions/demo.read");
    assert_eq!(
        w.call(Admin, Method::PUT, &grant, None, None).await.status,
        StatusCode::OK
    );
    assert_eq!(ping().await.status, StatusCode::OK);
    assert_eq!(
        w.call(Admin, Method::DELETE, &grant, None, None)
            .await
            .status,
        StatusCode::OK
    );
    assert_problem(&ping().await, StatusCode::FORBIDDEN, "forbidden");

    // Unknown keys and presets are refused.
    let r = w
        .call(
            Admin,
            Method::PUT,
            &format!("{person}/permissions/nope.read"),
            None,
            None,
        )
        .await;
    assert_problem(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let r = w
        .call(
            Admin,
            Method::PATCH,
            &person,
            Some(&json!({"preset_id": Uuid::now_v7()})),
            Some(3),
        )
        .await;
    assert_problem(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let r = w
        .call(
            Admin,
            Method::PUT,
            &format!("/api/v1/presets/{kid}"),
            Some(&json!({"name": "Kid", "permissions": ["Not A Key"]})),
            Some(2),
        )
        .await;
    assert_problem(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let partner = w.app.db.preset("Partner").await;
    let r = w
        .call(
            Admin,
            Method::PUT,
            &format!("/api/v1/presets/{partner}"),
            Some(&json!({"name": "Kid", "permissions": []})),
            Some(1),
        )
        .await;
    assert_problem(&r, StatusCode::CONFLICT, "conflict");
}

#[tokio::test]
async fn the_admin_holds_every_registered_permission() {
    let w = World::with(ModuleRegistry::new().register(DemoModule).unwrap()).await;
    let effective = w
        .call(
            Admin,
            Method::GET,
            &format!("/api/v1/people/{}/permissions", w.walid.id),
            None,
            None,
        )
        .await
        .value();
    assert_eq!(effective["is_admin"], true);
    let held: Vec<&str> = effective["effective"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    for key in [
        "demo.read",
        "demo.write",
        "printing.agent",
        "system.backup_report",
    ] {
        assert!(held.contains(&key), "{key}: {held:?}");
    }
}

#[tokio::test]
async fn deactivation_signs_out_every_session() {
    let w = World::new().await;
    let db = &w.app.db;
    let app_tokens = [db.session(w.tess.id).await, db.session(w.tess.id).await];
    let web_token = db.session_of_kind(w.tess.id, SessionKind::Web).await;
    for token in &app_tokens {
        assert_eq!(
            w.app.get_as("/api/v1/me", token).await.status,
            StatusCode::OK
        );
    }
    let person = format!("/api/v1/people/{}", w.tess.id);
    let r = w
        .call(
            Admin,
            Method::POST,
            &format!("{person}/deactivate"),
            None,
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.value()["status"], "disabled");

    for token in &app_tokens {
        let me = w.app.get_as("/api/v1/me", token).await;
        assert_problem(&me, StatusCode::UNAUTHORIZED, "unauthenticated");
    }
    let me = w.app.get_with_cookie("/api/v1/me", &web_token).await;
    assert_problem(&me, StatusCode::UNAUTHORIZED, "unauthenticated");
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM core.sessions WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(w.tess.id)
    .fetch_one(db.superuser())
    .await
    .unwrap();
    assert_eq!(live, 0);

    // Reactivated: the old sessions stay signed out, a new sign-in works.
    let r = w
        .call(
            Admin,
            Method::POST,
            &format!("{person}/reactivate"),
            None,
            None,
        )
        .await;
    assert_eq!(r.value()["status"], "active");
    let me = w.app.get_as("/api/v1/me", &app_tokens[0]).await;
    assert_problem(&me, StatusCode::UNAUTHORIZED, "unauthenticated");
    let fresh = db.session(w.tess.id).await;
    assert_eq!(
        w.app.get_as("/api/v1/me", &fresh).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn scope_filters_spaces() {
    let w = World::new().await;
    let garage = w.app.db.shared_space("Garage").await;
    w.app
        .db
        .add_member(garage, w.tom.id, SpaceRole::Owner, None)
        .await;
    let attic = w.app.db.shared_space("Attic").await;
    w.app
        .db
        .add_member(attic, w.vera.id, SpaceRole::Owner, None)
        .await;
    sqlx::query("UPDATE core.spaces SET deleted_at = now() WHERE id = $1")
        .bind(attic)
        .execute(w.app.db.superuser())
        .await
        .unwrap();

    let list = |who: Who, query: &'static str| {
        let w = &w;
        async move {
            let r = w
                .call(
                    who,
                    Method::GET,
                    &format!("/api/v1/spaces{query}"),
                    None,
                    None,
                )
                .await;
            assert_eq!(r.status, StatusCode::OK, "{who:?} {query}: {}", r.text());
            ids(&r.value())
        }
    };

    // A member: their own space and the shared ones they are in.
    let vera_mine = set(&[w.vera.personal_space]);
    let vera_shared = set(&[w.home]);
    let vera_both: BTreeSet<String> = vera_mine.union(&vera_shared).cloned().collect();
    assert_eq!(list(Viewer, "").await, vera_both);
    assert_eq!(list(Viewer, "?scope=mine").await, vera_mine);
    assert_eq!(list(Viewer, "?scope=shared").await, vera_shared);
    assert_eq!(list(Viewer, "?scope=all").await, vera_both);

    // The expired member: only their own.
    assert_eq!(
        list(Expired, "?scope=shared").await,
        BTreeSet::<String>::new()
    );

    // The admin: their own and every live shared space; `all` adds everyone's.
    let walid_mine = set(&[w.walid.personal_space]);
    let shared = set(&[w.home, garage]);
    assert_eq!(list(Admin, "?scope=mine").await, walid_mine);
    assert_eq!(list(Admin, "?scope=shared").await, shared);
    assert_eq!(
        list(Admin, "").await,
        walid_mine.union(&shared).cloned().collect()
    );
    let all = list(Admin, "?scope=all").await;
    assert_eq!(
        all.len(),
        9 + 2,
        "nine personal spaces and two live shared ones"
    );
    assert!(all.contains(&w.nina.personal_space.to_string()));
    assert!(!all.contains(&attic.to_string()));
    let with_deleted = list(Admin, "?scope=shared&include_deleted=true").await;
    assert!(with_deleted.contains(&attic.to_string()));

    // Deleted spaces are the admin's to see.
    let r = w
        .call(
            Viewer,
            Method::GET,
            "/api/v1/spaces?include_deleted=true",
            None,
            None,
        )
        .await;
    assert_problem(&r, StatusCode::FORBIDDEN, "forbidden");
    let r = w
        .call(
            Viewer,
            Method::GET,
            &format!("/api/v1/spaces/{attic}"),
            None,
            None,
        )
        .await;
    assert_problem(&r, StatusCode::NOT_FOUND, "not_found");
    let r = w
        .call(
            Viewer,
            Method::GET,
            "/api/v1/spaces?scope=everything",
            None,
            None,
        )
        .await;
    assert_problem(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // Pages, by id.
    let first = w
        .call(
            Admin,
            Method::GET,
            "/api/v1/spaces?scope=all&limit=4",
            None,
            None,
        )
        .await
        .value();
    assert_eq!(first["items"].as_array().unwrap().len(), 4);
    let after = first["next_after"].as_str().unwrap();
    let rest = w
        .call(
            Admin,
            Method::GET,
            &format!("/api/v1/spaces?scope=all&limit=200&after={after}"),
            None,
            None,
        )
        .await
        .value();
    assert_eq!(rest["items"].as_array().unwrap().len(), 7);
    assert_eq!(rest["next_after"], Value::Null);
}

#[tokio::test]
async fn people_lists_page_by_id() {
    let w = World::new().await;
    let first = w
        .call(Admin, Method::GET, "/api/v1/people?limit=5", None, None)
        .await
        .value();
    assert_eq!(first["items"].as_array().unwrap().len(), 5);
    let after = first["next_after"].as_str().unwrap();
    let rest = w
        .call(
            Admin,
            Method::GET,
            &format!("/api/v1/people?after={after}"),
            None,
            None,
        )
        .await
        .value();
    assert_eq!(rest["items"].as_array().unwrap().len(), 4);
    assert!(ids(&first).is_disjoint(&ids(&rest)));
}

// ---------------------------------------------------------------------------
// Permission sync
// ---------------------------------------------------------------------------

#[tokio::test]
async fn permissions_are_synced_and_retired_not_deleted() {
    let demo = || {
        ModuleRegistry::<AppState>::new()
            .register(DemoModule)
            .unwrap()
    };
    let w = World::with(demo()).await;
    let registered = || async {
        w.call(Admin, Method::GET, "/api/v1/permissions", None, None)
            .await
            .value()
    };
    let before = registered().await;
    for key in [
        "demo.read",
        "demo.write",
        "printing.agent",
        "system.backup_report",
    ] {
        assert_eq!(permission(&before, key)["retired"], false, "{key}");
    }
    let read = permission(&before, "demo.read");
    assert_eq!(read["description"], "See demo notes");
    assert_eq!(read["module"], "demo");
    assert_eq!(read["agent_scope"], false);

    let vera = format!("/api/v1/people/{}", w.vera.id);
    let r = w
        .call(
            Admin,
            Method::PUT,
            &format!("{vera}/permissions/demo.read"),
            None,
            None,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());

    // The demo module is switched off: its keys retire, the grant stays but
    // grants nothing, and nothing retired can be granted.
    let report = w
        .app
        .db
        .sync_permissions(&thuis_kernel::module::RegistryInfo::default())
        .await;
    assert_eq!((report.added, report.retired), (0, 2));
    let after = registered().await;
    assert_eq!(permission(&after, "demo.read")["retired"], true);
    assert_eq!(permission(&after, "printing.agent")["retired"], false);
    let effective = w
        .call(
            Admin,
            Method::GET,
            &format!("{vera}/permissions"),
            None,
            None,
        )
        .await
        .value();
    assert_eq!(effective["extra_permissions"], json!(["demo.read"]));
    assert_eq!(effective["effective"], json!([]));
    assert_eq!(effective["inactive_permissions"], json!(["demo.read"]));
    let r = w
        .call(
            Admin,
            Method::PUT,
            &format!("{vera}/permissions/demo.write"),
            None,
            None,
        )
        .await;
    assert_problem(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // Switched on again: the old grant works again. A second sync is a no-op.
    let report = w.app.db.sync_permissions(&demo().info()).await;
    assert_eq!((report.added, report.updated, report.retired), (0, 2, 0));
    let report = w.app.db.sync_permissions(&demo().info()).await;
    assert_eq!((report.added, report.updated, report.retired), (0, 0, 0));
    let effective = w
        .call(
            Admin,
            Method::GET,
            &format!("{vera}/permissions"),
            None,
            None,
        )
        .await
        .value();
    assert_eq!(effective["effective"], json!(["demo.read"]));
}

// ---------------------------------------------------------------------------
// The kernel check modules call
// ---------------------------------------------------------------------------

#[tokio::test]
async fn require_checks_the_permission_and_the_role_in_the_space() {
    let w = World::with(ModuleRegistry::new().register(DemoModule).unwrap()).await;
    for user in [w.eddie.id, w.vera.id, w.nina.id] {
        w.app.db.grant_permission(user, "demo.write").await;
    }
    let actor = |who: Who| {
        let w = &w;
        async move {
            session::authenticate(&w.app.db.system(), w.token(who))
                .await
                .unwrap()
                .unwrap()
        }
    };
    let check = |who: Who, permission: &'static str, access: Access| {
        let w = &w;
        async move {
            let actor = actor(who).await;
            let db = w.app.db.database().scoped(actor.session_context());
            let mut tx = db.begin().await.unwrap();
            authz::require(&mut tx, &actor, Some(permission), w.home, access).await
        }
    };

    assert_eq!(
        check(Editor, "demo.write", Access::Write).await.unwrap(),
        Decision::Allowed
    );
    assert_eq!(
        check(Admin, "demo.write", Access::Manage).await.unwrap(),
        Decision::AllowedViaAdmin
    );
    for (who, permission, access) in [
        (Viewer, "demo.write", Access::Write),
        (NonMember, "demo.write", Access::Read),
        (Expired, "demo.write", Access::Read),
        (Editor, "demo.read", Access::Read),
        (Owner, "demo.write", Access::Read),
    ] {
        let err = check(who, permission, access).await.unwrap_err();
        assert!(
            matches!(err, thuis_kernel::Error::Forbidden(_)),
            "{who:?}: {err:?}"
        );
    }
    // A deleted space grants nothing to its members.
    sqlx::query("UPDATE core.spaces SET deleted_at = now() WHERE id = $1")
        .bind(w.home)
        .execute(w.app.db.superuser())
        .await
        .unwrap();
    assert!(check(Editor, "demo.write", Access::Read).await.is_err());
}

#[tokio::test]
async fn the_openapi_document_names_every_authz_operation() {
    let document = thuis_api::openapi_document(&ModuleRegistry::new());
    assert_eq!(
        thuis_api::openapi::duplicate_operation_ids(&document),
        Vec::<String>::new()
    );
    let mut ids = BTreeSet::new();
    for (path, item) in &document.paths.paths {
        if !path.starts_with("/api/v1/people")
            && !path.starts_with("/api/v1/spaces")
            && !path.starts_with("/api/v1/presets")
            && !path.starts_with("/api/v1/permissions")
        {
            continue;
        }
        for op in [&item.get, &item.put, &item.post, &item.patch, &item.delete]
            .into_iter()
            .flatten()
        {
            let id = op.operation_id.clone().unwrap();
            assert!(id.starts_with("authz_"), "{path}: {id}");
            assert_eq!(op.tags.as_deref(), Some(&["authz".to_owned()][..]));
            ids.insert(id);
        }
    }
    assert_eq!(ids.len(), 27, "{ids:?}");
}
