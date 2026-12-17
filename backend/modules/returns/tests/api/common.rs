//! A household with every kind of person the returns permission matrix
//! needs, the returns module on a `FakeRenderer`, and request helpers.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::Value;
use thuis_kernel::acting::SYSTEM_USER_ID;
use thuis_kernel::db::ScopedDb;
use thuis_kernel::{ModuleRegistry, SpaceRole, printing};
use thuis_render::{FakePage, FakeRenderer, Renderer, Size};
use thuis_returns::ReturnsModule;
use thuis_testkit::areas::platform::samples;
use thuis_testkit::{TestApp, TestResponse, TestUser};
use uuid::Uuid;

/// Text of the fake PDF page: Zalando, an order number, a PostNL code.
pub const LABEL_TEXT: &str =
    "RETOUR\nZalando SE\nBestelnummer: 10203040506\n3S ABCD 1234567\nPostNL";

/// A tall A6-ish label page that fits the 2:3 frame well.
pub const LABEL_PAGE: Size = Size::new(288.0, 432.0);

/// Everyone the tests need.
pub struct Household {
    pub app: TestApp,
    pub renderer: Arc<FakeRenderer>,
    /// The household admin (owner of Home).
    pub admin: TestUser,
    /// Owner of Home, Partner preset.
    pub owner: TestUser,
    /// Editor of Home, Partner preset.
    pub editor: TestUser,
    /// Viewer of Home, Partner preset.
    pub viewer: TestUser,
    /// Partner preset, not in Home.
    pub outsider: TestUser,
    pub home: Uuid,
    pub printer: Uuid,
    pub admin_token: String,
    pub owner_token: String,
    pub editor_token: String,
    pub viewer_token: String,
    pub outsider_token: String,
    pub plain_token: String,
    /// The print agent (an agent session of the admin).
    pub agent_token: String,
}

/// The household with a PDF that has one label page with text.
pub async fn household() -> Household {
    household_with(FakeRenderer::new().with_pdf_pages(vec![FakePage::new(LABEL_PAGE, LABEL_TEXT)]))
        .await
}

/// The household with this renderer.
pub async fn household_with(renderer: FakeRenderer) -> Household {
    let renderer = Arc::new(renderer);
    let shared: Arc<dyn Renderer> = renderer.clone();
    let app = TestApp::with_modules(
        ModuleRegistry::new()
            .register(ReturnsModule::new(shared))
            .unwrap(),
    )
    .await;
    let db = &app.db;
    let admin = db.admin("Walid").await;
    let owner = db.user("Alice").await;
    let editor = db.user("Bob").await;
    let viewer = db.user("Carol").await;
    let outsider = db.user("Dave").await;
    let plain = db.user("Erin").await;
    let home = db.shared_space("Home").await;
    db.add_member(home, admin.id, SpaceRole::Owner, None).await;
    db.add_member(home, owner.id, SpaceRole::Owner, None).await;
    db.add_member(home, editor.id, SpaceRole::Editor, None)
        .await;
    db.add_member(home, viewer.id, SpaceRole::Viewer, None)
        .await;
    db.add_member(home, plain.id, SpaceRole::Editor, None).await;
    let partner = db.preset("Partner").await;
    for person in [owner.id, editor.id, viewer.id, outsider.id] {
        db.set_preset(person, Some(partner)).await;
    }
    let agent_token = db.agent_session(admin.id, &[printing::AGENT]).await;
    let printer = db.printer("Zebra", &agent_token).await;
    Household {
        admin_token: db.session(admin.id).await,
        owner_token: db.session(owner.id).await,
        editor_token: db.session(editor.id).await,
        viewer_token: db.session(viewer.id).await,
        outsider_token: db.session(outsider.id).await,
        plain_token: db.session(plain.id).await,
        app,
        renderer,
        admin,
        owner,
        editor,
        viewer,
        outsider,
        home,
        printer,
        agent_token,
    }
}

impl Household {
    /// The system identity's database handle (what jobs and subscriptions
    /// get).
    pub fn system_db(&self) -> ScopedDb {
        self.app.db.scoped(SYSTEM_USER_ID, true)
    }
}

/// `/api/v1/returns{path}`.
pub fn api(path: &str) -> String {
    format!("/api/v1/returns{path}")
}

