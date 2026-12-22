//! The admin web console: server-rendered HTML pages under `/admin` for the
//! household admin, over the same kernel APIs the JSON routes use.
//!
//! * Templates are [maud](https://maud.lambda.xyz/) `html!` blocks: checked
//!   when the crate compiles, every spliced value HTML-escaped.
//! * htmx (vendored, [`assets`]) adds partial updates; every page and form
//!   also works as a plain page and a plain form post.
//! * The gate ([`gate`]) runs in front of every page, and in front of the
//!   answer to a wrong method too: no web session → the sign-in page; not
//!   the admin → a plain 403 page; POST, PUT, PATCH and DELETE need our
//!   origin and the CSRF token (the `X-CSRF-Token` header htmx sends from
//!   `hx-headers`, or the `_csrf` field of a plain urlencoded form).
//! * A region that refreshes itself (`id="<name>-live"`, `hx-trigger="every
//!   10s"`) is a background request: it does not count as use of the
//!   session, so the 12-hour idle limit still signs out an open tab.
//! * [`security_headers`] gives every response under `/admin` the strict
//!   CSP, `Referrer-Policy`, `nosniff`, and `Cache-Control: no-store` for
//!   pages.
//! * All words are in [`strings`]; times are Europe/Brussels ([`time`]).
//!
//! Modules add sections with [`Module::console`](thuis_kernel::Module::console);
//! see CONVENTIONS.md §13 for how to add a page.

