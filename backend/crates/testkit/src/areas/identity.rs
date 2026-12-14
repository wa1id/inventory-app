//! Identity fixtures: a mock OpenID provider standing in for Pocket ID
//! ([`MockOidc`]), a cookie-keeping [`Browser`] that walks the sign-in
//! redirects between Thuis and the mock, and PKCE helpers for the app flow.
//!
//! ```ignore
//! let oidc = MockOidc::start().await;
//! let app = TestApp::with_modules_and_env(ModuleRegistry::new(), oidc.env()).await;
//! let alice = app.db.admin("Alice").await;
//! app.db.bind_subject(alice.id, "sub-alice").await;
//! oidc.sign_in_as("sub-alice");
//! let mut browser = Browser::new(&app, &oidc);
//! let done = browser.follow("/auth/login?return_to=/inventory").await;
//! assert_eq!(done.header("location"), Some("/inventory"));
//! assert!(browser.cookie("__Host-thuis_session").is_some());
//! ```
//!
//! The mock serves discovery, JWKS, `/authorize` (signs in whoever the
//! test chose, no page), the token endpoint (client secret, PKCE and
//! redirect URI checked) and Pocket ID's admin API (`/api/admin/users`,
//! one-time access tokens, `/lc/<token>`), on a real loopback port: Thuis
//! talks to it over HTTP. Browser-side requests go to its router in
//! process.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use http::{Method, Request, header};
use jsonwebtoken::jwk::{Jwk, JwkSet, KeyAlgorithm, PublicKeyUse};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thuis_kernel::identity::token;
use tower::ServiceExt;
use uuid::Uuid;

use crate::{TestApp, TestResponse};

/// The client id Thuis is registered with at the mock.
pub const CLIENT_ID: &str = "thuis-test";
/// Its secret (written to a file for `THUIS_OIDC_CLIENT_SECRET_FILE`).
pub const CLIENT_SECRET: &str = "mock-client-secret";
/// The Pocket ID API key the mock accepts.
pub const API_KEY: &str = "mock-api-key";
/// Thuis' origin in tests.
pub const APP_ORIGIN: &str = "http://thuis.test";
/// The redirect URI the mock accepts (TestApp's origin + `/auth/callback`).
pub const REDIRECT_URI: &str = "http://thuis.test/auth/callback";
/// The app's redirect URI (Thuis' default allow-list).
pub const APP_REDIRECT_URI: &str = "thuis://auth/callback";

/// Changes to the next ID token the mock issues (to test validation).
#[derive(Debug, Clone, Default)]
pub struct Tweaks {
    /// Use this nonce instead of the one the sign-in sent.
    pub nonce: Option<String>,
    /// Leave the nonce out.
    pub omit_nonce: bool,
    /// Use this audience instead of the client id.
    pub audience: Option<Value>,
    /// Add this `azp`.
    pub azp: Option<String>,
    /// Use this issuer.
    pub issuer: Option<String>,
    /// Expired ten minutes ago.
    pub expired: bool,
    /// Sign with a key that is not in the JWKS (key id `unknown`).
    pub unknown_key: bool,
    /// Sign with HS256 using the client secret (must be refused).
    pub hmac: bool,
}

#[derive(Debug, Clone)]
struct IssuedCode {
    subject: String,
    nonce: Option<String>,
    challenge: String,
    redirect_uri: String,
    used: bool,
    tweaks: Tweaks,
}

struct SigningKey {
    kid: String,
    alg: Algorithm,
    key: EncodingKey,
    public: Jwk,
}

#[derive(Default)]
struct Mock {
    issuer: String,
    keys: Vec<SigningKey>,
    /// Who `/authorize` signs in (the browser's Pocket ID session).
    signed_in: Option<String>,
    cancel_next: bool,
    next_tweaks: Option<Tweaks>,
    codes: HashMap<String, IssuedCode>,
    /// Pocket ID accounts made through the admin API: (id, display name).
    users: Vec<(String, String)>,
    login_codes: HashMap<String, String>,
    jwks_fetches: usize,
    token_requests: usize,
}

type Shared = Arc<Mutex<Mock>>;

