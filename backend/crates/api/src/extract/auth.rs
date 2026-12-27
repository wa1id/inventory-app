//! The signed-in person, from `Authorization: Bearer <token>` (the apps, the
//! print agent, thuis-backup) or the session cookie (the web console):
//! `__Host-thuis_session`, or `thuis_session` on a local `http://` origin.
//!
//! * Each transport carries its own session kinds: the cookie only `web`
//!   sessions, Bearer only `app` and `agent` sessions. A token presented the
//!   other way is a 401, so an app token that ends up in a browser cookie jar
//!   does not work there.
//! * [`Auth`] (and so [`Db`](crate::Db)) accepts people: `app` and `web`
//!   sessions. An `agent` session gets 403 there; agent routes (printing,
//!   backup-status ingest) take [`AgentAuth`] instead, and an agent actor is
//!   never admin and holds only its scopes.
//! * **CSRF** (cookie sessions only): an unsafe request (POST, PUT, PATCH,
//!   DELETE, ...) authenticated by the cookie must come from
//!   `THUIS_PUBLIC_ORIGIN` (`Origin`, else `Referer`) and carry the session's
//!   CSRF token in `X-CSRF-Token`; otherwise [`Auth`] and [`Db`](crate::Db)
//!   answer 403 (`forbidden`). The console gets the token from
//!   `GET /api/v1/auth/csrf`. A plain HTML form (no JavaScript) posts the
//!   token as the `_csrf` field, and its handler takes [`CsrfForm`] instead
//!   of `Auth` + `Form`. Bearer requests are exempt.
//! * The resolved actor is cached in the request extensions under a private
//!   type, so nothing outside this module (a module's middleware, say) can
//!   make a request look signed in.
//!
//! **Owner: identity workstream.**

use std::borrow::Cow;
use std::ops::Deref;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, ORIGIN, REFERER};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue};
use serde::de::DeserializeOwned;
use thuis_kernel::db::ScopedDb;
use thuis_kernel::identity::{csrf, session};
use thuis_kernel::{Actor, Error, SessionKind};

use crate::{ApiError, AppState};

/// Name of the web console's session cookie on an `https://` origin. The
/// `__Host-` prefix makes browsers accept it only when this very host set
/// it (`Secure`, `Path=/`, no `Domain`), so a sibling subdomain cannot plant
/// one ("cookie tossing", a login CSRF).
pub const SESSION_COOKIE: &str = "__Host-thuis_session";

/// The session cookie's name on a local `http://` origin (development),
/// where browsers refuse `__Host-` cookies.
pub const LOCAL_SESSION_COOKIE: &str = "thuis_session";

/// The prefix of every sign-in cookie on an `https://` origin.
pub const HOST_COOKIE_PREFIX: &str = "__Host-";

/// How long the browser keeps the session cookie: the web session's
/// absolute limit (7 days). The server ends it sooner after 12 idle hours.
pub const SESSION_COOKIE_MAX_AGE_SECONDS: i64 = 7 * 24 * 60 * 60;

/// How a credential was presented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    /// `Authorization: Bearer <token>`.
    Bearer,
    /// The session cookie ([`SESSION_COOKIE`]).
    Cookie,
}

impl CredentialSource {
    /// Whether sessions of `kind` may be presented this way: the cookie
    /// carries only `web` sessions, Bearer only `app` and `agent` sessions.
    pub fn accepts(self, kind: SessionKind) -> bool {
        matches!(
            (self, kind),
            (Self::Cookie, SessionKind::Web)
                | (Self::Bearer, SessionKind::App | SessionKind::Agent)
        )
    }
}

/// A presented credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Credential<'a> {
    /// The token (bearer value or cookie value).
    pub token: &'a str,
    /// Where it came from.
    pub source: CredentialSource,
}

/// The resolved actor, cached per request. Private on purpose: only
/// [`authenticate`] inserts it.
#[derive(Clone)]
struct Authenticated(Arc<Actor>, CredentialSource);

/// The signed-in person (an `app` or `web` session). Rejects with 401 when
/// there is no valid credential, 403 for an agent credential or a cookie
/// request that fails the CSRF check.
///
/// Resolved once per request (cached in the request extensions), so using
/// [`Auth`] and [`Db`](crate::Db) together costs one lookup.
#[derive(Debug, Clone)]
pub struct Auth(pub Arc<Actor>);

impl Deref for Auth {
    type Target = Actor;

