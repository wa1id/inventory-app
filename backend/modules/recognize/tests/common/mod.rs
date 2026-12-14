//! Shared by the recognize tests: a local stand-in for the Messages API, the
//! app with the module, people with the presets, and requests.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use http::{HeaderMap, Method, Request, StatusCode, header};
use serde_json::{Value, json};
use thuis_api::AppState;
use thuis_kernel::{ClientEntry, ManifestContext, Module, ModuleRegistry, Permission};
use thuis_recognize::{ApiKey, RateLimits, RecognizeConfig, RecognizeModule, Tuning};
use thuis_testkit::{TestApp, TestResponse};
use tokio::net::TcpListener;
use url::Url;
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

/// The key the tests configure; it must never come back out.
pub const KEY: &str = "sk-ant-api03-TESTKEY-must-never-leak-7f3a9c";

/// A JPEG's first bytes plus filler: enough to be sniffed (never decoded).
pub fn jpeg() -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bytes.extend(std::iter::repeat_n(0x42, 2000));
    bytes
}

/// A WebP's first bytes.
pub fn webp() -> Vec<u8> {
    let mut bytes = b"RIFF\x10\0\0\0WEBPVP8 ".to_vec();
    bytes.extend(std::iter::repeat_n(0x11, 500));
    bytes
}

/// The permissions the inventory module declares, without the module: the
/// presets (Partner, Kid, House-sitter) name them, and they only count once
/// a module declares them.
pub struct InventoryPermissions;

const INVENTORY: &[Permission] = &[
    Permission::new("inventory.read", "See the inventory"),
    Permission::new("inventory.write", "Change the inventory"),
];

impl Module<AppState> for InventoryPermissions {
    fn key(&self) -> &'static str {
        "inventory"
    }
    fn permissions(&self) -> &'static [Permission] {
        INVENTORY
    }
    fn routes(&self) -> OpenApiRouter<AppState> {
        OpenApiRouter::new()
    }
    fn manifest(&self, _cx: &ManifestContext<'_>) -> ClientEntry {
        ClientEntry {
            key: String::new(),
            title: "Inventory".into(),
            icon: "shippingbox".into(),
            order: 10,
            home_card: true,
        }
    }
}