/// A mock OpenID provider (and Pocket ID admin API) on a loopback port.
pub struct MockOidc {
    /// `http://127.0.0.1:<port>`.
    pub issuer: String,
    router: Router,
    state: Shared,
    dir: PathBuf,
    server: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for MockOidc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MockOidc")
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

impl Drop for MockOidc {
    fn drop(&mut self) {
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl MockOidc {
    /// Starts the mock with one fresh ES256 signing key (`key-1`).
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the mock OIDC provider");
        let issuer = format!(
            "http://{}",
            listener.local_addr().expect("mock OIDC address")
        );
        let state: Shared = Arc::new(Mutex::new(Mock {
            issuer: issuer.clone(),
            keys: vec![ec_key("key-1")],
            ..Mock::default()
        }));
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/.well-known/jwks.json", get(jwks))
            .route("/authorize", get(authorize))
            .route("/api/oidc/token", post(token_endpoint))
            .route("/api/admin/users", post(create_user))
            .route(
                "/api/admin/users/{id}/one-time-access-token",
                post(create_login_code),
            )
            .route("/lc/{token}", get(use_login_code))
            .with_state(Arc::clone(&state));
        let served = router.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, served)
                .await
                .expect("mock OIDC provider");
        });
        let dir = std::env::temp_dir().join(format!("thuis-mock-oidc-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&dir).expect("mock OIDC secret dir");
        std::fs::write(dir.join("client_secret"), format!("{CLIENT_SECRET}\n"))
            .expect("write client secret");
        std::fs::write(dir.join("api_key"), API_KEY).expect("write API key");
        Self {
            issuer,
            router,
            state,
            dir,
            server,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Mock> {
        lock(&self.state)
    }

    /// Environment for `TestApp::with_modules_and_env`: OIDC only.
    pub fn env(&self) -> HashMap<String, String> {
        HashMap::from([
            ("THUIS_OIDC_ISSUER".to_owned(), self.issuer.clone()),
            ("THUIS_OIDC_CLIENT_ID".to_owned(), CLIENT_ID.to_owned()),
            (
                "THUIS_OIDC_CLIENT_SECRET_FILE".to_owned(),
                self.dir
                    .join("client_secret")
                    .to_string_lossy()
                    .into_owned(),
            ),
        ])
    }

    /// [`MockOidc::env`] plus Pocket ID's admin API.
    pub fn env_with_pocket_id(&self) -> HashMap<String, String> {
        let mut env = self.env();
        env.insert("THUIS_POCKET_ID_URL".to_owned(), self.issuer.clone());
        env.insert(
            "THUIS_POCKET_ID_API_KEY_FILE".to_owned(),
            self.dir.join("api_key").to_string_lossy().into_owned(),
        );
        env
    }

    /// The browser is signed in at Pocket ID as `subject`: `/authorize`
    /// answers for them.
    pub fn sign_in_as(&self, subject: &str) {
        self.lock().signed_in = Some(subject.to_owned());
    }

    /// Nobody is signed in at Pocket ID.
    pub fn sign_out(&self) {
        self.lock().signed_in = None;
    }

    /// The person cancels the next sign-in (`error=access_denied`).
    pub fn cancel_next(&self) {
        self.lock().cancel_next = true;
    }

    /// Changes the next ID token.
    pub fn tweak_next_token(&self, tweaks: Tweaks) {
        self.lock().next_tweaks = Some(tweaks);
    }

    /// Replaces the signing keys with one new ES256 key `kid`; the old
    /// ones leave the JWKS.
    pub fn rotate_key(&self, kid: &str) {
        self.lock().keys = vec![ec_key(kid)];
    }

    /// Adds an RS256 key `kid` and signs with it from now on (the others
    /// stay in the JWKS).
    pub fn use_rsa_key(&self, kid: &str) {
        self.lock().keys.insert(0, rsa_key(kid));
    }

    /// How often Thuis fetched the JWKS.
    pub fn jwks_fetches(&self) -> usize {
        self.lock().jwks_fetches
    }

    /// How often Thuis called the token endpoint.
    pub fn token_requests(&self) -> usize {
        self.lock().token_requests
    }

    /// Accounts made through the admin API: (id, display name).
    pub fn users(&self) -> Vec<(String, String)> {
        self.lock().users.clone()
    }

    /// One-time codes issued and not used yet.
    pub fn unused_login_codes(&self) -> usize {
        self.lock().login_codes.len()
    }

    /// Sends a request to the mock in process (a browser visiting it).
    pub async fn request(&self, request: Request<Body>) -> TestResponse {
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("mock router is infallible");
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read mock body");
        TestResponse {
            status,
            headers,
            body,
        }
    }
}

fn lock(state: &Shared) -> std::sync::MutexGuard<'_, Mock> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn ec_key(kid: &str) -> SigningKey {
    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    let pkcs8 =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
            .expect("generate an EC key");
    let key = EncodingKey::from_ec_der(pkcs8.as_ref());
    signing_key(kid, Algorithm::ES256, key)
}

fn rsa_key(kid: &str) -> SigningKey {
    use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    let pair = KeyPair::generate(KeySize::Rsa2048).expect("generate an RSA key");
    let pkcs8: Pkcs8V1Der<'static> = pair.as_der().expect("RSA key as PKCS#8");
    let key = EncodingKey::from_rsa_der(pkcs1_from_pkcs8(pkcs8.as_ref()));
    signing_key(kid, Algorithm::RS256, key)
}

fn signing_key(kid: &str, alg: Algorithm, key: EncodingKey) -> SigningKey {
    let mut public = Jwk::from_encoding_key(&key, alg).expect("public JWK");
    public.common.key_id = Some(kid.to_owned());
    public.common.public_key_use = Some(PublicKeyUse::Signature);
    public.common.key_algorithm = Some(match alg {
        Algorithm::RS256 => KeyAlgorithm::RS256,
        _ => KeyAlgorithm::ES256,
    });
    SigningKey {
        kid: kid.to_owned(),
        alg,
        key,
        public,
    }
}

/// The `RSAPrivateKey` inside a PKCS#8 `PrivateKeyInfo` (DER):
/// SEQUENCE { INTEGER version, SEQUENCE algorithm, OCTET STRING key }.
fn pkcs1_from_pkcs8(der: &[u8]) -> &[u8] {
    fn read(der: &[u8], at: usize) -> (u8, usize, usize) {
        let tag = der[at];
        let first = der[at + 1];
        if first < 0x80 {
            (tag, at + 2, usize::from(first))
        } else {
            let n = usize::from(first & 0x7f);
            let len = der[at + 2..at + 2 + n]
                .iter()
                .fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
            (tag, at + 2 + n, len)
        }
    }
    let (tag, body, _) = read(der, 0);
    assert_eq!(tag, 0x30, "PKCS#8 is a SEQUENCE");
    let (_, start, len) = read(der, body); // version
    let (_, start, len) = read(der, start + len); // algorithm
    let (tag, start, len) = read(der, start + len); // private key
    assert_eq!(tag, 0x04, "the PKCS#8 key is an OCTET STRING");
    &der[start..start + len]
}

async fn discovery(State(state): State<Shared>) -> Response {
    let issuer = lock(&state).issuer.clone();
    axum::Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/api/oidc/token"),
        "jwks_uri": format!("{issuer}/.well-known/jwks.json"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["ES256", "RS256"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
    }))
    .into_response()
}

async fn jwks(State(state): State<Shared>) -> Response {
    let mut mock = lock(&state);
    mock.jwks_fetches += 1;
    let set = JwkSet {
        keys: mock.keys.iter().map(|k| k.public.clone()).collect(),
    };
    axum::Json(set).into_response()
}

#[derive(Debug, Deserialize)]
struct AuthorizeQuery {
    response_type: String,
    client_id: String,
    redirect_uri: String,
    scope: String,
    state: String,
    nonce: Option<String>,
    code_challenge: String,
    code_challenge_method: String,
}

async fn authorize(State(state): State<Shared>, Query(q): Query<AuthorizeQuery>) -> Response {
    if q.response_type != "code"
        || q.client_id != CLIENT_ID
        || q.redirect_uri != REDIRECT_URI
        || !q.scope.split(' ').any(|s| s == "openid")
        || q.code_challenge_method != "S256"
    {
        return (StatusCode::BAD_REQUEST, "bad authorize request").into_response();
    }
    let mut mock = lock(&state);
    let issuer = mock.issuer.clone();
    let mut target = url::Url::parse(&q.redirect_uri).expect("redirect uri");
    if std::mem::take(&mut mock.cancel_next) {
        target
            .query_pairs_mut()
            .append_pair("error", "access_denied")
            .append_pair("state", &q.state);
        return Redirect::to(target.as_str()).into_response();
    }
    let Some(subject) = mock.signed_in.clone() else {
        return (StatusCode::UNAUTHORIZED, "nobody is signed in at the mock").into_response();
    };
    let code = token::random().expect("random").expose().to_owned();
    let tweaks = mock.next_tweaks.take().unwrap_or_default();
    mock.codes.insert(
        code.clone(),
        IssuedCode {
            subject,
            nonce: q.nonce.clone(),
            challenge: q.code_challenge.clone(),
            redirect_uri: q.redirect_uri.clone(),
            used: false,
            tweaks,
        },
    );
    target
        .query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &q.state)
        .append_pair("iss", &issuer);
    Redirect::to(target.as_str()).into_response()
}

