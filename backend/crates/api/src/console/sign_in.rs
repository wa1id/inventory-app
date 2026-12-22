//! Outside the gate: `GET /admin/sign-in?next=/admin/...` (a QR code the
//! admin scans and approves in the app; the page then goes to `next` by
//! itself), `POST /admin/sign-in/wait` (the page asking how that is going)
//! and `POST /admin/sign-out` (ends this browser's session, also when it
//! already ended).
//!
//! The requests themselves are the kernel's
//! [`browser_sign_in`](thuis_kernel::identity::browser_sign_in).

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::header::{ORIGIN, REFERER, SET_COOKIE, USER_AGENT};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use maud::{Html, html};
use serde::Deserialize;
use thuis_kernel::identity::browser_sign_in::{self, Progress};
use thuis_kernel::identity::{Identity, csrf, qr, redirect, session};
use uuid::Uuid;

use super::layout;
use super::strings::EN;
use super::{BASE, ConsoleError, Fields, HX_REDIRECT, HX_REQUEST, header_str, is_form, see_other};
use crate::AppState;
use crate::areas::identity::Caller;
use crate::extract::{
    CredentialSource, clear_session_cookie, cookie, credential, host_cookie, secure_cookies,
    session_cookie, set_cookie,
};

/// The cookie that says which browser asked: only it gets the session.
pub const BROWSER_COOKIE: &str = "thuis_browser";
/// How long the browser keeps it (every new QR code renews it).
const BROWSER_COOKIE_SECONDS: i64 = 30 * 24 * 60 * 60;

fn browser_cookie(secure: bool) -> (String, &'static str) {
    host_cookie(BROWSER_COOKIE, "/admin/sign-in", secure)
}

/// `?next=` (and `?done=signed-out` after signing out).
#[derive(Debug, Deserialize)]
pub struct Next {
    next: Option<String>,
    done: Option<String>,
}

/// Where to go after signing in: a console path, else the overview.
///
/// Only `/admin`, `/admin/...` and `/admin?...` come back, never the
/// sign-in page itself, and never a path with dot segments (`/admin/../x`,
/// also percent-encoded) or encoded slashes: the browser would resolve
/// those to somewhere outside the console.
pub fn next_path(raw: Option<&str>) -> String {
    raw.and_then(redirect::safe_return_to)
        .filter(|p| {
            p == BASE || p.starts_with(&format!("{BASE}/")) || p.starts_with(&format!("{BASE}?"))
        })
        .filter(|p| !p.starts_with(&format!("{BASE}/sign-in")))
        .filter(|p| plain_path(p))
        .unwrap_or_else(|| BASE.to_owned())
}

/// No `.`/`..` segment (`%2e` counts as a dot) and no encoded `/` or `\`
/// in the path part.
fn plain_path(path: &str) -> bool {
    let page = path.split(['?', '#']).next().unwrap_or("");
    let lower = page.to_ascii_lowercase();
    if lower.contains("%2f") || lower.contains("%5c") {
        return false;
    }
    lower
        .split('/')
        .map(|segment| segment.replace("%2e", "."))
        .all(|segment| segment != "." && segment != "..")
}

/// `GET /admin/sign-in`.
pub async fn page(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Query(q): Query<Next>,
) -> Response {
    let next = next_path(q.next.as_deref());
    if let Some(c) = credential(&headers, secure_cookies(&state))
        && c.source == CredentialSource::Cookie
        && let Ok(Some(actor)) = session::authenticate(&state.db().system(), c.token).await
        && actor.is_admin()
        && !actor.is_agent()
    {
        return see_other(&next);
    }
    let identity = match state.services().require::<Identity>() {
        Ok(identity) => identity,
        Err(err) => return ConsoleError::from(err).into_bare(),
    };
    let (region, cookie) = match ask(&identity, &caller, &headers, &next) {
        Ok(asked) => asked,
        Err(err) => return ConsoleError::from(err).into_bare(),
    };
    let t = &EN;
    let pocket_id = format!(
        "/auth/login?{}",
        serde_urlencoded::to_string([("return_to", next.as_str())]).unwrap_or_default()
    );
    let signed_out = q.done.as_deref() == Some("signed-out");
    let mut response = layout::bare_document(
        t,
        t.sign_in_title,
        html! {
            h1 { (t.sign_in_title) }
            @if signed_out { div #flash role="status" { (layout::notice(t.signed_out_notice)) } }
            p { (t.sign_in_text) }
            (region)
            details #sign-in-other {
                summary { (t.sign_in_other) }
                @if identity.sign_in_enabled() {
                    p { a href=(pocket_id) { (t.sign_in_pocket_id) } }
                }
                p { (t.sign_in_link) }
                p { code { "thuis admin login-link" } }
            }
        },
    )
    .into_response();
    if let Some(cookie) = cookie {
        response.headers_mut().append(SET_COOKIE, cookie);
    }
    response
}

