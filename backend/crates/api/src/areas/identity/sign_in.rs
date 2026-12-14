//! Sign-in: the browser routes at the root (`/auth/login`,
//! `/auth/callback`, `/invite/{code}`, `/auth/link/{code}`,
//! `POST /auth/logout`) and the JSON ones under `/api/v1/auth`
//! (`token`, `logout`, `csrf`).

use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, ORIGIN, PRAGMA, REFERER, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_kernel::Error;
use thuis_kernel::identity::flow::{
    self, AppCodeRequest, Callback, Client, FLOW_MINUTES, Failure, Finished,
};
use thuis_kernel::identity::token::{INVITE_PREFIX, LOGIN_LINK_PREFIX};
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
/// Prefix of the cookie that binds a newcomer's invite to the first browser
/// that opened it; the rest of the name is the invite's tag
/// ([`flow::invite_tag`]).
pub const INVITE_COOKIE_PREFIX: &str = "thuis_invite_";
/// On a local `http://` origin the invite cookie is only sent to invites.
const INVITE_COOKIE_PATH: &str = "/invite";

/// The binding cookie's name and path for the sign-in with this state tag.
fn binding_cookie(state_tag: &str, secure: bool) -> (String, &'static str) {
    host_cookie(
        &format!("{BINDING_COOKIE_PREFIX}{state_tag}"),
        BINDING_COOKIE_PATH,
        secure,
    )
}

/// The invite cookie's name and path for this invite code.
fn invite_cookie(code: &str, secure: bool) -> (String, &'static str) {
    host_cookie(
        &format!("{INVITE_COOKIE_PREFIX}{}", flow::invite_tag(code)),
        INVITE_COOKIE_PATH,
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

/// An invite being opened: its code and the browser's invite cookie.
struct Opening<'a> {
    code: &'a str,
    browser: Option<&'a str>,
}

async fn start(
    state: &AppState,
    caller: &Caller,
    q: &LoginQuery,
    invite: Option<Opening<'_>>,
) -> Response {
    let Ok(identity) = service(state) else {
        return pages::server_error(caller.lang);
    };
    if let Err(wait) = identity.rate_limit(&caller.key) {
        return pages::too_many(caller.lang, wait);
    }
    begin(state, &identity, caller, q, invite).await
}

/// [`start`] after the rate limit.
async fn begin(
    state: &AppState,
    identity: &Identity,
    caller: &Caller,
    q: &LoginQuery,
    invite: Option<Opening<'_>>,
) -> Response {
    let client = match client_for(identity, q) {
        Ok(client) => client,
        Err(failure) => return pages::failure(caller.lang, failure),
    };
    let secure = identity.secure_cookies();
    match identity
        .start_sign_in(
            &state.db().system(),
            client,
            invite.as_ref().map(|i| i.code),
            invite.as_ref().and_then(|i| i.browser),
        )
        .await
    {
        Ok(started) => {
            let (name, path) = binding_cookie(&started.state_tag, secure);
            let mut cookies = vec![set_cookie(
                &name,
                started.browser_binding.expose(),
                path,
                i64::from(FLOW_MINUTES) * 60,
                secure,
            )];
            if let (Some(bound), Some(invite)) = (&started.invite_browser, &invite) {
                let (name, path) = invite_cookie(invite.code, secure);
                cookies.push(set_cookie(
                    &name,
                    bound.value.expose(),
                    path,
                    bound.max_age_seconds,
                    secure,
                ));
            }
            pages::redirect(&started.location, &cookies)
        }
        Err(failure) => pages::failure(caller.lang, failure),
    }
}

/// Start signing in with Pocket ID.
///
/// The web console lands here (optionally with `return_to`); the iPhone app
/// opens it in ASWebAuthenticationSession with `client=app`, its redirect
/// URI and a PKCE challenge. Answers with a redirect to Pocket ID and a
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
    start(&state, &caller, &q, None).await
}

/// Open an invite (the URL in its QR code).
///
/// Checks the invite and starts the sign-in carrying it; the invite is used
/// up when that sign-in finishes. With Pocket ID's admin API configured, a
/// newcomer's Pocket ID account is made and they go to its one-time code
/// page, then add a passkey. That code goes to one browser only: the first
/// browser to get one keeps a cookie for the invite, and it works again
/// only in that browser (409 elsewhere). So in a browser such an invite
/// first shows a page with one Continue button (`POST` to the same URL): a
/// link preview, which only GETs, makes no account and takes nothing. The
/// app (`client=app`, the same parameters as `/auth/login`) skips the page.
#[utoipa::path(get, path = "/invite/{code}", tag = tags::IDENTITY,
    operation_id = "identity_invite_open",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(("code" = String, Path, description = "The invite code"), LoginQuery),
    responses(
        (status = 200, description = "A newcomer's invite with Pocket ID's admin API on: the Continue page", content_type = "text/html"),
        (status = 303, description = "To Pocket ID"),
        (status = 409, description = "A newcomer's invite that another browser opened first (HTML page)", content_type = "text/html"),
        (status = 410, description = "The invite is unknown, used, revoked or expired (HTML page)", content_type = "text/html"),
        (status = 429, description = "Too many attempts from this address (HTML page)", content_type = "text/html"),
        (status = 503, description = "Sign-in is not available (HTML page)", content_type = "text/html"),
    ))]