#[derive(Debug, Deserialize)]
struct TokenForm {
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: String,
}

fn grant_error(error: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        axum::Json(json!({ "error": error })),
    )
        .into_response()
}

async fn token_endpoint(
    State(state): State<Shared>,
    headers: HeaderMap,
    axum::Form(form): axum::Form<TokenForm>,
) -> Response {
    let mut mock = lock(&state);
    mock.token_requests += 1;
    let expected = format!(
        "Basic {}",
        STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}"))
    );
    if headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some(expected.as_str())
    {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({ "error": "invalid_client" })),
        )
            .into_response();
    }
    if form.grant_type != "authorization_code" {
        return grant_error("unsupported_grant_type");
    }
    let Some(issued) = mock.codes.get_mut(&form.code) else {
        return grant_error("invalid_grant");
    };
    if issued.used || issued.redirect_uri != form.redirect_uri {
        return grant_error("invalid_grant");
    }
    issued.used = true;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(form.code_verifier.as_bytes()));
    if challenge != issued.challenge {
        return grant_error("invalid_grant");
    }
    let issued = issued.clone();
    let id_token = sign_id_token(&mock, &issued);
    axum::Json(json!({
        "access_token": "mock-access-token",
        "token_type": "Bearer",
        "expires_in": 300,
        "id_token": id_token,
    }))
    .into_response()
}

