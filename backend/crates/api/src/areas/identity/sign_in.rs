//! Getting in: the browser routes at the root (`/invite/{code}`,
//! `/sign-in/{code}`, `/auth/link/{code}`, `/auth/login`, `/auth/callback`,
//! `POST /auth/logout`) and the JSON ones under `/api/v1/auth` (`invite`,
//! `token`, `logout`, `csrf`).

use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, ORIGIN, PRAGMA, REFERER, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_kernel::Error;
use thuis_kernel::identity::flow::{
    self, AppCodeRequest, AppSignIn, Callback, Client, FLOW_MINUTES, Failure, Finished, JoinRequest,
};
use thuis_kernel::identity::token::{BROWSER_SIGN_IN_PREFIX, INVITE_PREFIX, LOGIN_LINK_PREFIX};
use thuis_kernel::identity::{Identity, csrf, invites, redirect, session};
use utoipa::ToSchema;
use uuid::Uuid;

use super::pages;
use super::{Caller, service};
use crate::extract::{
    Auth, CredentialSource, CsrfForm, Db, Json, Query, Transport, clear_session_cookie, cookie,
    credential, host_cookie, secure_cookies, session_cookie, set_cookie,
};
use crate::openapi::tags;
use crate::{ApiResult, AppState, Problem};

/// Prefix of the cookie that ties a sign-in's callback to the browser that
/// started it; the rest of the name is the sign-in's state tag. On a secure
/// origin the name also starts with `__Host-` (and the cookie has
/// `Path=/`), see [`host_cookie`].
pub const BINDING_COOKIE_PREFIX: &str = "thuis_auth_";
/// On a local `http://` origin the binding cookie is only sent to the
/// callback.
const BINDING_COOKIE_PATH: &str = "/auth/callback";
/// The binding cookie's name and path for the sign-in with this state tag.
fn binding_cookie(state_tag: &str, secure: bool) -> (String, &'static str) {
    host_cookie(
        &format!("{BINDING_COOKIE_PREFIX}{state_tag}"),
        BINDING_COOKIE_PATH,
        secure,
    )
}

/// `GET /auth/login` and `GET /invite/{code}`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LoginQuery {
    /// `app` for the iPhone app (ASWebAuthenticationSession); leave out for
    /// the web console.
    pub client: Option<String>,
    /// Web: the local path to go to afterwards (default `/`).
    pub return_to: Option<String>,
    /// App: an allowed redirect URI (`thuis://auth/callback`).
    pub redirect_uri: Option<String>,
    /// App: PKCE S256 challenge of the app's verifier.
    pub code_challenge: Option<String>,
    /// App: `S256` (the only method).
    pub code_challenge_method: Option<String>,
    /// App: echoed back on the redirect.
    pub state: Option<String>,
}

/// `GET /auth/callback` (from Pocket ID).
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CallbackQuery {
    /// Authorization code.
    pub code: Option<String>,
    /// The sign-in's state.
    pub state: Option<String>,
    /// Set when the person cancelled or Pocket ID refused.
    pub error: Option<String>,
    /// The issuer (RFC 9207), checked when present.
    pub iss: Option<String>,
}

fn client_for(identity: &Identity, q: &LoginQuery) -> Result<Client, Failure> {
    match q.client.as_deref() {
        Some("app") => identity.app_client(
            q.redirect_uri.as_deref(),
            q.code_challenge.as_deref(),
            q.code_challenge_method.as_deref(),
            q.state.as_deref(),
        ),
        None | Some("web") => Ok(Client::Web {
            return_to: redirect::return_to_or_default(q.return_to.as_deref()),
        }),
        Some(_) => Err(Failure::BadRequest),
    }
}

/// Start signing in with Pocket ID.
///
/// The web console lands here (optionally with `return_to`); app builds up
/// to 20 open it in ASWebAuthenticationSession with `client=app`, their
/// redirect URI and a PKCE challenge. Answers with a redirect to Pocket ID and a
/// short-lived cookie that ties the callback to this browser.
#[utoipa::path(get, path = "/auth/login", tag = tags::IDENTITY,
    operation_id = "identity_auth_login",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(LoginQuery),
    responses(
        (status = 303, description = "To Pocket ID"),
        (status = 400, description = "Unusable app parameters (HTML page)", content_type = "text/html"),
        (status = 429, description = "Too many attempts from this address (HTML page)", content_type = "text/html"),
        (status = 503, description = "Sign-in is not set up or Pocket ID is unreachable (HTML page)", content_type = "text/html"),
    ))]