/// A new request of this browser as the part of the page that shows its QR
/// code and asks every two seconds how it is going, with the browser's
/// cookie. Too many from one address: a few words and no cookie.
fn ask(
    identity: &Identity,
    caller: &Caller,
    headers: &HeaderMap,
    next: &str,
) -> Result<(Html, Option<HeaderValue>), thuis_kernel::Error> {
    if identity.rate_limit(caller.key()).is_err() {
        return Ok((no_code(), None));
    }
    let secure = identity.secure_cookies();
    let (name, path) = browser_cookie(secure);
    // The same browser keeps its cookie, so two open tabs both work.
    let secret = match cookie(headers, &name).filter(|v| browser_sign_in::is_browser_secret(v)) {
        Some(known) => known.to_owned(),
        None => browser_sign_in::browser_secret()?.expose().to_owned(),
    };
    let agent = header_str(headers, USER_AGENT.as_str()).unwrap_or("");
    let asked = identity.ask_browser_sign_in(&secret, agent)?;
    let svg = qr::svg(&asked.url)?;
    let src = format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(svg.as_bytes())
    );
    let wait = format!("{BASE}/sign-in/wait");
    let t = &EN;
    let region = html! {
        form #sign-in-live method="post" action=(wait) hx-post=(wait) hx-trigger="every 2s" hx-swap="outerHTML" {
            input type="hidden" name="id" value=(asked.id);
            input type="hidden" name="next" value=(next);
            p { strong { (t.sign_in_scan) } }
            div.qr.sign-in-qr { img src=(src) width="280" height="280" alt=(t.sign_in_qr_alt); }
            p.muted { (t.sign_in_waiting) }
            noscript { button.button type="submit" { (t.sign_in_approved) } }
        }
    };
    let cookie = set_cookie(&name, &secret, path, BROWSER_COOKIE_SECONDS, secure);
    Ok((region, Some(cookie)))
}