fn sign_id_token(mock: &Mock, issued: &IssuedCode) -> String {
    let t = &issued.tweaks;
    let now = chrono::Utc::now().timestamp();
    let (iat, exp) = if t.expired {
        (now - 900, now - 600)
    } else {
        (now, now + 300)
    };
    let mut claims = json!({
        "iss": t.issuer.clone().unwrap_or_else(|| mock.issuer.clone()),
        "sub": issued.subject,
        "aud": t.audience.clone().unwrap_or_else(|| json!(CLIENT_ID)),
        "iat": iat,
        "exp": exp,
        "name": "Mock Person",
        "email": "person@example.test",
    });
    if !t.omit_nonce
        && let Some(nonce) = t.nonce.clone().or_else(|| issued.nonce.clone())
    {
        claims["nonce"] = json!(nonce);
    }
    if let Some(azp) = &t.azp {
        claims["azp"] = json!(azp);
    }
    if t.hmac {
        let mut header = Header::new(Algorithm::HS256);
        header.kid = mock.keys.first().map(|k| k.kid.clone());
        return jsonwebtoken::encode(
            &header,
            &claims,
            &EncodingKey::from_secret(CLIENT_SECRET.as_bytes()).expect("HMAC key"),
        )
        .expect("sign HS256");
    }
    if t.unknown_key {
        let stray = ec_key("unknown");
        let mut header = Header::new(stray.alg);
        header.kid = Some(stray.kid.clone());
        return jsonwebtoken::encode(&header, &claims, &stray.key).expect("sign");
    }
    let key = mock.keys.first().expect("a signing key");
    let mut header = Header::new(key.alg);
    header.kid = Some(key.kid.clone());
    jsonwebtoken::encode(&header, &claims, &key.key).expect("sign ID token")
}

fn api_key_ok(headers: &HeaderMap) -> bool {
    headers.get("x-api-key").and_then(|v| v.to_str().ok()) == Some(API_KEY)
}