    fn deref(&self) -> &Actor {
        &self.0
    }
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let (actor, _) = authenticate(parts, state).await?;
        if actor.is_agent() {
            return Err(Error::forbidden("an agent credential only works on agent routes").into());
        }
        Ok(Self(actor))
    }
}

/// An agent (the print agent, thuis-backup), from a Bearer `agent` session.
/// Rejects with 401 when there is no valid credential, 403 for a person's
/// session. The actor is never admin and holds only the session's scopes, so
/// still check `actor.require_permission("printing.agent")`.
#[derive(Debug, Clone)]
pub struct AgentAuth(pub Arc<Actor>);

impl Deref for AgentAuth {
    type Target = Actor;

    fn deref(&self) -> &Actor {
        &self.0
    }
}

impl FromRequestParts<AppState> for AgentAuth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let (actor, _) = authenticate(parts, state).await?;
        if !actor.is_agent() {
            return Err(Error::forbidden("this route is only for agents").into());
        }
        Ok(Self(actor))
    }
}

/// How the current request was authenticated (sign-out also clears the
/// cookie). Rejects like [`Auth`]'s lookup, without the agent check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transport(pub CredentialSource);

impl FromRequestParts<AppState> for Transport {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let (_, source) = authenticate(parts, state).await?;
        Ok(Self(source))
    }
}

/// A urlencoded HTML form posted by a signed-in person, CSRF-checked
/// through its `_csrf` field (or the `X-CSRF-Token` header) and the
/// request's origin when it came with the session cookie. Use it for forms
/// that work without JavaScript; it replaces `Auth`, `Db` and `Form` in
/// such a handler. Bearer requests pass without a token, as everywhere.
#[derive(Debug)]
pub struct CsrfForm<T> {
    /// The person.
    pub actor: Arc<Actor>,
    /// Their row-level-security-scoped database.
    pub db: ScopedDb,
    /// The form fields (`_csrf` is ignored unless `T` asks for it).
    pub form: T,
}

impl<T: DeserializeOwned> FromRequest<AppState> for CsrfForm<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &AppState) -> Result<Self, ApiError> {
        let (parts, body) = request.into_parts();
        let presented =
            credential(&parts.headers, secure_cookies(state)).ok_or(Error::Unauthenticated)?;
        let token = presented.token.to_owned();
        let source = presented.source;
        let actor = resolve(&parts, state).await?;
        if actor.is_agent() {
            return Err(Error::forbidden("an agent credential only works on agent routes").into());
        }
        let is_form = header_str(&parts.headers, CONTENT_TYPE.as_str()).is_some_and(|v| {
            v.split(';').next().is_some_and(|m| {
                m.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            })
        });
        if !is_form {
            return Err(Error::UnsupportedMediaType(
                "send the form as application/x-www-form-urlencoded".to_owned(),
            )
            .into());
        }
        let headers = parts.headers.clone();
        let method = parts.method.clone();
        let bytes = Bytes::from_request(Request::from_parts(parts, body), state)
            .await
            .map_err(|e| Error::invalid(e.body_text()))?;
        if source == CredentialSource::Cookie && csrf::is_unsafe_method(method.as_str()) {
            check_origin(&headers, state)?;
            let fields: Vec<(String, String)> =
                serde_urlencoded::from_bytes(&bytes).map_err(|e| Error::invalid(e.to_string()))?;
            let presented_csrf = fields
                .iter()
                .find(|(k, _)| k == csrf::FORM_FIELD)
                .map(|(_, v)| v.as_str())
                .or_else(|| header_str(&headers, csrf::HEADER));
            if !presented_csrf.is_some_and(|t| csrf::verify(&token, t)) {
                return Err(csrf_failure());
            }
        }
        let form: T =
            serde_urlencoded::from_bytes(&bytes).map_err(|e| Error::invalid(e.to_string()))?;
        Ok(Self {
            db: state.db().scoped(actor.session_context()),
            actor,
            form,
        })
    }
}

/// Resolves (once per request) the credential to an actor whose session kind
/// fits the transport it came by, after the CSRF check for unsafe cookie
/// requests.
async fn authenticate(
    parts: &mut Parts,
    state: &AppState,
) -> Result<(Arc<Actor>, CredentialSource), ApiError> {
    if let Some(Authenticated(actor, source)) = parts.extensions.get::<Authenticated>() {
        return Ok((Arc::clone(actor), *source));
    }
    let presented =
        credential(&parts.headers, secure_cookies(state)).ok_or(Error::Unauthenticated)?;
    let source = presented.source;
    if source == CredentialSource::Cookie && csrf::is_unsafe_method(parts.method.as_str()) {
        check_origin(&parts.headers, state)?;
        let ok = header_str(&parts.headers, csrf::HEADER)
            .is_some_and(|t| csrf::verify(presented.token, t));
        if !ok {
            return Err(csrf_failure());
        }
    }
    let actor = resolve(parts, state).await?;
    parts
        .extensions
        .insert(Authenticated(Arc::clone(&actor), source));
    Ok((actor, source))
}