pub async fn login(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<LoginQuery>,
) -> Response {
    let Ok(identity) = service(&state) else {
        return pages::server_error(caller.lang);
    };
    if let Err(wait) = identity.rate_limit(&caller.key) {
        return pages::too_many(caller.lang, wait);
    }
    let client = match client_for(&identity, &q) {
        Ok(client) => client,
        Err(failure) => return pages::failure(caller.lang, failure),
    };
    let secure = identity.secure_cookies();
    match identity.start_sign_in(&state.db().system(), client).await {
        Ok(started) => {
            let (name, path) = binding_cookie(&started.state_tag, secure);
            let cookie = set_cookie(
                &name,
                started.browser_binding.expose(),
                path,
                i64::from(FLOW_MINUTES) * 60,
                secure,
            );
            pages::redirect(&started.location, &[cookie])
        }
        Err(failure) => pages::failure(caller.lang, failure),
    }
}

/// Open an invite (the URL in its QR code).
///
/// A browser (the iPhone's camera opens one) gets a page with one "Open in
/// Thuis" button, `thuis://invite/<code>`: the app uses the invite with
/// `POST /api/v1/auth/invite`. The page itself uses nothing up.
///
/// App builds up to 20 open this URL themselves, in a web sheet with
/// `client=app` and the parameters of `/auth/login`: the invite is used
/// right here and the answer goes to the app's redirect URI with a one-time
/// `code` for `POST /api/v1/auth/token`, or `error=invite_invalid`.
#[utoipa::path(get, path = "/invite/{code}", tag = tags::IDENTITY,
    operation_id = "identity_invite_open",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(("code" = String, Path, description = "The invite code"), LoginQuery),
    responses(
        (status = 200, description = "The page that opens the app", content_type = "text/html"),
        (status = 303, description = "`client=app`: back to the app"),
        (status = 400, description = "Unusable app parameters (HTML page)", content_type = "text/html"),
        (status = 410, description = "The invite is unknown, used, revoked or expired (HTML page)", content_type = "text/html"),
        (status = 429, description = "Too many attempts from this address (HTML page)", content_type = "text/html"),
        (status = 503, description = "The database is unreachable (HTML page)", content_type = "text/html"),
    ))]
pub async fn open_invite(
    State(state): State<AppState>,
    caller: Caller,
    axum::extract::Path(code): axum::extract::Path<String>,
    Query(q): Query<LoginQuery>,
) -> Response {
    let Ok(identity) = service(&state) else {
        return pages::server_error(caller.lang);
    };
    // Also for implausible codes: guessing is what it stops.
    if let Err(wait) = identity.rate_limit(&caller.key) {
        return pages::too_many(caller.lang, wait);
    }
    if !plausible_code(&code, INVITE_PREFIX) {
        return pages::failure_here(caller.lang, Failure::InviteInvalid);
    }
    let db = state.db().system();
    if q.client.as_deref() == Some("app") {
        let joined = match client_for(&identity, &q) {
            Ok(client) => identity.join_by_redirect(&db, &client, &code).await,
            Err(failure) => Err(failure),
        };
        return match joined {
            Ok(location) => pages::redirect(&location, &[]),
            Err(failure) => pages::failure_here(caller.lang, failure),
        };
    }
    let open = async {
        let mut tx = db.begin().await?;
        let open = invites::code_is_open(&mut tx, &code).await?;
        tx.commit().await?;
        Ok::<_, Error>(open)
    }
    .await;
    match open {
        Ok(true) => pages::open_invite(caller.lang, &code),
        Ok(false) => pages::failure_here(caller.lang, Failure::InviteInvalid),
        Err(err) => {
            tracing::error!(error = %err, "could not check an invite");
            pages::failure_here(caller.lang, Failure::Unavailable)
        }
    }
}