async fn create_user(
    State(state): State<Shared>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !api_key_ok(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(username) = body["username"].as_str().filter(|u| !u.is_empty()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let id = Uuid::now_v7().to_string();
    let display = body["displayName"].as_str().unwrap_or(username).to_owned();
    lock(&state).users.push((id.clone(), display.clone()));
    (
        StatusCode::CREATED,
        axum::Json(json!({ "id": id, "username": username, "displayName": display })),
    )
        .into_response()
}

async fn create_login_code(
    State(state): State<Shared>,
    headers: HeaderMap,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !api_key_ok(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if body["ttl"].as_u64().is_none_or(|ttl| ttl < 60) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut mock = lock(&state);
    if !mock.users.iter().any(|(u, _)| *u == id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let code: String = token::random()
        .expect("random")
        .expose()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(16)
        .collect();
    mock.login_codes.insert(code.clone(), id);
    (StatusCode::CREATED, axum::Json(json!({ "token": code }))).into_response()
}

#[derive(Debug, Deserialize)]
struct LoginCodeQuery {
    redirect: Option<String>,
}

async fn use_login_code(
    State(state): State<Shared>,
    Path(code): Path<String>,
    Query(q): Query<LoginCodeQuery>,
) -> Response {
    let mut mock = lock(&state);
    let Some(user) = mock.login_codes.remove(&code) else {
        return (StatusCode::BAD_REQUEST, "unknown login code").into_response();
    };
    mock.signed_in = Some(user);
    let issuer = mock.issuer.clone();
    let target = match q
        .redirect
        .filter(|r| r.starts_with('/') && !r.starts_with("//"))
    {
        Some(path) => format!("{issuer}{path}"),
        None => format!("{issuer}/settings/account"),
    };
    Redirect::to(&target).into_response()
}

/// A PKCE verifier and its S256 challenge, as the app makes them.
pub fn pkce_pair() -> (String, String) {
    let verifier = token::random().expect("random").expose().to_owned();
    let challenge = token::pkce_challenge(&verifier);
    (verifier, challenge)
}

/// The query string for the app flow (`/auth/login?...`).
pub fn app_login_query(challenge: &str, state: &str) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query
        .append_pair("client", "app")
        .append_pair("redirect_uri", APP_REDIRECT_URI)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state);
    query.finish()
}

/// A query parameter of an absolute (any scheme) or relative URL.
pub fn query_param(location: &str, name: &str) -> Option<String> {
    let url = url::Url::parse(location)
        .or_else(|_| url::Url::parse(&format!("http://x{location}")))
        .ok()?;
    url.query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

#[derive(Debug, Clone)]
struct Cookie {
    name: String,
    value: String,
    path: String,
}

/// A browser: keeps Thuis' cookies and walks redirects between Thuis
/// (`TestApp`, origin `http://thuis.test`) and the mock provider.
#[derive(Debug)]
pub struct Browser<'a> {
    app: &'a TestApp,
    oidc: &'a MockOidc,
    jar: Vec<Cookie>,
    /// Sent as `CF-Connecting-IP` (the rate limiter's client key).
    pub client_ip: String,
}

impl<'a> Browser<'a> {
    /// A browser with no cookies.
    pub fn new(app: &'a TestApp, oidc: &'a MockOidc) -> Self {
        Self {
            app,
            oidc,
            jar: Vec::new(),
            client_ip: "198.51.100.1".to_owned(),
        }
    }

    /// The value of a cookie Thuis set.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.jar
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.value.as_str())
    }

    /// Names of the cookies Thuis set.
    pub fn cookie_names(&self) -> Vec<String> {
        self.jar.iter().map(|c| c.name.clone()).collect()
    }

    /// Forgets every cookie (another browser).
    pub fn clear_cookies(&mut self) {
        self.jar.clear();
    }

    /// `GET url` (Thuis path, `http://thuis.test/...` or a mock URL).
    pub async fn get(&mut self, url: &str) -> TestResponse {
        self.send(Method::GET, url, None, &[]).await
    }

    /// `GET url` with extra headers (sent after the jar's cookies).
    pub async fn get_with_headers(&mut self, url: &str, headers: &[(&str, &str)]) -> TestResponse {
        self.send(Method::GET, url, None, headers).await
    }

    /// `POST url` with a urlencoded body and extra headers.
    pub async fn post_form(
        &mut self,
        url: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> TestResponse {
        self.send(Method::POST, url, Some(body.to_owned()), headers)
            .await
    }

    async fn send(
        &mut self,
        method: Method,
        url: &str,
        form: Option<String>,
        extra: &[(&str, &str)],
    ) -> TestResponse {
        if let Some(rest) = url.strip_prefix(&self.oidc.issuer) {
            let request = Request::builder()
                .method(method)
                .uri(if rest.is_empty() { "/" } else { rest })
                .body(Body::empty())
                .expect("mock request");
            return self.oidc.request(request).await;
        }
        let path = url.strip_prefix(APP_ORIGIN).unwrap_or(url);
        assert!(path.starts_with('/'), "not a Thuis or mock URL: {url}");
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("cf-connecting-ip", &self.client_ip);
        let path_only = path.split('?').next().unwrap_or(path);
        let cookies: Vec<String> = self
            .jar
            .iter()
            .filter(|c| path_only.starts_with(&c.path))
            .map(|c| format!("{}={}", c.name, c.value))
            .collect();
        if !cookies.is_empty() {
            builder = builder.header(header::COOKIE, cookies.join("; "));
        }
        for (name, value) in extra {
            builder = builder.header(*name, *value);
        }
        let body = match form {
            Some(form) => {
                builder = builder.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
                Body::from(form)
            }
            None => Body::empty(),
        };
        let response = self.app.request(builder.body(body).expect("request")).await;
        for value in response.headers.get_all(header::SET_COOKIE) {
            self.store(value.to_str().expect("cookie header"));
        }
        response
    }

    fn store(&mut self, set_cookie: &str) {
        let mut parts = set_cookie.split(';');
        let Some((name, value)) = parts.next().and_then(|p| p.trim().split_once('=')) else {
            return;
        };
        let mut path = "/".to_owned();
        let mut delete = false;
        for attr in parts {
            let attr = attr.trim();
            if let Some(p) = attr.strip_prefix("Path=") {
                p.clone_into(&mut path);
            }
            if attr == "Max-Age=0" {
                delete = true;
            }
        }
        self.jar.retain(|c| !(c.name == name && c.path == path));
        if !delete {
            self.jar.push(Cookie {
                name: name.to_owned(),
                value: value.to_owned(),
                path,
            });
        }
    }

    /// Visits `url` and follows redirects through the sign-in: Thuis'
    /// `/auth/...` and `/invite/...` routes and the mock's `/authorize` and
    /// `/lc/...`. Returns the first response that is not such a redirect
    /// (a page, or a redirect elsewhere: the app's `thuis://`, a console
    /// path, Pocket ID's passkey page).
    pub async fn follow(&mut self, url: &str) -> TestResponse {
        let mut next = url.to_owned();
        for _ in 0..10 {
            let response = self.get(&next).await;
            if !response.status.is_redirection() {
                return response;
            }
            let location = response
                .header("location")
                .expect("redirect without Location")
                .to_owned();
            let to_mock = location
                .strip_prefix(&self.oidc.issuer)
                .is_some_and(|p| p.starts_with("/authorize") || p.starts_with("/lc/"));
            let app_path = location.strip_prefix(APP_ORIGIN).unwrap_or(&location);
            let to_app = app_path.starts_with("/auth/") || app_path.starts_with("/invite/");
            if !(to_mock || to_app) {
                return response;
            }
            next = location;
        }
        panic!("too many redirects from {url}");
    }
}

impl crate::TestDb {
    /// Binds `user` to the OIDC subject `subject` (as a redeemed invite
    /// would).
    pub async fn bind_subject(&self, user: Uuid, subject: &str) {
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "UPDATE core.users SET oidc_sub = $2 WHERE id = $1",
            user,
            subject
        )
        .execute(&mut *tx)
        .await
        .expect("bind subject");
        tx.commit().await.expect("commit");
    }

    /// Sets a person's status (`invited`, `active`, `disabled`).
    pub async fn set_status(&self, user: Uuid, status: &str) {
        let mut tx = self.system().begin().await.expect("begin");
        sqlx::query!(
            "UPDATE core.users SET status = $2 WHERE id = $1",
            user,
            status
        )
        .execute(&mut *tx)
        .await
        .expect("set status");
        tx.commit().await.expect("commit");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsa_keys_convert_and_sign() {
        let key = rsa_key("r1");
        let mut header = Header::new(key.alg);
        header.kid = Some(key.kid.clone());
        let token = jsonwebtoken::encode(&header, &json!({"sub": "x"}), &key.key).unwrap();
        assert_eq!(token.split('.').count(), 3);
    }

    #[test]
    fn query_params_are_read_from_custom_schemes() {
        assert_eq!(
            query_param("thuis://auth/callback?code=abc&state=s", "code").as_deref(),
            Some("abc")
        );
        assert_eq!(query_param("/x?y=1", "y").as_deref(), Some("1"));
    }
}