mod account;
pub mod assets;
pub mod layout;
mod overview;
mod people;
mod presets;
mod printing;
mod sign_in;
mod spaces;
pub mod strings;
mod system;
pub mod time;

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{FromRequest, FromRequestParts, OriginalUri, Request, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, LOCATION, ORIGIN, REFERER,
    REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use maud::Html;
use thuis_db::ScopedDb;
use thuis_kernel::identity::{csrf, session};
use thuis_kernel::{Actor, Error};
use uuid::Uuid;

pub use layout::Section;
pub use strings::Strings;

use crate::AppState;
use crate::extract::{CredentialSource, credential, secure_cookies};

/// Where the console lives (Cloudflare Access protects this prefix).
pub const BASE: &str = "/admin";

/// The Content-Security-Policy of every console response.
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
     img-src 'self' data:; connect-src 'self'; form-action 'self'; \
     frame-ancestors 'none'; base-uri 'none'";

/// The largest plain form body the gate reads (to find `_csrf` in it).
/// Requests that carry the token in the `X-CSRF-Token` header are not read
/// by the gate at all, so uploads can be as large as their handler allows.
const MAX_FORM_BYTES: usize = 256 * 1024;

/// The id suffix of a region that refreshes itself (`#overview-live`,
/// `#printing-live`): htmx sends that id as `HX-Trigger` on each refresh.
pub const LIVE_SUFFIX: &str = "-live";

const HX_REQUEST: HeaderName = HeaderName::from_static("hx-request");
const HX_TRIGGER: HeaderName = HeaderName::from_static("hx-trigger");
const HX_REDIRECT: HeaderName = HeaderName::from_static("hx-redirect");
const HX_RETARGET: HeaderName = HeaderName::from_static("hx-retarget");
const HX_RESWAP: HeaderName = HeaderName::from_static("hx-reswap");

/// A module's section in the navigation.
#[derive(Debug, Clone)]
pub struct NavEntry {
    /// The module key: its pages are under `/admin/<key>`.
    pub key: &'static str,
    /// What the navigation says.
    pub title: &'static str,
}

/// The console's routes: `/admin/...` and `/` (which sends browsers to
/// the console).
pub fn router(state: &AppState) -> Router<AppState> {
    let mut gated = Router::new()
        .route("/", get(overview::page))
        .route("/people", get(people::list))
        .route("/people/new", get(people::new_form).post(people::create))
        .route("/people/{id}", get(people::page).post(people::update))
        .route("/people/{id}/permissions", post(people::permissions))
        .route("/people/{id}/admin", post(people::admin))
        .route("/people/{id}/deactivate", post(people::deactivate))
        .route("/people/{id}/reactivate", post(people::reactivate))
        .route("/people/{id}/link", post(people::link))
        .route(
            "/people/{id}/devices/{session}/sign-out",
            post(people::sign_out_device),
        )
        .route("/invites/{id}", get(people::invite))
        .route("/invites/{id}/cancel", post(people::cancel_invite))
        .route("/spaces", get(spaces::list).post(spaces::create))
        .route("/spaces/{id}", get(spaces::page).post(spaces::rename))
        .route("/spaces/{id}/delete", post(spaces::delete))
        .route("/spaces/{id}/restore", post(spaces::restore))
        .route("/spaces/{id}/members", post(spaces::add_member))
        .route("/spaces/{id}/members/{user}", post(spaces::update_member))
        .route(
            "/spaces/{id}/members/{user}/remove",
            post(spaces::remove_member),
        )
        .route("/presets", get(presets::page))
        .route("/presets/{id}", post(presets::update))
        .route("/system", get(system::page))
        .route("/system/jobs/{id}/retry", post(system::retry_job))
        .route("/printing", get(printing::page))
        .route("/printing/test", post(printing::test_label))
        .route("/account", get(account::page))
        .route(
            "/account/devices/{session}/sign-out",
            post(account::sign_out_device),
        );

    let mut nav = Vec::new();
    for (key, pages) in state.modules().console_pages() {
        nav.push(NavEntry {
            key,
            title: pages.title,
        });
        gated = gated.nest(&format!("/{key}"), pages.router);
    }
    let gate_state = GateState {
        app: state.clone(),
        nav: Arc::new(nav),
    };
    // Wrong methods are answered inside the gate and the headers too: the
    // app's JSON 405 (router.rs) only replaces method routers that still
    // have axum's default, which these no longer do.
    let gated = gated
        .method_not_allowed_fallback(wrong_method)
        .fallback(not_found)
        .layer(from_fn_with_state(gate_state, gate));

    let admin = Router::new()
        .route("/sign-in", get(sign_in::page))
        .route("/sign-in/wait", post(sign_in::wait))
        .route("/sign-out", post(sign_in::sign_out))
        .route("/assets/{file}", get(assets::serve))
        .merge(gated);

    Router::new()
        .route("/", get(|| async { Redirect::to(BASE) }))
        .nest(BASE, admin)
        .method_not_allowed_fallback(bare_wrong_method)
        .layer(from_fn(security_headers))
}

/// The request context of a console page: who is signed in, their
/// database, the CSRF token for forms, and the request's shape. The gate
/// puts it on every request it lets through; take it as a handler
/// argument.
#[derive(Clone)]
pub struct Console {
    actor: Arc<Actor>,
    db: ScopedDb,
    csrf: String,
    path: String,
    htmx: bool,
    now: DateTime<Utc>,
    nav: Arc<Vec<NavEntry>>,
}

impl std::fmt::Debug for Console {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Console")
            .field("actor", &self.actor.user_id())
            .field("path", &self.path)
            .field("htmx", &self.htmx)
            .finish_non_exhaustive()
    }
}

impl Console {
    /// The signed-in admin.
    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// Their row-level-security-scoped database.
    pub fn db(&self) -> &ScopedDb {
        &self.db
    }