/// Open the console's sign-in QR code in a browser (the iPhone's camera
/// does): a page with one "Open in Thuis" button, `thuis://sign-in/<code>`.
/// The admin approves in the app; this page knows nothing about the code.
#[utoipa::path(get, path = "/sign-in/{code}", tag = tags::IDENTITY,
    operation_id = "identity_browser_sign_in_open",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(("code" = String, Path, description = "The code in the console's QR code")),
    responses(
        (status = 200, description = "The page that opens the app", content_type = "text/html"),
        (status = 410, description = "Not one of our codes (HTML page)", content_type = "text/html"),
    ))]
pub async fn open_browser_sign_in(
    caller: Caller,
    axum::extract::Path(code): axum::extract::Path<String>,
) -> Response {
    if plausible_code(&code, BROWSER_SIGN_IN_PREFIX) {
        pages::open_browser_sign_in(caller.lang, &code)
    } else {
        pages::browser_sign_in_invalid(caller.lang)
    }
}

/// Finish signing in (Pocket ID sends the browser here).
///
/// Web: sets the session cookie and goes to the page asked for. App:
/// redirects to the app's redirect URI with a one-time `code` (60 seconds)
/// and its `state`, or with `error=<code>`: `not_invited`,
/// `account_disabled`, `access_denied`, `expired`, `sign_in_failed`,
/// `temporarily_unavailable`.
#[utoipa::path(get, path = "/auth/callback", tag = tags::IDENTITY,
    operation_id = "identity_auth_callback",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(CallbackQuery),
    responses(
        (status = 303, description = "Signed in (web: with the session cookie), or back to the app"),
        (status = 400, description = "Expired, cancelled or failed (HTML page)", content_type = "text/html"),
        (status = 403, description = "Not invited or switched off (HTML page)", content_type = "text/html"),
        (status = 429, description = "Too many attempts from this address (HTML page)", content_type = "text/html"),
    ))]
pub async fn callback(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let Ok(identity) = service(&state) else {
        return pages::server_error(caller.lang);
    };
    if let Err(wait) = identity.rate_limit(&caller.key) {
        return pages::too_many(caller.lang, wait);
    }
    let secure = identity.secure_cookies();
    let binding_cookie = q
        .state
        .as_deref()
        .map(|s| binding_cookie(&flow::state_tag(s), secure));
    let binding = binding_cookie
        .as_ref()
        .and_then(|(name, _)| cookie(&headers, name));
    let clear_binding = binding_cookie
        .as_ref()
        .map(|(name, path)| set_cookie(name, "", path, 0, secure));
    let callback = Callback {
        state: q.state.as_deref(),
        code: q.code.as_deref(),
        error: q.error.as_deref(),
        iss: q.iss.as_deref(),
    };
    let mut cookies: Vec<HeaderValue> = clear_binding.into_iter().collect();
    match identity
        .finish_sign_in(&state.db().system(), &callback, binding)
        .await
    {
        Ok(Finished::Web { session, location }) => {
            cookies.push(session_cookie(session.token.expose(), secure));
            pages::redirect(&location, &cookies)
        }
        Ok(Finished::App { location }) => pages::redirect(&location, &cookies),
        Err(failure) => {
            let mut response = pages::failure(caller.lang, failure);
            for c in cookies {
                response.headers_mut().append(SET_COOKIE, c);
            }
            response
        }
    }
}

/// A break-glass login link (`thuis admin login-link`): a page with one
/// "Sign in" button. Opening the link does not use it up (link previews).
#[utoipa::path(get, path = "/auth/link/{code}", tag = tags::IDENTITY,
    operation_id = "identity_login_link_show",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(("code" = String, Path, description = "The login-link code")),
    responses(
        (status = 200, description = "The confirmation page", content_type = "text/html"),
        (status = 410, description = "The link is unknown, used or expired (HTML page)", content_type = "text/html"),
        (status = 429, description = "Too many attempts from this address (HTML page)", content_type = "text/html"),
    ))]