/// A raw upload to `path`.
pub async fn upload(
    app: &TestApp,
    path: &str,
    token: Option<&str>,
    bytes: &[u8],
    name: Option<&str>,
) -> TestResponse {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, bytes.len());
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(name) = name {
        builder = builder.header("x-file-name", name);
    }
    app.request(builder.body(Body::from(bytes.to_vec())).unwrap())
        .await
}

/// `POST /cases/import?space_id=` with a file.
pub async fn import(
    app: &TestApp,
    token: &str,
    space: Uuid,
    bytes: &[u8],
    name: Option<&str>,
) -> TestResponse {
    upload(
        app,
        &api(&format!("/cases/import?space_id={space}")),
        Some(token),
        bytes,
        name,
    )
    .await
}

/// Imports a PDF (made distinct by `marker`) into `space`; the new case.
pub async fn imported(app: &TestApp, token: &str, space: Uuid, marker: &str) -> Value {
    let response = import(app, token, space, &samples::pdf(marker), Some("label.pdf")).await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    response.value()
}

/// A new return in `space`: an import of a PDF no other call imports, so
/// the same-file rule never answers with an earlier case.
pub async fn new_case(app: &TestApp, token: &str, space: Uuid) -> Value {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let marker = format!("case-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    imported(app, token, space, &marker).await
}

/// A case without a label, as only cases from before labels were required
/// are (the API always makes one with its label), made by `user`. Its id.
pub async fn without_label(app: &TestApp, user: Uuid, space: Uuid) -> Uuid {
    let db = app.db.scoped(user, false);
    let mut tx = db.begin().await.unwrap();
    let id = sqlx::query_scalar(
        "INSERT INTO returns.cases (space_id, title) VALUES ($1, 'Old') RETURNING id",
    )
    .bind(space)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id
}

/// The events about `entity`, oldest first: their type and payload.
pub async fn events_of(app: &TestApp, entity: Uuid) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT type, payload FROM core.events WHERE entity_id = $1 ORDER BY id")
        .bind(entity)
        .fetch_all(app.db.superuser())
        .await
        .unwrap()
}

/// The audit rows about `entity`, oldest first: their action and details.
pub async fn audits_of(app: &TestApp, entity: Uuid) -> Vec<(String, Value)> {
    sqlx::query_as("SELECT action, details FROM core.audit_log WHERE entity_id = $1 ORDER BY id")
        .bind(entity)
        .fetch_all(app.db.superuser())
        .await
        .unwrap()
}

/// The id of a case detail.
pub fn case_id(detail: &Value) -> Uuid {
    detail["case"]["id"].as_str().unwrap().parse().unwrap()
}

/// The version of a case detail.
pub fn version(detail: &Value) -> i32 {
    i32::try_from(detail["case"]["version"].as_i64().unwrap()).unwrap()
}

/// The label id of a case detail.
pub fn label_id(detail: &Value) -> Uuid {
    detail["label"]["id"].as_str().unwrap().parse().unwrap()
}

/// An action with `If-Match`.
pub async fn act(
    app: &TestApp,
    token: &str,
    method: Method,
    path: &str,
    version: i32,
    body: Option<Value>,
) -> TestResponse {
    app.send_if_match(method, &api(path), token, version, body.as_ref())
        .await
}

/// `POST /cases/{id}/print` with a key.
pub async fn print(
    app: &TestApp,
    token: &str,
    case: Uuid,
    key: Option<&str>,
    body: Value,
) -> TestResponse {
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(api(&format!("/cases/{case}/print")))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(key) = key {
        builder = builder.header("idempotency-key", key);
    }
    app.request(builder.body(Body::from(body.to_string())).unwrap())
        .await
}

/// Asserts a problem response's status and `code`.
pub fn assert_problem(response: &TestResponse, status: StatusCode, code: &str) {
    assert_eq!(response.status, status, "{}", response.text());
    assert_eq!(
        response.header("content-type"),
        Some("application/problem+json"),
        "{}",
        response.text()
    );
    assert_eq!(response.value()["code"], code, "{}", response.text());
}

/// A real (decodable) white PNG of `width` x `height` pixels; the kernel's
/// `samples::png` is only a header, which the renderer can't open.
pub fn photo(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(width, height, image::Rgb([255, 255, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}