    /// The words, in the admin's language.
    pub fn t(&self) -> &'static Strings {
        strings::for_locale(self.actor.locale())
    }

    /// The CSRF token for this session.
    pub fn csrf_token(&self) -> &str {
        &self.csrf
    }

    /// The hidden `_csrf` field every console form carries.
    pub fn csrf_field(&self) -> Html {
        maud::html! { input type="hidden" name=(csrf::FORM_FIELD) value=(self.csrf); }
    }

    /// The path (and query) asked for, as the browser sent it.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether htmx made this request (answer with a fragment).
    pub fn is_htmx(&self) -> bool {
        self.htmx
    }

    /// The moment this request started.
    pub fn now(&self) -> DateTime<Utc> {
        self.now
    }

    /// The modules' sections.
    pub fn nav(&self) -> &[NavEntry] {
        &self.nav
    }

    /// A full page in the console's layout.
    pub fn page(&self, section: Section, title: &str, content: Html) -> Response {
        layout::document(self, section, title, content).into_response()
    }

    /// A full page whose message area shows `flash` (a module's own words
    /// for its `?done=` keys, see [`Console::done_key`]); `None` falls back
    /// to the console's words for the key.
    pub fn page_with_flash(
        &self,
        section: Section,
        title: &str,
        flash: Option<&str>,
        content: Html,
    ) -> Response {
        layout::document_with(self, section, title, flash, content).into_response()
    }

    /// The `?done=` key of this request, if any (a module maps it to its
    /// own words and passes them to [`Console::page_with_flash`]).
    pub fn done_key(&self) -> Option<String> {
        layout::done_key(&self.path)
    }

    /// After a form that changed something: to `to` (a `/admin` path).
    /// htmx follows `HX-Redirect`; a plain form gets a 303. Add
    /// `?done=<key>` (a key of [`Strings::done`]) for a confirmation.
    pub fn redirect(&self, to: &str) -> Response {
        if self.htmx {
            let mut response = StatusCode::NO_CONTENT.into_response();
            if let Ok(value) = HeaderValue::from_str(to) {
                response.headers_mut().insert(HX_REDIRECT, value);
            }
            response
        } else {
            see_other(to)
        }
    }

    /// After a form that changed something: htmx gets `fragment` (the part
    /// of the page it swaps, with a confirmation in it); a plain form goes
    /// back to `to` with `?done=<done>`.
    pub fn done(&self, to: &str, done: &str, fragment: impl FnOnce() -> Html) -> Response {
        if self.htmx {
            fragment().into_response()
        } else {
            see_other(&with_done(to, done))
        }
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Console {
    type Rejection = ConsoleError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, ConsoleError> {
        parts.extensions.get::<Self>().cloned().ok_or_else(|| {
            ConsoleError::from(Error::internal(
                "console route outside the console gate (see console::router)",
            ))
        })
    }
}

/// `path?done=key`.
fn with_done(path: &str, done: &str) -> String {
    let sep = if path.contains('?') { '&' } else { '?' };
    let query = serde_urlencoded::to_string([("done", done)]).unwrap_or_default();
    format!("{path}{sep}{query}")
}

/// A 303 to `to`.
pub fn see_other(to: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(value) = HeaderValue::from_str(to) {
        response.headers_mut().insert(LOCATION, value);
    }
    response
}

/// A urlencoded form, already CSRF-checked by the gate. Repeated names
/// (checkboxes) are kept.
#[derive(Debug, Clone, Default)]
pub struct Fields(Vec<(String, String)>);

impl Fields {
    /// Parses a urlencoded body.
    pub fn parse(body: &[u8]) -> Self {
        Self(serde_urlencoded::from_bytes(body).unwrap_or_default())
    }

    /// The first value of `name`, trimmed (`""` when absent).
    pub fn text(&self, name: &str) -> &str {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map_or("", |(_, v)| v.trim())
    }

    /// Every non-empty value of `name`.
    pub fn all(&self, name: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(k, v)| k == name && !v.trim().is_empty())
            .map(|(_, v)| v.trim())
            .collect()
    }

    /// Every name and value, in order (values trimmed).
    pub fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v.trim()))
    }

    /// Whether `name` was sent (a ticked checkbox).
    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(k, _)| k == name)
    }

    /// `name` as an id; empty → `None`.
    pub fn optional_id(&self, name: &str) -> Result<Option<Uuid>, ConsoleError> {
        let raw = self.text(name);
        if raw.is_empty() {
            return Ok(None);
        }
        raw.parse()
            .map(Some)
            .map_err(|_| ConsoleError::stale_form())
    }

    /// `name` as a record version (the hidden `version` field).
    pub fn version(&self) -> Result<i32, ConsoleError> {
        self.text("version")
            .parse()
            .map_err(|_| ConsoleError::stale_form())
    }
}

impl<S: Send + Sync> FromRequest<S> for Fields {
    type Rejection = ConsoleError;

    async fn from_request(request: Request, _state: &S) -> Result<Self, ConsoleError> {
        if !is_form(request.headers()) {
            return Err(ConsoleError::stale_form());
        }
        // The same limit as the gate's, also when the token came in the
        // header and the gate did not read the body.
        let bytes = to_bytes(request.into_body(), MAX_FORM_BYTES)
            .await
            .map_err(|_| ConsoleError::new(StatusCode::PAYLOAD_TOO_LARGE, strings::EN.too_large))?;
        Ok(Self::parse(&bytes))
    }
}