/// In place of the QR code: it does not ask again by itself.
fn no_code() -> Html {
    html! { p #sign-in-live.notice { (EN.sign_in_wait) } }
}

/// `POST /admin/sign-in/wait`: how this browser's request is going. Nothing
/// yet: 204. Approved: the session cookie, and on to `next`. Run out (or
/// the server restarted): a new QR code.
///
/// Without a session there is no CSRF token; the cookie, our own origin and
/// a request only this browser can have approved are what count.
pub async fn wait(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let same_origin = csrf::same_origin(
        header_str(&headers, ORIGIN.as_str()),
        header_str(&headers, REFERER.as_str()),
        state.config().http.public_origin.as_str(),
    );
    if !same_origin {
        return ConsoleError::new(StatusCode::FORBIDDEN, EN.page_out_of_date).into_bare();
    }
    let identity = match state.services().require::<Identity>() {
        Ok(identity) => identity,
        Err(err) => return ConsoleError::from(err).into_bare(),
    };
    let form = Fields::parse(if is_form(&headers) { &body } else { &[] });
    let next = next_path(Some(form.text("next")));
    let htmx = headers.contains_key(HX_REQUEST);
    let start_again = || {
        see_other(&format!(
            "{BASE}/sign-in?{}",
            serde_urlencoded::to_string([("next", next.as_str())]).unwrap_or_default()
        ))
    };
    let secure = identity.secure_cookies();
    let (name, _) = browser_cookie(secure);
    let Some(secret) = cookie(&headers, &name) else {
        // Without the cookie no request can ever be this browser's.
        return if htmx {
            no_code().into_response()
        } else {
            start_again()
        };
    };
    let progress = match form.text("id").parse::<Uuid>() {
        Ok(id) => {
            identity
                .finish_browser_sign_in(&state.db().system(), id, secret)
                .await
        }
        Err(_) => Ok(Progress::Gone),
    };
    match progress {
        Ok(Progress::Waiting) if htmx => StatusCode::NO_CONTENT.into_response(),
        Ok(Progress::SignedIn(created)) => {
            let mut response = if htmx {
                let mut response = StatusCode::NO_CONTENT.into_response();
                if let Ok(value) = HeaderValue::from_str(&next) {
                    response.headers_mut().insert(HX_REDIRECT, value);
                }
                response
            } else {
                see_other(&next)
            };
            response
                .headers_mut()
                .append(SET_COOKIE, session_cookie(created.token.expose(), secure));
            response
        }
        Ok(Progress::Gone) if htmx => match ask(&identity, &caller, &headers, &next) {
            Ok((region, cookie)) => {
                let mut response = region.into_response();
                if let Some(cookie) = cookie {
                    response.headers_mut().append(SET_COOKIE, cookie);
                }
                response
            }
            Err(err) => ConsoleError::from(err).into_bare(),
        },
        Ok(Progress::Waiting | Progress::Gone) => start_again(),
        Err(err) => ConsoleError::from(err).into_bare(),
    }
}

/// `POST /admin/sign-out`: ends this browser's console session and sends it
/// to the sign-in page.
///
/// When the session already ended (signed out in another tab, expired, or
/// signed out from the phone) there is nothing to protect: the cookie is
/// cleared and the browser goes to the sign-in page, never to an error. A
/// live session needs our origin and its `_csrf` field, like every console
/// form.
pub async fn sign_out(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let secure = secure_cookies(&state);
    let signed_out = || {
        let mut response = see_other(&format!("{BASE}/sign-in?done=signed-out"));
        response
            .headers_mut()
            .insert(SET_COOKIE, clear_session_cookie(secure));
        response
    };
    let Some(token) = credential(&headers, secure)
        .filter(|c| c.source == CredentialSource::Cookie)
        .map(|c| c.token.to_owned())
    else {
        return signed_out();
    };
    let actor = match session::authenticate(&state.db().system(), &token).await {
        Ok(Some(actor)) if CredentialSource::Cookie.accepts(actor.session_kind()) => actor,
        Ok(_) => return signed_out(),
        Err(err) => return ConsoleError::from(err).into_bare(),
    };
    let same_origin = csrf::same_origin(
        header_str(&headers, ORIGIN.as_str()),
        header_str(&headers, REFERER.as_str()),
        state.config().http.public_origin.as_str(),
    );
    let form = Fields::parse(if is_form(&headers) { &body } else { &[] });
    let presented = form.text(csrf::FORM_FIELD);
    if !same_origin || presented.is_empty() || !csrf::verify(&token, presented) {
        tracing::info!("console sign-out refused: stale page, wrong origin or token");
        return ConsoleError::new(StatusCode::FORBIDDEN, EN.page_out_of_date).into_bare();
    }
    let db = state.db().scoped(actor.session_context());
    let revoked = async {
        let mut tx = db.begin().await?;
        session::revoke(&mut tx, actor.user_id(), actor.session_id()).await?;
        tx.commit().await?;
        Ok::<_, thuis_kernel::Error>(())
    }
    .await;
    match revoked {
        Ok(()) => signed_out(),
        Err(err) => ConsoleError::from(err).into_bare(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_console_paths_come_back() {
        assert_eq!(next_path(Some("/admin/people")), "/admin/people");
        assert_eq!(next_path(Some("/admin")), "/admin");
        assert_eq!(next_path(Some("/admin?done=x")), "/admin?done=x");
        assert_eq!(
            next_path(Some("/admin/system?what=a.b#audit")),
            "/admin/system?what=a.b#audit"
        );
        assert_eq!(next_path(Some("/administrator")), "/admin");
        assert_eq!(next_path(Some("//evil.example/admin")), "/admin");
        assert_eq!(next_path(Some("https://evil.example/admin")), "/admin");
        assert_eq!(next_path(Some("/api/v1/me")), "/admin");
        assert_eq!(next_path(Some("/admin/sign-in?next=/admin")), "/admin");
        assert_eq!(next_path(None), "/admin");
        // Dot segments leave the console once the browser resolves them.
        for escape in [
            "/admin/..//evil.example",
            "/admin/../auth/link/x",
            "/admin/%2e%2e/auth/login",
            "/admin/%2E%2e/x",
            "/admin/./../x",
            "/admin/.",
            "/admin/people/..",
            "/admin/.%2e/x",
            "/admin/%2fevil",
            "/admin/a%5cb",
        ] {
            assert_eq!(next_path(Some(escape)), "/admin", "{escape}");
        }
    }
}
