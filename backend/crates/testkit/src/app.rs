use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use http::{HeaderMap, Method, Request, StatusCode, header};
use serde::Serialize;
use serde::de::DeserializeOwned;
use thuis_api::{AppState, AppStateParts};
use thuis_kernel::boot::{self, BackgroundTasks, Boot};
use thuis_kernel::config::{Config, Source};
use thuis_kernel::services::ServicesBuilder;
use thuis_kernel::{ModuleRegistry, SharedClock, migrations};
use tower::ServiceExt;

use crate::{FakeClock, TestDb};

/// The whole application against a fresh test database.
///
/// ```ignore
/// let app = TestApp::new().await;
/// let alice = app.db.user("Alice").await;
/// let token = app.db.session(alice.id).await;
/// let me = app.get_as("/api/v1/me", &token).await;
/// assert_eq!(me.status, 200);
/// ```
pub struct TestApp {
    /// The test database (fixtures: `app.db.user(..)`).
    pub db: TestDb,
    /// The clock the application sees.
    pub clock: Arc<FakeClock>,
    state: AppState,
    router: Router,
    _tasks: BackgroundTasks,
}

impl std::fmt::Debug for TestApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestApp").field("db", &self.db).finish()
    }
}

impl TestApp {
    /// Kernel only.
    pub async fn new() -> Self {
        Self::with_modules(ModuleRegistry::new()).await
    }

    /// Kernel plus `modules` (their migrations are applied too).
    pub async fn with_modules(modules: ModuleRegistry<AppState>) -> Self {
        Self::with_modules_and_env(modules, HashMap::new()).await
    }

    /// Like [`TestApp::with_modules`], with extra environment variables for
    /// area start hooks (`boot.env`), such as OIDC settings.
    pub async fn with_modules_and_env(
        modules: ModuleRegistry<AppState>,
        env: HashMap<String, String>,
    ) -> Self {
        let plan = migrations::plan(&modules).expect("migration plan");
        let db = TestDb::with_plan(&plan).await;

        let mut vars: HashMap<String, String> = [
            ("THUIS_PUBLIC_ORIGIN", "http://thuis.test"),
            ("THUIS_BIND", "127.0.0.1:0"),
            ("THUIS_LOG_FORMAT", "pretty"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let files_dir = std::env::temp_dir().join(db.name());
        vars.insert(
            "THUIS_FILES_DIR".into(),
            files_dir.to_string_lossy().into_owned(),
        );
        vars.extend(env);
        let source = move |name: &str| vars.get(name).cloned();
        let config = Config::load(&source).expect("test config");

        let clock = Arc::new(FakeClock::default());
        let shared: SharedClock = clock.clone();
        let info = modules.info();
        let mut services = ServicesBuilder::new();
        let mut tasks = BackgroundTasks::new();
        boot::start(&mut Boot {
            env: &source as &dyn Source,
            config: &config,
            db: db.database(),
            clock: &shared,
            modules: &info,
            services: &mut services,
            tasks: &mut tasks,
        })
        .await
        .expect("kernel start-up");

        let state = AppState::new(AppStateParts {
            config,
            db: db.database().clone(),
            clock: shared,
            modules: Arc::new(modules),
            services: services.build(),
            migrations: plan,
        });
        let router = thuis_api::router(state.clone());
        Self {
            db,
            clock,
            state,
            router,
            _tasks: tasks,
        }
    }

    /// The application state.
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// Sends a request through the full router and returns the response
    /// with its body unread, for streams (SSE): read frames from
    /// `response.into_body()` as they come, with a timeout.
    pub async fn request_stream(&self, request: Request<Body>) -> http::Response<Body> {
        self.router
            .clone()
            .oneshot(request)
            .await
            .expect("the router is infallible")
    }

    /// Sends a request through the full router (middleware included).
    pub async fn request(&self, request: Request<Body>) -> TestResponse {
        let response = self.request_stream(request).await;
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read body");
        TestResponse {
            status,
            headers,
            body,
        }
    }

    /// `GET path` without credentials.
    pub async fn get(&self, path: &str) -> TestResponse {
        self.send(Method::GET, path, None, None::<&()>).await
    }

    /// `GET path` with a bearer token.
    pub async fn get_as(&self, path: &str, token: &str) -> TestResponse {
        self.send(Method::GET, path, Some(token), None::<&()>).await
    }

    /// `GET path` with the token in the web console's session cookie.
    pub async fn get_with_cookie(&self, path: &str, token: &str) -> TestResponse {
        let request = Request::builder()
            .uri(path)
            .header(
                header::COOKIE,
                format!("{}={token}", thuis_api::extract::SESSION_COOKIE),
            )
            .body(Body::empty())
            .expect("request");
        self.request(request).await
    }

    /// Any method, optional bearer token, optional JSON body.
    pub async fn send<T: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        json: Option<&T>,
    ) -> TestResponse {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let body = match json {
            Some(value) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(serde_json::to_vec(value).expect("serialise body"))
            }
            None => Body::empty(),
        };
        self.request(builder.body(body).expect("request")).await
    }
}

/// A buffered response.
#[derive(Debug, Clone)]
pub struct TestResponse {
    /// Status code.
    pub status: StatusCode,
    /// Headers.
    pub headers: HeaderMap,
    /// Body bytes.
    pub body: Bytes,
}

impl TestResponse {
    /// The body as `T` (panics with the body text if it does not parse).
    pub fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "body is not the expected JSON ({e}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    /// The body as a JSON value.
    pub fn value(&self) -> serde_json::Value {
        self.json()
    }

    /// The body as text.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// A header as text.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
}