fn is_form(headers: &HeaderMap) -> bool {
    header_str(headers, CONTENT_TYPE.as_str()).is_some_and(|v| {
        v.split(';').next().is_some_and(|m| {
            m.trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        })
    })
}

/// What went wrong, in plain words, with its status. The gate renders it
/// in the layout (or as an alert for htmx).
#[derive(Debug, Clone)]
pub struct ConsoleError {
    status: StatusCode,
    message: String,
}

/// Marks a response the gate should render as an error page.
#[derive(Debug, Clone)]
struct Failure(String);

impl ConsoleError {
    /// A failure with this status and message (plain words).
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// The form did not come back as rendered (a stale page or a bad id).
    pub fn stale_form() -> Self {
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            strings::EN.form_unreadable,
        )
    }

    /// The status code.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The message shown.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// This failure as a page outside the layout (routes outside the gate).
    pub(crate) fn into_bare(self) -> Response {
        bare_failure(&self)
    }
}

impl From<Error> for ConsoleError {
    fn from(err: Error) -> Self {
        let t = &strings::EN;
        match err.into_base() {
            Error::Unauthenticated => Self::new(StatusCode::UNAUTHORIZED, t.session_ended),
            Error::Forbidden(m) => Self::new(StatusCode::FORBIDDEN, sentence(&m)),
            Error::NotFound(_) => Self::new(StatusCode::NOT_FOUND, t.not_found),
            Error::Conflict(m) => Self::new(StatusCode::CONFLICT, sentence(&m)),
            Error::PreconditionFailed(_) | Error::PreconditionRequired(_) => {
                Self::new(StatusCode::PRECONDITION_FAILED, t.changed_meanwhile)
            }
            Error::Invalid(m) => Self::new(StatusCode::UNPROCESSABLE_ENTITY, sentence(&m)),
            Error::PayloadTooLarge(_) => Self::new(StatusCode::PAYLOAD_TOO_LARGE, t.too_large),
            Error::UnsupportedMediaType(_) | Error::MethodNotAllowed => {
                Self::new(StatusCode::UNPROCESSABLE_ENTITY, t.form_unreadable)
            }
            Error::Unavailable(_) => Self::new(StatusCode::SERVICE_UNAVAILABLE, t.busy),
            err @ (Error::Database(_) | Error::Internal(_) | Error::Reasoned { .. }) => {
                tracing::error!(error = %err, "console request failed");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, t.server_error)
            }
        }
    }
}

impl From<thuis_db::DbError> for ConsoleError {
    fn from(err: thuis_db::DbError) -> Self {
        Error::from(err).into()
    }
}

impl From<sqlx::Error> for ConsoleError {
    fn from(err: sqlx::Error) -> Self {
        Error::from(err).into()
    }
}

impl From<crate::ApiError> for ConsoleError {
    fn from(err: crate::ApiError) -> Self {
        err.0.into()
    }
}

impl IntoResponse for ConsoleError {
    fn into_response(self) -> Response {
        let mut response = self.status.into_response();
        response.extensions_mut().insert(Failure(self.message));
        response
    }
}

/// A console handler's result.
pub type ConsoleResult<T = Response> = Result<T, ConsoleError>;