/// The actor behind the presented credential (no CSRF check, no caching).
async fn resolve(parts: &Parts, state: &AppState) -> Result<Arc<Actor>, ApiError> {
    let presented =
        credential(&parts.headers, secure_cookies(state)).ok_or(Error::Unauthenticated)?;
    let actor = session::authenticate(&state.db().system(), presented.token)
        .await?
        .ok_or(Error::Unauthenticated)?;
    if !presented.source.accepts(actor.session_kind()) {
        tracing::debug!(
            kind = %actor.session_kind(),
            source = ?presented.source,
            "session presented through the wrong transport"
        );
        return Err(Error::Unauthenticated.into());
    }
    Ok(Arc::new(actor))
}

fn check_origin(headers: &HeaderMap, state: &AppState) -> Result<(), ApiError> {
    let origin = state.config().http.public_origin.as_str();
    if csrf::same_origin(
        header_str(headers, ORIGIN.as_str()),
        header_str(headers, REFERER.as_str()),
        origin,
    ) {
        Ok(())
    } else {
        tracing::info!("cookie request without our origin refused");
        Err(csrf_failure())
    }
}

fn csrf_failure() -> ApiError {
    Error::forbidden("this page is out of date; reload it and try again").into()
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Whether cookies get `Secure` and the `__Host-` prefix: always, unless
/// `THUIS_PUBLIC_ORIGIN` is `http://localhost`, `http://127.0.0.1` or
/// `http://[::1]`.
pub fn secure_cookies(state: &AppState) -> bool {
    thuis_kernel::identity::secure_cookies_for(&state.config().http.public_origin)
}

/// The session cookie's name: [`SESSION_COOKIE`] when `secure`, else
/// [`LOCAL_SESSION_COOKIE`].
pub fn session_cookie_name(secure: bool) -> &'static str {
    if secure {
        SESSION_COOKIE
    } else {
        LOCAL_SESSION_COOKIE
    }
}

/// The name and path of a sign-in cookie: `__Host-<name>` with `Path=/`
/// when `secure`, else `<name>` limited to `local_path`.
pub fn host_cookie(name: &str, local_path: &'static str, secure: bool) -> (String, &'static str) {
    if secure {
        (format!("{HOST_COOKIE_PREFIX}{name}"), "/")
    } else {
        (name.to_owned(), local_path)
    }
}

/// The presented credential: the bearer token if there is an `Authorization`
/// header, else the session cookie ([`session_cookie_name`]: on a secure
/// origin only the `__Host-` one counts).
pub fn credential(headers: &HeaderMap, secure: bool) -> Option<Credential<'_>> {
    if let Some(value) = headers.get(AUTHORIZATION) {
        let value = value.to_str().ok()?;
        let (scheme, token) = value.split_once(' ')?;
        let token = token.trim();
        return (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(
            Credential {
                token,
                source: CredentialSource::Bearer,
            },
        );
    }
    cookie(headers, session_cookie_name(secure)).map(|token| Credential {
        token,
        source: CredentialSource::Cookie,
    })
}

/// The value of cookie `name`, if the request has a non-empty one.
pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, value)| value.trim())
        .filter(|v| !v.is_empty())
}

/// A `Set-Cookie` value: HttpOnly, SameSite=Lax, `Secure` when `secure`.
/// `max_age` 0 deletes the cookie. `name`, `value` and `path` must be
/// cookie-safe (tokens are).
pub fn set_cookie(name: &str, value: &str, path: &str, max_age: i64, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    let text =
        format!("{name}={value}; Path={path}; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}");
    HeaderValue::from_str(&text).unwrap_or_else(|_| HeaderValue::from_static("invalid=; Max-Age=0"))
}

/// The `Set-Cookie` value that stores a web session.
pub fn session_cookie(token: &str, secure: bool) -> HeaderValue {
    set_cookie(
        session_cookie_name(secure),
        token,
        "/",
        SESSION_COOKIE_MAX_AGE_SECONDS,
        secure,
    )
}

/// The `Set-Cookie` value that removes the session cookie.
pub fn clear_session_cookie(secure: bool) -> HeaderValue {
    set_cookie(session_cookie_name(secure), "", "/", 0, secure)
}

