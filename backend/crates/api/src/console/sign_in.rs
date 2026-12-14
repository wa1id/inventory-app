//! Outside the gate: `GET /admin/sign-in?next=/admin/...` (one "Sign in"
//! button that starts identity's `/auth/login` and comes back to `next`)
//! and `POST /admin/sign-out` (ends this browser's session, also when it
//! already ended).

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::header::{ORIGIN, REFERER, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use maud::html;
use serde::Deserialize;
use thuis_kernel::identity::{Identity, csrf, redirect, session};

use super::layout;
use super::strings::EN;
use super::{BASE, ConsoleError, Fields, header_str, is_form, see_other};
use crate::AppState;
use crate::extract::{CredentialSource, clear_session_cookie, credential, secure_cookies};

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
    let t = &EN;
    let login = format!(
        "/auth/login?{}",
        serde_urlencoded::to_string([("return_to", next.as_str())]).unwrap_or_default()
    );
    let enabled = state
        .services()
        .require::<Identity>()
        .is_ok_and(|i| i.sign_in_enabled());
    let signed_out = q.done.as_deref() == Some("signed-out");
    layout::bare_document(
        t,
        t.sign_in_title,
        html! {
            h1 { (t.sign_in_title) }
            @if signed_out { div #flash role="status" { (layout::notice(t.signed_out_notice)) } }
            p { (t.sign_in_text) }
            @if enabled {
                p { a.button.wide href=(login) { (t.sign_in) } }
            } @else {
                // Without Pocket ID there is nothing to press: the way in
                // is a one-time link made on the server.
                p { (t.sign_in_not_set_up) }
                p { code { "thuis admin login-link" } }
            }
        },
    )
    .into_response()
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