/// A kernel message as a sentence: capital first letter, full stop.
fn sentence(message: &str) -> String {
    let mut chars = message.trim().chars();
    let mut out: String = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

#[derive(Clone)]
struct GateState {
    app: AppState,
    nav: Arc<Vec<NavEntry>>,
}

/// Lets only the signed-in admin through, checks origin and CSRF token on
/// state changes, hands handlers a [`Console`], and renders their
/// [`ConsoleError`]s.
async fn gate(State(gate): State<GateState>, request: Request, next: Next) -> Response {
    let state = &gate.app;
    let htmx = request.headers().contains_key(HX_REQUEST);
    let path = request
        .extensions()
        .get::<OriginalUri>()
        .and_then(|u| u.path_and_query().map(|p| p.as_str().to_owned()))
        .unwrap_or_else(|| BASE.to_owned());
    let unsafe_method = csrf::is_unsafe_method(request.method().as_str());

    let token = match credential(request.headers(), secure_cookies(state)) {
        Some(c) if c.source == CredentialSource::Cookie => c.token.to_owned(),
        _ => return signed_out(&path, htmx, unsafe_method),
    };
    let found = if is_background_refresh(request.method(), request.headers()) {
        session::authenticate_quietly(&state.db().system(), &token).await
    } else {
        session::authenticate(&state.db().system(), &token).await
    };
    let actor = match found {
        Ok(Some(actor)) => actor,
        Ok(None) => return signed_out(&path, htmx, unsafe_method),
        Err(err) => return bare_failure(&ConsoleError::from(err)),
    };
    if actor.is_agent() || !CredentialSource::Cookie.accepts(actor.session_kind()) {
        return signed_out(&path, htmx, unsafe_method);
    }
    let csrf_token = csrf::token_for(&token);
    if !actor.is_admin() {
        return layout::not_admin(&actor, &csrf_token);
    }

    let from_page = if unsafe_method {
        form_page(
            request.headers(),
            state.config().http.public_origin.as_str(),
        )
    } else {
        None
    };
    let request = if unsafe_method {
        match check_csrf(state, &token, request).await {
            Ok(request) => request,
            Err(err) => {
                tracing::info!("console form refused: stale page, wrong origin or token");
                return render_failure(None, htmx, &path, true, None, &err);
            }
        }
    } else {
        request
    };

    let cx = Console {
        db: state.db().scoped(actor.session_context()),
        actor: Arc::new(actor),
        csrf: csrf_token,
        path: path.clone(),
        htmx,
        now: state.clock().now(),
        nav: Arc::clone(&gate.nav),
    };
    let mut request = request;
    request.extensions_mut().insert(cx.clone());
    let response = next.run(request).await;
    match response.extensions().get::<Failure>() {
        Some(Failure(message)) => {
            let err = ConsoleError::new(response.status(), message.clone());
            render_failure(
                Some(&cx),
                htmx,
                &path,
                unsafe_method,
                from_page.as_deref(),
                &err,
            )
        }
        None => response,
    }
}

/// A self-refreshing region asking for its update (htmx sends the region's
/// id as `HX-Trigger`): not the person using the page.
fn is_background_refresh(method: &Method, headers: &HeaderMap) -> bool {
    method == Method::GET
        && headers.contains_key(HX_REQUEST)
        && header_str(headers, HX_TRIGGER.as_str()).is_some_and(|id| id.ends_with(LIVE_SUFFIX))
}

/// Origin (or Referer) must be ours and the token must match the session.
///
/// The token comes from the `X-CSRF-Token` header (htmx; the body is then
/// passed on unread, whatever its type and size) or, for a plain form,
/// from the `_csrf` field of an `application/x-www-form-urlencoded` body
/// (read here, at most [`MAX_FORM_BYTES`]). A multipart upload must send
/// the header.
async fn check_csrf(
    state: &AppState,
    token: &str,
    request: Request,
) -> Result<Request, ConsoleError> {
    let refused = || ConsoleError::new(StatusCode::FORBIDDEN, strings::EN.page_out_of_date);
    let headers = request.headers();
    if !csrf::same_origin(
        header_str(headers, ORIGIN.as_str()),
        header_str(headers, REFERER.as_str()),
        state.config().http.public_origin.as_str(),
    ) {
        return Err(refused());
    }
    if let Some(presented) = header_str(headers, csrf::HEADER) {
        return if csrf::verify(token, presented) {
            Ok(request)
        } else {
            Err(refused())
        };
    }
    if !is_form(headers) {
        return Err(refused());
    }
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, MAX_FORM_BYTES)
        .await
        .map_err(|_| ConsoleError::new(StatusCode::PAYLOAD_TOO_LARGE, strings::EN.too_large))?;
    let presented = Fields::parse(&bytes).text(csrf::FORM_FIELD).to_owned();
    if presented.is_empty() || !csrf::verify(token, &presented) {
        return Err(refused());
    }
    Ok(Request::from_parts(parts, Body::from(bytes)))
}

/// No (valid) web session: to the sign-in page, coming back here after.
fn signed_out(path: &str, htmx: bool, unsafe_method: bool) -> Response {
    let next = if unsafe_method { BASE } else { path };
    let query = serde_urlencoded::to_string([("next", next)]).unwrap_or_default();
    let to = format!("{BASE}/sign-in?{query}");
    if htmx {
        let mut response = StatusCode::NO_CONTENT.into_response();
        if let Ok(value) = HeaderValue::from_str(&to) {
            response.headers_mut().insert(HX_REDIRECT, value);
        }
        return response;
    }
    see_other(&to)
}