pub async fn show_login_link(
    State(state): State<AppState>,
    caller: Caller,
    axum::extract::Path(code): axum::extract::Path<String>,
) -> Response {
    let Ok(identity) = service(&state) else {
        return pages::server_error(caller.lang);
    };
    if let Err(wait) = identity.rate_limit(&caller.key) {
        return pages::too_many(caller.lang, wait);
    }
    if !plausible_code(&code, LOGIN_LINK_PREFIX) {
        return pages::link_invalid(caller.lang);
    }
    let open = async {
        let mut tx = state.db().system().begin().await?;
        let open = invites::login_link_is_open(&mut tx, &code).await?;
        tx.commit().await?;
        Ok::<_, Error>(open)
    }
    .await;
    match open {
        Ok(true) => pages::link_confirm(caller.lang),
        Ok(false) => pages::link_invalid(caller.lang),
        Err(err) => {
            tracing::error!(error = %err, "could not check a login link");
            pages::server_error(caller.lang)
        }
    }
}

/// Use a login link: opens a web session (12 hours idle, 7 days at most)
/// for its person. The post must come from the link's own page (`Origin`).
/// The answer is a page that goes on to `/` by itself, not a redirect: a
/// redirect after a form may only stay on our own origin (the page's
/// `form-action`), and the console can sit behind another sign-in
/// (Cloudflare Access) that redirects away first.
#[utoipa::path(post, path = "/auth/link/{code}", tag = tags::IDENTITY,
    operation_id = "identity_login_link_use",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(("code" = String, Path, description = "The login-link code")),
    responses(
        (status = 200, description = "Signed in, with the session cookie: a page that goes on to the console", content_type = "text/html"),
        (status = 403, description = "Not posted from the link's page (HTML page)", content_type = "text/html"),
        (status = 410, description = "The link is unknown, used or expired (HTML page)", content_type = "text/html"),
        (status = 429, description = "Too many attempts from this address (HTML page)", content_type = "text/html"),
    ))]
pub async fn use_login_link(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    axum::extract::Path(code): axum::extract::Path<String>,
) -> Response {
    let Ok(identity) = service(&state) else {
        return pages::server_error(caller.lang);
    };
    if let Err(wait) = identity.rate_limit(&caller.key) {
        return pages::too_many(caller.lang, wait);
    }
    let from_us = csrf::same_origin(
        headers.get(ORIGIN).and_then(|v| v.to_str().ok()),
        headers.get(REFERER).and_then(|v| v.to_str().ok()),
        identity.origin(),
    );
    if !from_us {
        return pages::blocked(caller.lang);
    }
    if !plausible_code(&code, LOGIN_LINK_PREFIX) {
        return pages::link_invalid(caller.lang);
    }
    let redeemed = async {
        let mut tx = state.db().system().begin().await?;
        let created = invites::redeem_login_link(&mut tx, &code).await?;
        tx.commit().await?;
        Ok::<_, Error>(created)
    }
    .await;
    match redeemed {
        Ok(Some(session)) => {
            let mut response = pages::link_used(caller.lang, redirect::DEFAULT_RETURN_TO);
            response.headers_mut().append(
                SET_COOKIE,
                session_cookie(session.token.expose(), identity.secure_cookies()),
            );
            response
        }
        Ok(None) => pages::link_invalid(caller.lang),
        Err(err) => {
            tracing::error!(error = %err, "could not use a login link");
            pages::server_error(caller.lang)
        }
    }
}

/// The browser sign-out form: `_csrf` and nothing else.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SignOutForm {
    /// The CSRF token (`GET /api/v1/auth/csrf`).
    #[serde(rename = "_csrf")]
    #[allow(dead_code)] // checked by `CsrfForm`; here for the OpenAPI schema
    pub csrf: Option<String>,
}