pub async fn open_invite(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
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
        return pages::failure(caller.lang, Failure::InviteInvalid);
    }
    if q.client.as_deref() != Some("app") {
        match identity
            .invite_mints_code(&state.db().system(), &code)
            .await
        {
            Ok(true) => return pages::invite_confirm(caller.lang),
            Ok(false) => {}
            Err(failure) => return pages::failure(caller.lang, failure),
        }
    }
    let opening = opening(&headers, &code, identity.secure_cookies());
    begin(&state, &identity, &caller, &q, Some(opening)).await
}

/// The Continue button of an invite's page: makes the newcomer's Pocket ID
/// account and one-time code for this browser, as `GET` does for the app.
/// The post must come from the invite's own page (`Origin`).
#[utoipa::path(post, path = "/invite/{code}", tag = tags::IDENTITY,
    operation_id = "identity_invite_confirm",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(("code" = String, Path, description = "The invite code"), LoginQuery),
    responses(
        (status = 303, description = "To Pocket ID's one-time code page, with the invite's cookie"),
        (status = 403, description = "Not posted from the invite's page (HTML page)", content_type = "text/html"),
        (status = 409, description = "Another browser opened this invite first (HTML page)", content_type = "text/html"),
        (status = 410, description = "The invite is unknown, used, revoked or expired (HTML page)", content_type = "text/html"),
        (status = 429, description = "Too many attempts from this address (HTML page)", content_type = "text/html"),
        (status = 503, description = "Sign-in is not available (HTML page)", content_type = "text/html"),
    ))]
pub async fn confirm_invite(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    axum::extract::Path(code): axum::extract::Path<String>,
    Query(q): Query<LoginQuery>,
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
    if !plausible_code(&code, INVITE_PREFIX) {
        return pages::failure(caller.lang, Failure::InviteInvalid);
    }
    let opening = opening(&headers, &code, identity.secure_cookies());
    begin(&state, &identity, &caller, &q, Some(opening)).await
}

fn opening<'a>(headers: &'a HeaderMap, code: &'a str, secure: bool) -> Opening<'a> {
    let (name, _) = invite_cookie(code, secure);
    Opening {
        code,
        browser: cookie(headers, &name),
    }
}

/// Finish signing in (Pocket ID sends the browser here).
///
/// Web: sets the session cookie and goes to the page asked for (or
/// to Pocket ID's passkey page for a newcomer). App: redirects to the
/// app's redirect URI with a one-time `code` (60 seconds) and its `state`,
/// or with `error=<code>`: `invite_invalid`, `not_invited`,
/// `account_disabled`, `account_in_use`, `wrong_account`, `access_denied`,
/// `expired`, `sign_in_failed`, `temporarily_unavailable`.
#[utoipa::path(get, path = "/auth/callback", tag = tags::IDENTITY,
    operation_id = "identity_auth_callback",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(CallbackQuery),
    responses(
        (status = 303, description = "Signed in (web: with the session cookie), or back to the app"),
        (status = 400, description = "Expired, cancelled or failed (HTML page)", content_type = "text/html"),
        (status = 403, description = "Not invited or switched off (HTML page)", content_type = "text/html"),
        (status = 410, description = "The invite no longer works (HTML page)", content_type = "text/html"),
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
/// for its person and goes to `/`. The post must come from the link's own
/// page (`Origin`).
#[utoipa::path(post, path = "/auth/link/{code}", tag = tags::IDENTITY,
    operation_id = "identity_login_link_use",
    extensions(("x-thuis-audience" = json!("browser"))),
    params(("code" = String, Path, description = "The login-link code")),
    responses(
        (status = 303, description = "Signed in: to the console, with the session cookie"),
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
        Ok(Some(session)) => pages::redirect(
            redirect::DEFAULT_RETURN_TO,
            &[session_cookie(
                session.token.expose(),
                identity.secure_cookies(),
            )],
        ),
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
    /// Set for a newcomer who still has to add a passkey: open it in
    /// ASWebAuthenticationSession.
    pub passkey_setup_url: Option<String>,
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

/// Swap the app's one-time code for an app session.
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
    let mut response = Json(TokenResponse {
        token: signed_in.session.token.expose().to_owned(),
        token_type: "Bearer".to_owned(),
        session_id: signed_in.session.id,
        expires_at: signed_in.session.expires_at,
        user: TokenUser {
            id: signed_in.user_id,
            display_name: signed_in.display_name,
            is_admin: signed_in.is_admin,
        },
        passkey_setup_url: signed_in.passkey_setup_url,
    })
    .into_response();
    no_store(response.headers_mut());
    Ok(response)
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