/// An error before there is a [`Console`] (the session lookup failed).
fn bare_failure(err: &ConsoleError) -> Response {
    let mut response =
        layout::bare_page(&strings::EN, strings::EN.error_title, err.message()).into_response();
    *response.status_mut() = err.status();
    response
}

/// A failure as a page in the layout, or (htmx) as an alert swapped into
/// the page's message area. `form` says whether a form was sent (POST and
/// friends) rather than a page asked for; `from_page` is the console page
/// it was sent from, when the browser said so.
fn render_failure(
    cx: Option<&Console>,
    htmx: bool,
    path: &str,
    form: bool,
    from_page: Option<&str>,
    err: &ConsoleError,
) -> Response {
    let mut response = if htmx {
        let mut response = layout::alert(err.message()).into_response();
        let headers = response.headers_mut();
        headers.insert(HX_RETARGET, HeaderValue::from_static("#flash"));
        headers.insert(HX_RESWAP, HeaderValue::from_static("innerHTML"));
        response
    } else if let Some(cx) = cx {
        // A page that does not exist (any more): back to its section, not
        // to itself.
        let gone = !form
            && matches!(
                err.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            );
        let back = if gone {
            layout::section_root(cx, path)
        } else {
            from_page.map_or_else(|| back_from(path), str::to_owned)
        };
        layout::failure_page(cx, err, back, gone).into_response()
    } else {
        layout::bare_page(&strings::EN, strings::EN.error_title, err.message()).into_response()
    };
    *response.status_mut() = err.status();
    response
}

/// The console page a form was sent from: its `Referer`, when that is one
/// of our console pages (without its query, so no `?done=` comes along).
/// Where "Go back" leads after the form failed; [`back_from`] guesses when
/// the browser sent no `Referer`.
fn form_page(headers: &HeaderMap, origin: &str) -> Option<String> {
    let referer = header_str(headers, REFERER.as_str())?;
    let path = referer.strip_prefix(origin.trim_end_matches('/'))?;
    let page = path.split(['?', '#']).next().unwrap_or("");
    (sign_in::next_path(Some(page)) == page).then(|| page.to_owned())
}

/// Where "Go back" leads from a failed form: the page the form was on.
fn back_from(path: &str) -> String {
    let mut page = path.split('?').next().unwrap_or(BASE);
    for suffix in [
        "/permissions",
        "/admin",
        "/deactivate",
        "/reactivate",
        "/link",
        "/delete",
        "/restore",
        "/remove",
        "/cancel",
        "/retry",
        "/test",
        "/sign-out",
    ] {
        if let Some(stripped) = page.strip_suffix(suffix)
            && stripped.starts_with(BASE)
        {
            page = stripped;
            break;
        }
    }
    for (marker, to) in [
        ("/invites/", "/admin/people"),
        ("/presets/", "/admin/presets"),
        ("/account/", "/admin/account"),
    ] {
        if page.starts_with(&format!("{BASE}{marker}")) {
            return to.to_owned();
        }
    }
    for marker in ["/devices/", "/members/", "/jobs/"] {
        if let Some(i) = page.find(marker) {
            return page[..i].to_owned();
        }
    }
    page.trim_end_matches("/members").to_owned()
}

/// The console's 404 (inside the gate, so only the admin sees it).
async fn not_found() -> ConsoleError {
    ConsoleError::from(Error::not_found("page"))
}

/// A console address asked for with a method it does not take (inside the
/// gate, so only the admin sees it): there is no such page.
async fn wrong_method() -> ConsoleError {
    ConsoleError::new(StatusCode::METHOD_NOT_ALLOWED, strings::EN.not_found)
}

/// The same for the routes outside the gate (sign-in, sign-out, assets).
async fn bare_wrong_method() -> Response {
    ConsoleError::new(StatusCode::METHOD_NOT_ALLOWED, strings::EN.not_found).into_bare()
}