/// `path` with one-time codes replaced by `…`, for logs: `/invite/<code>`,
/// `/sign-in/<code>` and `/auth/link/<code>` carry secrets in the path.
pub fn loggable_path(path: &str) -> Cow<'_, str> {
    for prefix in ["/invite/", "/sign-in/", "/auth/link/"] {
        if let Some(rest) = path.strip_prefix(prefix)
            && !rest.is_empty()
        {
            let tail = rest.find('/').map_or("", |i| &rest[i..]);
            return Cow::Owned(format!("{prefix}…{tail}"));
        }
    }
    Cow::Borrowed(path)
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.append(*k, HeaderValue::from_static(v));
        }
        map
    }

    fn bearer(token: &str) -> Option<Credential<'_>> {
        Some(Credential {
            token,
            source: CredentialSource::Bearer,
        })
    }

    #[test]
    fn reads_bearer_then_cookie() {
        let secure = true;
        assert_eq!(
            credential(&headers(&[("authorization", "Bearer abc")]), secure),
            bearer("abc")
        );
        assert_eq!(
            credential(&headers(&[("authorization", "bearer  abc ")]), secure),
            bearer("abc")
        );
        assert_eq!(
            credential(&headers(&[("authorization", "Basic abc")]), secure),
            None
        );
        assert_eq!(
            credential(&headers(&[("authorization", "Bearer ")]), secure),
            None
        );
        let cookie_xyz = Some(Credential {
            token: "xyz",
            source: CredentialSource::Cookie,
        });
        assert_eq!(
            credential(
                &headers(&[("cookie", "a=1; __Host-thuis_session=xyz; b=2")]),
                secure
            ),
            cookie_xyz
        );
        // On a secure origin a cookie without the prefix (which a sibling
        // subdomain could have set) does not count; locally it is the one.
        assert_eq!(
            credential(&headers(&[("cookie", "thuis_session=xyz")]), secure),
            None
        );
        assert_eq!(
            credential(&headers(&[("cookie", "thuis_session=xyz")]), false),
            cookie_xyz
        );
        assert_eq!(
            credential(&headers(&[("cookie", "__Host-thuis_session=xyz")]), false),
            None
        );
        // An Authorization header wins, even if it is unusable.
        assert_eq!(
            credential(
                &headers(&[
                    ("authorization", "Basic abc"),
                    ("cookie", "__Host-thuis_session=xyz")
                ]),
                secure
            ),
            None
        );
        assert_eq!(credential(&headers(&[]), secure), None);
    }

    #[test]
    fn each_transport_carries_its_own_session_kinds() {
        use CredentialSource::{Bearer, Cookie};
        assert!(Cookie.accepts(SessionKind::Web));
        assert!(!Cookie.accepts(SessionKind::App));
        assert!(!Cookie.accepts(SessionKind::Agent));
        assert!(Bearer.accepts(SessionKind::App));
        assert!(Bearer.accepts(SessionKind::Agent));
        assert!(!Bearer.accepts(SessionKind::Web));
    }

    #[test]
    fn cookies_are_http_only_and_lax() {
        let set = session_cookie("thuis_s_abc", true);
        assert_eq!(
            set.to_str().unwrap(),
            "__Host-thuis_session=thuis_s_abc; Path=/; Max-Age=604800; HttpOnly; SameSite=Lax; Secure"
        );
        assert_eq!(
            host_cookie("thuis_browser", "/admin/sign-in", true),
            ("__Host-thuis_browser".to_owned(), "/")
        );
        assert_eq!(
            host_cookie("thuis_browser", "/admin/sign-in", false),
            ("thuis_browser".to_owned(), "/admin/sign-in")
        );
        let local = clear_session_cookie(false);
        assert_eq!(
            local.to_str().unwrap(),
            "thuis_session=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax"
        );
        assert_eq!(
            cookie(
                &headers(&[("cookie", "thuis_browser=1; other=2")]),
                "thuis_browser"
            ),
            Some("1")
        );
    }

    #[test]
    fn codes_in_paths_are_not_logged() {
        assert_eq!(loggable_path("/invite/thuis_i_secret"), "/invite/…");
        assert_eq!(loggable_path("/auth/link/thuis_l_secret"), "/auth/link/…");
        assert_eq!(loggable_path("/invite/"), "/invite/");
        assert_eq!(
            loggable_path("/api/v1/invites/abc/qr.svg"),
            "/api/v1/invites/abc/qr.svg"
        );
        assert_eq!(loggable_path("/auth/logout"), "/auth/logout");
    }
}