/// Sign out from a plain HTML form (the console without JavaScript): ends
/// this session, removes the cookie and goes to `/`.
#[utoipa::path(post, path = "/auth/logout", tag = tags::IDENTITY,
    operation_id = "identity_auth_logout_form",
    extensions(("x-thuis-audience" = json!("console"))),
    security(("session_cookie" = [])),
    request_body(content = SignOutForm, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 303, description = "Signed out: to `/`"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Missing or wrong `_csrf`, or posted from another site", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn logout_form(
    State(state): State<AppState>,
    form: CsrfForm<SignOutForm>,
) -> ApiResult<Response> {
    let identity = service(&state)?;
    let mut tx = form.db.begin().await?;
    session::revoke(&mut tx, form.actor.user_id(), form.actor.session_id()).await?;
    tx.commit().await?;
    Ok(pages::redirect(
        redirect::DEFAULT_RETURN_TO,
        &[clear_session_cookie(identity.secure_cookies())],
    ))
}

/// `POST /api/v1/auth/token`.
#[derive(Debug, Deserialize, ToSchema)]
pub struct TokenRequest {
    /// The one-time code from the redirect.
    pub code: String,
    /// The PKCE verifier whose challenge the app sent to `/auth/login`.
    pub code_verifier: String,
    /// Shown in the session list: "Sam's iPhone" (at most 80 characters).
    pub device_name: Option<String>,
    /// `ios`, `ipados` (at most 40 characters).
    pub platform: Option<String>,
}

/// A new app session.
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenResponse {
    /// The bearer token. Keep it in the Keychain; it is shown once.
    pub token: String,
    /// Always `Bearer`.
    pub token_type: String,
    /// The session (for "sign out this device").
    pub session_id: Uuid,
    /// When it ends unless used again (it slides: 90 days after last use).
    pub expires_at: Option<DateTime<Utc>>,
    /// Who signed in.
    pub user: TokenUser,
}

impl TokenResponse {
    /// `200`, never cached.
    fn respond(signed_in: AppSignIn) -> Response {
        let mut response = Json(Self {
            token: signed_in.session.token.expose().to_owned(),
            token_type: "Bearer".to_owned(),
            session_id: signed_in.session.id,
            expires_at: signed_in.session.expires_at,
            user: TokenUser {
                id: signed_in.user_id,
                display_name: signed_in.display_name,
                is_admin: signed_in.is_admin,
            },
        })
        .into_response();
        no_store(response.headers_mut());
        response
    }
}

/// Who signed in.
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenUser {
    /// User id.
    pub id: Uuid,
    /// Display name.
    pub display_name: String,
    /// The household admin.
    pub is_admin: bool,
}

/// `POST /api/v1/auth/invite`.
#[derive(Debug, Deserialize, ToSchema)]
pub struct JoinWithInvite {
    /// The last part of the scanned `https://<origin>/invite/<code>`.
    pub code: String,
    /// Shown in the session list: "Sam's iPhone" (at most 80 characters).
    pub device_name: Option<String>,
    /// `ios`, `ipados` (at most 40 characters).
    pub platform: Option<String>,
}