/// How the stand-in answers one request.
#[derive(Debug, Clone)]
pub enum Reply {
    /// A status, headers and a JSON body.
    Json(u16, Vec<(&'static str, String)>, Value),
    /// Waits, then answers like `Json`.
    Slow(Duration, Box<Reply>),
}

impl Reply {
    /// 200 with the model's JSON as its text block (after a thinking block,
    /// as adaptive thinking answers).
    pub fn answer(extraction: Value) -> Self {
        Self::Json(
            200,
            vec![("request-id", "req_ok".into())],
            json!({
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "model": "claude-haiku-5-5",
                "content": [
                    {"type": "thinking", "thinking": "", "signature": "sig"},
                    {"type": "text", "text": extraction.to_string()}
                ],
                "stop_reason": "end_turn",
                "stop_details": null,
                "usage": {"input_tokens": 1500, "output_tokens": 90}
            }),
        )
    }

    /// A drill, identified.
    pub fn drill() -> Self {
        Self::answer(json!({
            "identified": true,
            "name": "  Cordless drill ",
            "category": "Power Tools",
            "tags": ["DeWalt", "dewalt", "18v", ""],
            "confidence": 0.92
        }))
    }

    /// An API error in the documented shape.
    pub fn error(status: u16, kind: &str, message: &str) -> Self {
        Self::Json(
            status,
            vec![("request-id", format!("req_{status}"))],
            json!({
                "type": "error",
                "error": {"type": kind, "message": message},
                "request_id": format!("req_{status}")
            }),
        )
    }
}

/// One request the stand-in received.
#[derive(Debug, Clone)]
pub struct Seen {
    /// Its headers.
    pub headers: HeaderMap,
    /// Its JSON body.
    pub body: Value,
}

#[derive(Debug, Default)]
struct MockState {
    script: VecDeque<Reply>,
    fallback: Option<Reply>,
    seen: Vec<Seen>,
}

/// A local Messages API on an ephemeral port.
#[derive(Debug, Clone)]
pub struct MockApi {
    state: Arc<Mutex<MockState>>,
    /// `http://127.0.0.1:<port>`.
    pub url: Url,
}

impl MockApi {
    /// Starts it; it answers `fallback` once the script is used up.
    pub async fn start(fallback: Reply) -> Self {
        let state = Arc::new(Mutex::new(MockState {
            fallback: Some(fallback),
            ..MockState::default()
        }));
        // A 5 MiB photo is about 7 MB of base64: past axum's default limit.
        let app = Router::new()
            .route("/v1/messages", post(messages))
            .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
            .with_state(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            state,
            url: Url::parse(&format!("http://{addr}")).unwrap(),
        }
    }

    /// Answers these first, in order.
    pub fn script(&self, replies: impl IntoIterator<Item = Reply>) {
        self.state.lock().unwrap().script.extend(replies);
    }

    /// Every request so far.
    pub fn seen(&self) -> Vec<Seen> {
        self.state.lock().unwrap().seen.clone()
    }

    /// How many requests so far.
    pub fn calls(&self) -> usize {
        self.state.lock().unwrap().seen.len()
    }

    /// A configuration pointing at this stand-in, with `KEY`.
    pub fn config(&self) -> RecognizeConfig {
        RecognizeConfig::new(ApiKey::new(KEY).unwrap(), self.url.clone())
    }

    /// Like [`MockApi::config`] with other tuning.
    pub fn config_with(&self, tuning: Tuning) -> RecognizeConfig {
        RecognizeConfig {
            tuning,
            ..self.config()
        }
    }
}

async fn messages(
    State(state): State<Arc<Mutex<MockState>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let reply = {
        let mut state = state.lock().unwrap();
        state.seen.push(Seen {
            headers,
            body: serde_json::from_slice(&body).unwrap_or(Value::Null),
        });
        state
            .script
            .pop_front()
            .or_else(|| state.fallback.clone())
            .unwrap()
    };
    respond(reply).await
}

async fn respond(mut reply: Reply) -> Response {
    loop {
        match reply {
            Reply::Slow(wait, inner) => {
                tokio::time::sleep(wait).await;
                reply = *inner;
            }
            Reply::Json(status, headers, body) => {
                let mut response =
                    (StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response();
                for (name, value) in headers {
                    response.headers_mut().insert(name, value.parse().unwrap());
                }
                return response;
            }
        }
    }
}

/// Short timings so the slow paths run fast, and room for many calls.
pub fn quick() -> Tuning {
    Tuning {
        call_timeout: Duration::from_secs(3),
        retry_delay: Duration::from_millis(50),
        queue_wait: Duration::from_millis(200),
        rate: RateLimits {
            per_person_per_minute: 100,
            per_person_per_hour: 1000,
            household_per_day: 1000,
        },
        ..Tuning::default()
    }
}

/// The app with the inventory permissions and recognize.
pub async fn app(config: RecognizeConfig) -> TestApp {
    TestApp::with_modules(
        ModuleRegistry::new()
            .register(InventoryPermissions)
            .unwrap()
            .register(RecognizeModule::new(config))
            .unwrap(),
    )
    .await
}

/// Tokens for each kind of person.
#[derive(Debug, Clone)]
pub struct People {
    /// The household admin.
    pub admin: String,
    /// Preset Partner.
    pub partner: String,
    /// Preset Kid (may change the inventory).
    pub kid: String,
    /// Preset House-sitter (may only look).
    pub sitter: String,
    /// No preset, no grants.
    pub nobody: String,
    /// The kid's user id.
    pub kid_id: Uuid,
}

/// One person per preset, signed in on the app.
pub async fn people(app: &TestApp) -> People {
    let db = &app.db;
    let with_preset = |name: &'static str, preset: Option<&'static str>| async move {
        let user = db.user(name).await;
        if let Some(preset) = preset {
            let id = db.preset(preset).await;
            db.set_preset(user.id, Some(id)).await;
        }
        (user.id, db.session(user.id).await)
    };
    let admin = db.admin("Walid").await;
    let (_, partner) = with_preset("Sara", Some("Partner")).await;
    let (kid_id, kid) = with_preset("Noor", Some("Kid")).await;
    let (_, sitter) = with_preset("Oma", Some("House-sitter")).await;
    let (_, nobody) = with_preset("Gast", None).await;
    People {
        admin: db.session(admin.id).await,
        partner,
        kid,
        sitter,
        nobody,
        kid_id,
    }
}

/// `POST /api/v1/recognize[?query]` with a photo.
pub async fn recognize(
    app: &TestApp,
    token: Option<&str>,
    query: &str,
    content_type: Option<&str>,
    photo: Vec<u8>,
) -> TestResponse {
    let uri = if query.is_empty() {
        "/api/v1/recognize".to_owned()
    } else {
        format!("/api/v1/recognize?{query}")
    };
    let mut builder = Request::builder().method(Method::POST).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(content_type) = content_type {
        builder = builder.header(header::CONTENT_TYPE, content_type);
    }
    app.request(builder.body(Body::from(photo)).unwrap()).await
}

/// A JPEG from `token`.
pub async fn recognize_jpeg(app: &TestApp, token: &str) -> TestResponse {
    recognize(app, Some(token), "", Some("image/jpeg"), jpeg()).await
}

/// Asserts a problem document with this status, code and detail.
#[track_caller]
pub fn assert_problem(response: &TestResponse, status: u16, code: &str, detail: &str) {
    assert_eq!(response.status.as_u16(), status, "{}", response.text());
    assert_eq!(
        response.header("content-type"),
        Some("application/problem+json")
    );
    let body = response.value();
    assert_eq!(body["code"], code, "{body}");
    assert_eq!(body["status"], status);
    assert_eq!(body["detail"], detail, "{body}");
}