/// Security headers on every response under `/admin` (and `/`).
async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    headers.insert(REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if !headers.contains_key(CACHE_CONTROL) {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Whether a request method changes state (for module handlers that take
/// several methods).
pub fn changes_state(method: &Method) -> bool {
    csrf::is_unsafe_method(method.as_str())
}

/// Every page of a paged kernel list (households are small; capped at
/// 2,000 rows). Module pages use it for their own paged lists too.
pub async fn all_pages<T, F, Fut>(mut fetch: F) -> Result<Vec<T>, Error>
where
    F: FnMut(thuis_kernel::PageQuery) -> Fut,
    Fut: Future<Output = Result<thuis_kernel::Page<T>, Error>>,
{
    let mut out = Vec::new();
    let mut after = None;
    for _ in 0..20 {
        let page = fetch(thuis_kernel::PageQuery {
            limit: Some(100),
            after,
        })
        .await?;
        out.extend(page.items);
        match page.next_after {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_become_sentences() {
        assert_eq!(
            sentence("the household needs at least one admin"),
            "The household needs at least one admin."
        );
        assert_eq!(sentence("Done!"), "Done!");
    }

    #[test]
    fn failures_go_back_to_their_page() {
        assert_eq!(back_from("/admin/people/1/permissions"), "/admin/people/1");
        assert_eq!(
            back_from("/admin/people/1/devices/2/sign-out"),
            "/admin/people/1"
        );
        assert_eq!(back_from("/admin/system/jobs/3/retry"), "/admin/system");
        assert_eq!(
            back_from("/admin/spaces/1/members/2/remove"),
            "/admin/spaces/1"
        );
        assert_eq!(back_from("/admin/spaces/1/members"), "/admin/spaces/1");
        assert_eq!(back_from("/admin/spaces/1/members/2"), "/admin/spaces/1");
        assert_eq!(back_from("/admin/people/new"), "/admin/people/new");
        assert_eq!(back_from("/admin/invites/1/cancel"), "/admin/people");
        assert_eq!(back_from("/admin/presets/1"), "/admin/presets");
        assert_eq!(
            back_from("/admin/account/devices/1/sign-out"),
            "/admin/account"
        );
        assert_eq!(back_from("/admin/printing/test"), "/admin/printing");
        assert_eq!(back_from("/admin"), "/admin");
    }

    #[test]
    fn failures_go_back_to_the_page_the_form_was_on() {
        let origin = "https://thuis.example";
        let with = |referer: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(REFERER, HeaderValue::from_str(referer).unwrap());
            form_page(&headers, origin)
        };
        assert_eq!(
            with("https://thuis.example/admin/returns/1?done=saved#label").as_deref(),
            Some("/admin/returns/1")
        );
        assert_eq!(
            with("https://thuis.example/admin").as_deref(),
            Some("/admin")
        );
        assert_eq!(with("https://evil.example/admin/returns/1"), None);
        assert_eq!(with("https://thuis.example/api/v1/me"), None);
        assert_eq!(with("https://thuis.example/admin/../api"), None);
        assert_eq!(with("https://thuis.example.evil/admin"), None);
        assert_eq!(form_page(&HeaderMap::new(), origin), None);
    }

    #[test]
    fn only_live_regions_are_background_refreshes() {
        let mut headers = HeaderMap::new();
        headers.insert(HX_REQUEST, HeaderValue::from_static("true"));
        headers.insert(HX_TRIGGER, HeaderValue::from_static("overview-live"));
        assert!(is_background_refresh(&Method::GET, &headers));
        assert!(!is_background_refresh(&Method::POST, &headers));
        headers.insert(HX_TRIGGER, HeaderValue::from_static("print-test"));
        assert!(!is_background_refresh(&Method::GET, &headers));
        headers.remove(HX_TRIGGER);
        assert!(!is_background_refresh(&Method::GET, &headers));
        let mut plain = HeaderMap::new();
        plain.insert(HX_TRIGGER, HeaderValue::from_static("overview-live"));
        assert!(!is_background_refresh(&Method::GET, &plain));
    }

    #[test]
    fn done_is_added_to_the_query() {
        assert_eq!(
            with_done("/admin/people", "saved"),
            "/admin/people?done=saved"
        );
        assert_eq!(
            with_done("/admin/spaces?tab=all", "saved"),
            "/admin/spaces?tab=all&done=saved"
        );
    }
}