/// Join with an invite: signs this phone in as the invite's person.
///
/// This is all a newcomer needs, and how anyone gets a new or signed-out
/// phone back in. The invite is used up; a 404 (`identity.invite_invalid`)
/// means it is unknown, used, revoked or expired: ask for a new one.
#[utoipa::path(post, path = "/auth/invite", tag = tags::IDENTITY,
    operation_id = "identity_auth_invite",
    request_body = JoinWithInvite,
    responses(
        (status = 200, description = "Signed in", body = TokenResponse),
        (status = 404, description = "The invite does not work (any more)", body = Problem, content_type = "application/problem+json"),
        (status = 429, description = "Too many attempts from this address", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn join(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<JoinWithInvite>,
) -> ApiResult<Response> {
    let identity = service(&state)?;
    if let Err(wait) = identity.rate_limit(&caller.key) {
        return Ok(super::too_many_problem(wait));
    }
    let joined = if plausible_code(&body.code, INVITE_PREFIX) {
        let request = JoinRequest {
            code: &body.code,
            device_name: body.device_name.as_deref(),
            platform: body.platform.as_deref(),
        };
        identity.join(&state.db().system(), &request).await?
    } else {
        None
    };
    let signed_in =
        joined.ok_or_else(|| Error::not_found("open invite").reason("identity.invite_invalid"))?;
    Ok(TokenResponse::respond(signed_in))
}

/// Swap the app's one-time code for an app session (app builds up to 20).
///
/// The code (from the redirect to the app, 60 seconds, one use) is used up
/// by the first attempt, right or wrong. Answers 401 for an unknown, used
/// or expired code or a verifier that does not match.
#[utoipa::path(post, path = "/auth/token", tag = tags::IDENTITY,
    operation_id = "identity_auth_token",
    request_body = TokenRequest,
    responses(
        (status = 200, description = "Signed in", body = TokenResponse),
        (status = 401, description = "Unknown, used or expired code, or wrong verifier", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "The account is switched off", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Malformed verifier", body = Problem, content_type = "application/problem+json"),
        (status = 429, description = "Too many attempts from this address", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn token(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<TokenRequest>,
) -> ApiResult<Response> {
    let identity = service(&state)?;
    if let Err(wait) = identity.rate_limit(&caller.key) {
        return Ok(super::too_many_problem(wait));
    }
    let signed_in = identity
        .redeem_app_code(
            &state.db().system(),
            &AppCodeRequest {
                code: &body.code,
                code_verifier: &body.code_verifier,
                device_name: body.device_name.as_deref(),
                platform: body.platform.as_deref(),
            },
        )
        .await?;
    Ok(TokenResponse::respond(signed_in))
}

/// Sign out: ends the session this request came with (and removes the
/// cookie for the web console).
#[utoipa::path(post, path = "/auth/logout", tag = tags::IDENTITY,
    operation_id = "identity_auth_logout",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 204, description = "Signed out"),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Cookie request without the CSRF token, or an agent credential", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn logout(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Transport(transport): Transport,
    Db(db): Db,
) -> ApiResult<Response> {
    let mut tx = db.begin().await?;
    session::revoke(&mut tx, actor.user_id(), actor.session_id()).await?;
    tx.commit().await?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    if transport == CredentialSource::Cookie {
        let secure = service(&state)?.secure_cookies();
        response
            .headers_mut()
            .insert(SET_COOKIE, clear_session_cookie(secure));
    }
    Ok(response)
}

/// The CSRF token of this session.
#[derive(Debug, Serialize, ToSchema)]
pub struct CsrfResponse {
    /// Send it as `X-CSRF-Token` on every POST, PUT, PATCH and DELETE made
    /// with the session cookie (or as the `_csrf` field of a plain form).
    pub csrf_token: String,
}

/// The CSRF token for the web console's session. Bearer clients do not
/// need one (they get one anyway).
#[utoipa::path(get, path = "/auth/csrf", tag = tags::IDENTITY,
    operation_id = "identity_auth_csrf",
    extensions(("x-thuis-audience" = json!("console"))),
    security(("session_cookie" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "The token", body = CsrfResponse),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn csrf_token(
    State(state): State<AppState>,
    Auth(_actor): Auth,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let presented = credential(&headers, secure_cookies(&state)).ok_or(Error::Unauthenticated)?;
    let mut response = Json(CsrfResponse {
        csrf_token: csrf::token_for(presented.token),
    })
    .into_response();
    no_store(response.headers_mut());
    Ok(response)
}

fn no_store(headers: &mut HeaderMap) {
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
}

/// Whether `code` looks like one of ours (prefix, length, characters), so
/// garbage never reaches the database.
fn plausible_code(code: &str, prefix: &str) -> bool {
    code.strip_prefix(prefix).is_some_and(|rest| {
        (20..=100).contains(&rest.len())
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_must_look_like_ours() {
        assert!(plausible_code(
            "thuis_i_abcdefghijklmnopqrstuvwxyz0123456789-_AB",
            INVITE_PREFIX
        ));
        assert!(!plausible_code("thuis_i_short", INVITE_PREFIX));
        assert!(!plausible_code(
            "thuis_l_abcdefghijklmnopqrstuvwxyz0123456789",
            INVITE_PREFIX
        ));
        assert!(!plausible_code(
            "thuis_i_abcdefghijklmnopqrstuvwxyz01234567%2e",
            INVITE_PREFIX
        ));
    }
}
