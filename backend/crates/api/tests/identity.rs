//! Getting in end to end: joining with an invite (single use, expiry, the
//! race, app builds that open it in a web sheet), the console's QR code
//! approved from the phone, login links, the web console and the app against
//! a mock Pocket ID, CSRF, sessions, push tokens, agent credentials, rate
//! limits.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;

use chrono::Duration;
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use thuis_api::extract::SESSION_COOKIE;
use thuis_kernel::acting::SYSTEM_USER_ID;
use thuis_kernel::identity::invites::{self, Invitee};
use thuis_kernel::identity::session::{self, ApnsEnvironment};
use thuis_kernel::identity::{self, agents};
use thuis_kernel::{ModuleRegistry, SessionKind};
use thuis_testkit::areas::identity::{
    APP_ORIGIN, Browser, MockOidc, Tweaks, app_login_query, pkce_pair, query_param,
};
use thuis_testkit::{TestApp, TestResponse};
use uuid::Uuid;

async fn app_with(env: HashMap<String, String>) -> TestApp {
    TestApp::with_modules_and_env(ModuleRegistry::new(), env).await
}

#[track_caller]
fn assert_page(response: &TestResponse, status: StatusCode, text: &str) {
    assert_eq!(response.status, status, "{}", response.text());
    assert!(
        response
            .header("content-type")
            .unwrap()
            .starts_with("text/html"),
        "not a page"
    );
    assert!(
        response.text().contains(text),
        "page does not say {text:?}: {}",
        response.text()
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));
    // Not `no-referrer`: browsers then post our forms with `Origin: null`.
    assert_eq!(response.header("referrer-policy"), Some("same-origin"));
}

#[track_caller]
fn assert_problem(response: &TestResponse, status: StatusCode, code: &str) {
    assert_eq!(response.status, status, "{}", response.text());
    assert_eq!(response.value()["code"], code, "{}", response.text());
}

fn location(response: &TestResponse) -> &str {
    response.header("location").expect("a redirect")
}

fn set_cookies(response: &TestResponse) -> Vec<String> {
    response
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect()
}

/// Request with the session cookie and optional extra headers.
async fn with_cookie(
    app: &TestApp,
    method: Method,
    path: &str,
    token: &str,
    headers: &[(&str, &str)],
    json_body: Option<Value>,
) -> TestResponse {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, format!("{SESSION_COOKIE}={token}"));
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let body = match json_body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            axum::body::Body::from(serde_json::to_vec(&v).unwrap())
        }
        None => axum::body::Body::empty(),
    };
    app.request(builder.body(body).unwrap()).await
}

/// Runs the app flow up to the redirect back to the app.
async fn app_redirect(browser: &mut Browser<'_>, challenge: &str, state: &str) -> String {
    let done = browser
        .follow(&format!(
            "/auth/login?{}",
            app_login_query(challenge, state)
        ))
        .await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.text());
    let to = location(&done).to_owned();
    assert!(to.starts_with("thuis://auth/callback?"), "{to}");
    to
}

async fn swap(app: &TestApp, code: &str, verifier: &str) -> TestResponse {
    app.send(
        Method::POST,
        "/api/v1/auth/token",
        None,
        Some(&json!({
            "code": code,
            "code_verifier": verifier,
            "device_name": "Sam's iPhone",
            "platform": "ios",
        })),
    )
    .await
}

// ---------------------------------------------------------------------------
// Web console
// ---------------------------------------------------------------------------

#[tokio::test]
async fn web_sign_in_sets_a_session_cookie_and_returns_to_the_page() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    app.db.bind_subject(walid.id, "sub-walid").await;
    oidc.sign_in_as("sub-walid");

    let mut browser = Browser::new(&app, &oidc);
    let start = browser.get("/auth/login?return_to=/inventory/items").await;
    assert_eq!(start.status, StatusCode::SEE_OTHER);
    let to_provider = location(&start);
    assert!(to_provider.starts_with(&format!("{}/authorize?", oidc.issuer)));
    for param in ["state", "nonce", "code_challenge"] {
        assert!(query_param(to_provider, param).is_some(), "{param}");
    }
    assert_eq!(
        query_param(to_provider, "code_challenge_method").as_deref(),
        Some("S256")
    );
    let binding = set_cookies(&start);
    assert_eq!(binding.len(), 1);
    // `__Host-` on a secure origin: only this host can set it, so a
    // sibling subdomain cannot plant one; that requires `Path=/`.
    assert!(binding[0].starts_with("__Host-thuis_auth_"), "{binding:?}");
    assert!(binding[0].contains("Path=/;"));
    assert!(binding[0].contains("HttpOnly"));
    assert!(binding[0].contains("Secure"));
    assert!(!binding[0].contains("Domain"));

    let done = browser.follow(to_provider).await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.text());
    assert_eq!(location(&done), "/inventory/items");
    let cookies = set_cookies(&done);
    let session = cookies
        .iter()
        .find(|c| c.starts_with("__Host-thuis_session="))
        .expect("session cookie");
    for attr in [
        "HttpOnly",
        "SameSite=Lax",
        "Path=/",
        "Secure",
        "Max-Age=604800",
    ] {
        assert!(session.contains(attr), "{session} lacks {attr}");
    }
    // The binding cookie is removed.
    assert!(
        cookies
            .iter()
            .any(|c| c.starts_with("__Host-thuis_auth_") && c.contains("Max-Age=0"))
    );
    assert!(
        !browser
            .cookie_names()
            .iter()
            .any(|n| n.starts_with("__Host-thuis_auth_"))
    );

    let token = browser.cookie(SESSION_COOKIE).unwrap().to_owned();
    let me = app.get_with_cookie("/api/v1/me", &token).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.value()["user"]["id"], walid.id.to_string());
    assert_eq!(me.value()["session"]["kind"], "web");

    // Web sessions slide 12 hours and end after 7 days at the latest.
    let mut conn = app.db.superuser_connection().await;
    let row: (Option<i32>, bool) = sqlx::query_as(
        "SELECT idle_timeout_seconds, \
                max_expires_at BETWEEN now() + interval '7 days' - interval '1 minute' \
                                   AND now() + interval '7 days' \
         FROM core.sessions WHERE user_id = $1 AND kind = 'web'",
    )
    .bind(walid.id)
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(row, (Some(12 * 3600), true));
}

#[tokio::test]
async fn return_paths_never_leave_the_site() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    app.db.bind_subject(walid.id, "sub-walid").await;
    oidc.sign_in_as("sub-walid");

    for (i, evil) in [
        "https://evil.example/",
        "//evil.example",
        "/\\evil.example",
        "/%2F%2Fevil.example",
        "javascript:alert(1)",
        "/auth/callback",
        "/invite/x",
        "%2F%2Fevil.example",
        "/ok\r\nSet-Cookie:x=1",
    ]
    .iter()
    .enumerate()
    {
        let mut browser = Browser::new(&app, &oidc);
        browser.client_ip = format!("198.51.100.{}", 10 + i);
        let encoded: String = url::form_urlencoded::byte_serialize(evil.as_bytes()).collect();
        let done = browser
            .follow(&format!("/auth/login?return_to={encoded}"))
            .await;
        assert_eq!(
            done.status,
            StatusCode::SEE_OTHER,
            "{evil}: {}",
            done.text()
        );
        assert_eq!(location(&done), "/", "{evil}");
    }
}

#[tokio::test]
async fn a_callback_only_works_in_the_browser_that_started_it_and_only_once() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    app.db.bind_subject(walid.id, "sub-walid").await;
    oidc.sign_in_as("sub-walid");

    // The attacker starts a sign-in and sends the callback URL to a victim.
    let mut attacker = Browser::new(&app, &oidc);
    let start = attacker.get("/auth/login").await;
    let callback = attacker.get(location(&start)).await;
    let callback_url = location(&callback).to_owned();
    assert!(callback_url.starts_with("http://thuis.test/auth/callback?"));

    let mut victim = Browser::new(&app, &oidc);
    let refused = victim.get(&callback_url).await;
    assert_page(
        &refused,
        StatusCode::BAD_REQUEST,
        "This sign-in has expired",
    );
    assert!(victim.cookie(SESSION_COOKIE).is_none());

    // The sign-in is used up either way.
    let replay = attacker.get(&callback_url).await;
    assert_page(&replay, StatusCode::BAD_REQUEST, "expired");
    assert!(attacker.cookie(SESSION_COOKIE).is_none());

    // Two sign-ins in two tabs of one browser do not clash.
    let mut browser = Browser::new(&app, &oidc);
    let first = browser.get("/auth/login?return_to=/a").await;
    let second = browser.get("/auth/login?return_to=/b").await;
    let first_cb = browser.get(location(&first)).await;
    let second_cb = browser.get(location(&second)).await;
    let b = browser.get(location(&second_cb)).await;
    assert_eq!(location(&b), "/b");
    let a = browser.get(location(&first_cb)).await;
    assert_eq!(location(&a), "/a");
}

#[tokio::test]
async fn unknown_and_switched_off_people_cannot_sign_in() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let sam = app.db.user("Sam").await;
    app.db.bind_subject(sam.id, "sub-sam").await;

    oidc.sign_in_as("sub-stranger");
    let mut browser = Browser::new(&app, &oidc);
    let refused = browser.follow("/auth/login").await;
    assert_page(
        &refused,
        StatusCode::FORBIDDEN,
        "This account is not part of this home",
    );

    // The app hears it as an error code on its redirect.
    let (_, challenge) = pkce_pair();
    let done = browser
        .follow(&format!(
            "/auth/login?{}",
            app_login_query(&challenge, "s1")
        ))
        .await;
    let to = location(&done);
    assert_eq!(query_param(to, "error").as_deref(), Some("not_invited"));
    assert_eq!(query_param(to, "state").as_deref(), Some("s1"));
    assert!(query_param(to, "code").is_none());

    // Switched off: sign-in refused, existing sessions stop working.
    let token = app.db.session(sam.id).await;
    app.db.set_status(sam.id, "disabled").await;
    oidc.sign_in_as("sub-sam");
    let refused = browser.follow("/auth/login").await;
    assert_page(&refused, StatusCode::FORBIDDEN, "switched off");
    assert_eq!(
        app.get_as("/api/v1/me", &token).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn id_tokens_that_do_not_check_out_are_refused() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    app.db.bind_subject(walid.id, "sub-walid").await;
    oidc.sign_in_as("sub-walid");

    let cases = [
        (
            "wrong nonce",
            Tweaks {
                nonce: Some("not-the-nonce".into()),
                ..Tweaks::default()
            },
        ),
        (
            "no nonce",
            Tweaks {
                omit_nonce: true,
                ..Tweaks::default()
            },
        ),
        (
            "wrong audience",
            Tweaks {
                audience: Some(json!("someone-else")),
                ..Tweaks::default()
            },
        ),
        (
            "several audiences without azp",
            Tweaks {
                audience: Some(json!(["thuis-test", "someone-else"])),
                ..Tweaks::default()
            },
        ),
        (
            "foreign azp",
            Tweaks {
                azp: Some("someone-else".into()),
                ..Tweaks::default()
            },
        ),
        (
            "wrong issuer",
            Tweaks {
                issuer: Some("https://evil.example".into()),
                ..Tweaks::default()
            },
        ),
        (
            "expired",
            Tweaks {
                expired: true,
                ..Tweaks::default()
            },
        ),
        (
            "unknown key",
            Tweaks {
                unknown_key: true,
                ..Tweaks::default()
            },
        ),
        (
            "HS256 with the client secret",
            Tweaks {
                hmac: true,
                ..Tweaks::default()
            },
        ),
    ];
    for (i, (name, tweaks)) in cases.into_iter().enumerate() {
        oidc.tweak_next_token(tweaks);
        let mut browser = Browser::new(&app, &oidc);
        browser.client_ip = format!("203.0.113.{i}");
        let done = browser.follow("/auth/login").await;
        assert_page(&done, StatusCode::BAD_REQUEST, "Sign-in did not work");
        assert!(browser.cookie(SESSION_COOKIE).is_none(), "{name}");
    }

    // An honest token still works afterwards, and audiences with azp do.
    oidc.tweak_next_token(Tweaks {
        audience: Some(json!(["thuis-test", "other"])),
        azp: Some("thuis-test".into()),
        ..Tweaks::default()
    });
    let mut browser = Browser::new(&app, &oidc);
    browser.client_ip = "203.0.113.200".into();
    let done = browser.follow("/auth/login").await;
    assert_eq!(location(&done), "/");
    assert!(browser.cookie(SESSION_COOKIE).is_some());
}

#[tokio::test]
async fn a_pkce_mismatch_at_the_provider_fails_the_sign_in() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    app.db.bind_subject(walid.id, "sub-walid").await;
    oidc.sign_in_as("sub-walid");

    let mut browser = Browser::new(&app, &oidc);
    let start = browser.get("/auth/login").await;
    // Someone swapped the verifier: the provider refuses the code.
    let mut conn = app.db.superuser_connection().await;
    sqlx::query("UPDATE core.auth_flows SET pkce_verifier = repeat('x', 43)")
        .execute(&mut conn)
        .await
        .unwrap();
    let done = browser.follow(location(&start)).await;
    assert_page(&done, StatusCode::BAD_REQUEST, "Sign-in did not work");
    assert_eq!(oidc.token_requests(), 1);
}

#[tokio::test]
async fn cancelling_at_pocket_id() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let mut browser = Browser::new(&app, &oidc);

    oidc.cancel_next();
    let done = browser.follow("/auth/login").await;
    assert_page(&done, StatusCode::BAD_REQUEST, "Sign-in was cancelled");
    assert!(done.text().contains("href=\"/auth/login\""));

    oidc.cancel_next();
    let (_, challenge) = pkce_pair();
    let to = app_redirect(&mut browser, &challenge, "abc").await;
    assert_eq!(query_param(&to, "error").as_deref(), Some("access_denied"));
    assert_eq!(query_param(&to, "state").as_deref(), Some("abc"));
}

#[tokio::test]
async fn pages_speak_dutch_when_asked() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let request = Request::builder()
        .uri("/invite/thuis_i_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        .header("accept-language", "nl-BE,nl;q=0.9,en;q=0.5")
        .body(axum::body::Body::empty())
        .unwrap();
    let page = app.request(request).await;
    assert_page(&page, StatusCode::GONE, "Deze uitnodiging werkt niet meer");
    assert!(page.text().contains("<html lang=\"nl\">"));
}

#[tokio::test]
async fn sign_in_without_oidc_settings_says_so() {
    let app = TestApp::new().await;
    let page = app.get("/auth/login").await;
    assert_page(
        &page,
        StatusCode::SERVICE_UNAVAILABLE,
        "Sign-in is not set up yet",
    );
}

// ---------------------------------------------------------------------------
// iPhone app
// ---------------------------------------------------------------------------

#[tokio::test]
async fn app_sign_in_swaps_a_one_time_code_for_a_bearer_session() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let sam = app.db.user("Sam").await;
    app.db.bind_subject(sam.id, "sub-sam").await;
    oidc.sign_in_as("sub-sam");

    let mut browser = Browser::new(&app, &oidc);
    let (verifier, challenge) = pkce_pair();
    let to = app_redirect(&mut browser, &challenge, "st-1").await;
    assert_eq!(query_param(&to, "state").as_deref(), Some("st-1"));
    let code = query_param(&to, "code").unwrap();
    assert!(code.starts_with("thuis_a_"));
    // No cookie session for the app flow.
    assert!(browser.cookie(SESSION_COOKIE).is_none());

    let swapped = swap(&app, &code, &verifier).await;
    assert_eq!(swapped.status, StatusCode::OK, "{}", swapped.text());
    assert_eq!(swapped.header("cache-control"), Some("no-store"));
    let body = swapped.value();
    assert_eq!(body["token_type"], "Bearer");
    assert_eq!(body["user"]["id"], sam.id.to_string());
    assert_eq!(body["user"]["is_admin"], false);
    let token = body["token"].as_str().unwrap();
    assert!(token.starts_with("thuis_s_"));

    let me = app.get_as("/api/v1/me", token).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.value()["session"]["kind"], "app");
    // The app token does not work as a cookie.
    assert_eq!(
        app.get_with_cookie("/api/v1/me", token).await.status,
        StatusCode::UNAUTHORIZED
    );

    let sessions = app.get_as("/api/v1/sessions", token).await.value();
    assert_eq!(sessions["items"][0]["device_name"], "Sam's iPhone");
    assert_eq!(sessions["items"][0]["platform"], "ios");
    assert_eq!(sessions["items"][0]["current"], true);

    // The code works once.
    let again = swap(&app, &code, &verifier).await;
    assert_problem(&again, StatusCode::UNAUTHORIZED, "unauthenticated");
}

#[tokio::test]
async fn the_app_code_needs_the_matching_verifier_and_is_used_up_by_a_wrong_one() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let sam = app.db.user("Sam").await;
    app.db.bind_subject(sam.id, "sub-sam").await;
    oidc.sign_in_as("sub-sam");
    let mut browser = Browser::new(&app, &oidc);

    let (verifier, challenge) = pkce_pair();
    let to = app_redirect(&mut browser, &challenge, "s").await;
    let code = query_param(&to, "code").unwrap();
    let (other_verifier, _) = pkce_pair();
    let wrong = swap(&app, &code, &other_verifier).await;
    assert_problem(&wrong, StatusCode::UNAUTHORIZED, "unauthenticated");
    let right_too_late = swap(&app, &code, &verifier).await;
    assert_problem(&right_too_late, StatusCode::UNAUTHORIZED, "unauthenticated");

    let malformed = swap(&app, &code, "short").await;
    assert_problem(&malformed, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // Expired after 60 seconds.
    let (verifier, challenge) = pkce_pair();
    let to = app_redirect(&mut browser, &challenge, "s").await;
    let code = query_param(&to, "code").unwrap();
    let mut conn = app.db.superuser_connection().await;
    sqlx::query("UPDATE core.app_auth_codes SET expires_at = now() - interval '1 second'")
        .execute(&mut conn)
        .await
        .unwrap();
    let late = swap(&app, &code, &verifier).await;
    assert_problem(&late, StatusCode::UNAUTHORIZED, "unauthenticated");
}

#[tokio::test]
async fn app_parameters_are_checked_before_anything_else() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let mut browser = Browser::new(&app, &oidc);
    let (_, challenge) = pkce_pair();

    for query in [
        // A redirect URI that is not allowed: never redirected to.
        format!(
            "client=app&redirect_uri=https%3A%2F%2Fevil.example%2Fcb&code_challenge={challenge}"
        ),
        format!(
            "client=app&redirect_uri=thuis%3A%2F%2Fauth%2Fcallback%2Fx&code_challenge={challenge}"
        ),
        // No or bad challenge, or another method.
        "client=app&redirect_uri=thuis%3A%2F%2Fauth%2Fcallback".to_owned(),
        "client=app&redirect_uri=thuis%3A%2F%2Fauth%2Fcallback&code_challenge=short".to_owned(),
        format!(
            "client=app&redirect_uri=thuis%3A%2F%2Fauth%2Fcallback&code_challenge={challenge}&code_challenge_method=plain"
        ),
        "client=desktop".to_owned(),
    ] {
        let page = browser.get(&format!("/auth/login?{query}")).await;
        assert_page(
            &page,
            StatusCode::BAD_REQUEST,
            "This sign-in link is not right",
        );
        assert!(page.header("location").is_none());
    }
}

/// Account's "Passkeys" in app builds up to 20: `/me` names Pocket ID's
/// account page for everyone when it is set up, and `null` when it is not.
#[tokio::test]
async fn me_names_the_account_page_when_pocket_id_signs_in() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let account = format!("{}/settings/account", oidc.issuer);

    // Someone who signed in through the app long ago (no passkey offer).
    let sam = app.db.user("Sam").await;
    app.db.bind_subject(sam.id, "sub-sam").await;
    oidc.sign_in_as("sub-sam");
    let mut browser = Browser::new(&app, &oidc);
    let (verifier, challenge) = pkce_pair();
    let to = app_redirect(&mut browser, &challenge, "st").await;
    let swapped = swap(&app, &query_param(&to, "code").unwrap(), &verifier)
        .await
        .value();
    let me = app
        .get_as("/api/v1/me", swapped["token"].as_str().unwrap())
        .await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.text());
    assert_eq!(me.value()["account_url"], account);

    // The admin's console session (cookie) and someone not linked to Pocket
    // ID yet: the same page.
    let walid = app.db.admin("Walid").await;
    let web = app.db.session_of_kind(walid.id, SessionKind::Web).await;
    let me = app.get_with_cookie("/api/v1/me", &web).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.text());
    assert_eq!(me.value()["account_url"], account);
    let kim = app.db.user("Kim").await;
    let me = app
        .get_as("/api/v1/me", &app.db.session(kim.id).await)
        .await;
    assert_eq!(me.value()["account_url"], account);

    // Without OIDC settings: present, and null.
    let plain = TestApp::new().await;
    let kim = plain.db.user("Kim").await;
    let me = plain
        .get_as("/api/v1/me", &plain.db.session(kim.id).await)
        .await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.text());
    let me = me.value();
    assert!(me.as_object().unwrap().contains_key("account_url"), "{me}");
    assert!(me["account_url"].is_null(), "{me}");
}

// ---------------------------------------------------------------------------
// Invites
// ---------------------------------------------------------------------------

/// Joins with an invite's URL as the app does.
async fn join(app: &TestApp, url: &str) -> TestResponse {
    let code = url
        .strip_prefix(&format!("{APP_ORIGIN}/invite/"))
        .expect("an invite URL");
    app.send(
        Method::POST,
        "/api/v1/auth/invite",
        None,
        Some(&json!({ "code": code, "device_name": "Sam's iPhone", "platform": "ios" })),
    )
    .await
}

async fn invite(app: &TestApp, admin_token: &str, body: Value) -> Value {
    let created = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(admin_token),
            Some(&body),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    created.value()
}

async fn invite_state(app: &TestApp, admin_token: &str, invite: &Value) -> Value {
    let status = app
        .get_as(
            &format!("/api/v1/invites/{}", invite["id"].as_str().unwrap()),
            admin_token,
        )
        .await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.text());
    status.value()["state"].clone()
}

#[tokio::test]
async fn an_invite_brings_in_a_new_person_once() {
    // No Pocket ID anywhere: an invite needs nothing but Thuis.
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let admin_token = app.db.session(walid.id).await;
    let house = app.db.shared_space("House").await;
    let member = app.db.user("Member").await;
    let member_token = app.db.session(member.id).await;

    let body = json!({
        "display_name": "Sam",
        "locale": "en",
        "spaces": [{ "space_id": house, "role": "editor" }],
    });
    let refused = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&member_token),
            Some(&body),
        )
        .await;
    assert_problem(&refused, StatusCode::FORBIDDEN, "forbidden");

    let created = invite(&app, &admin_token, body).await;
    let url = created["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with("http://thuis.test/invite/thuis_i_"),
        "{url}"
    );
    assert_eq!(created["new_person"], true);
    let sam_id: Uuid = created["user_id"].as_str().unwrap().parse().unwrap();
    let invite_path = format!("/api/v1/invites/{}", created["id"].as_str().unwrap());

    // The QR code shows the URL; only the admin sees it, the list and how
    // the invite is going.
    let qr = app
        .get_as(created["qr_svg_url"].as_str().unwrap(), &admin_token)
        .await;
    assert_eq!(qr.status, StatusCode::OK);
    assert_eq!(qr.header("content-type"), Some("image/svg+xml"));
    assert!(qr.text().contains("<svg"));
    let list = app.get_as("/api/v1/invites", &admin_token).await.value();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["display_name"], "Sam");
    for path in [
        created["qr_svg_url"].as_str().unwrap(),
        "/api/v1/invites",
        &invite_path,
    ] {
        let r = app.get_as(path, &member_token).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(invite_state(&app, &admin_token, &created).await, "open");

    // The camera opens the page: it opens the app and uses nothing up.
    for _ in 0..2 {
        let page = app.get(url.strip_prefix(APP_ORIGIN).unwrap()).await;
        assert_page(&page, StatusCode::OK, "You are invited to Thuis");
        let link = url.replace("http://thuis.test/", "thuis://");
        assert!(
            page.text().contains(&format!("href=\"{link}\"")),
            "{}",
            page.text()
        );
        assert!(set_cookies(&page).is_empty());
    }

    let joined = join(&app, &url).await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.text());
    assert_eq!(joined.header("cache-control"), Some("no-store"));
    let joined = joined.value();
    assert_eq!(joined["token_type"], "Bearer");
    assert_eq!(joined["user"]["id"], sam_id.to_string());
    assert_eq!(joined["user"]["display_name"], "Sam");
    assert_eq!(joined["user"]["is_admin"], false);
    let sam_token = joined["token"].as_str().unwrap();
    let me = app.get_as("/api/v1/me", sam_token).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.text());
    let me = me.value();
    assert_eq!(me["session"]["kind"], "app");
    let shared: Vec<&Value> = me["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["kind"] == "shared")
        .collect();
    assert_eq!(shared.len(), 1, "{me}");
    assert_eq!(shared[0]["role"], "editor");
    let sessions = app.get_as("/api/v1/sessions", sam_token).await.value();
    assert_eq!(sessions["items"][0]["device_name"], "Sam's iPhone");
    assert_eq!(sessions["items"][0]["platform"], "ios");

    let mut conn = app.db.superuser_connection().await;
    let status: String = sqlx::query_scalar("SELECT status FROM core.users WHERE id = $1")
        .bind(sam_id)
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(status, "active");
    let (kind, data): (String, Value) =
        sqlx::query_as("SELECT kind, data FROM core.notifications WHERE user_id = $1")
            .bind(walid.id)
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(kind, "identity.person_joined");
    assert_eq!(data["name"], "Sam");
    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM core.audit_log ORDER BY at, action")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    assert!(actions.contains(&"identity.invite.created".to_owned()));
    assert!(actions.contains(&"identity.invite.redeemed".to_owned()));

    // Used: the code, the page, the QR code and the list are done with it.
    assert_eq!(invite_state(&app, &admin_token, &created).await, "used");
    let again = join(&app, &url).await;
    assert_problem(&again, StatusCode::NOT_FOUND, "not_found");
    assert_eq!(again.value()["reason"], "identity.invite_invalid");
    let page = app.get(url.strip_prefix(APP_ORIGIN).unwrap()).await;
    assert_page(&page, StatusCode::GONE, "This invite no longer works");
    let qr = app
        .get_as(&format!("{invite_path}/qr.svg"), &admin_token)
        .await;
    assert_eq!(qr.status, StatusCode::NOT_FOUND);
    let list = app.get_as("/api/v1/invites", &admin_token).await.value();
    assert_eq!(list["items"].as_array().unwrap().len(), 0);
}

/// App builds up to 20 open an invite in a web sheet and then swap a code:
/// they get in the same way, also when the server has Pocket ID.
#[tokio::test]
async fn older_apps_join_through_their_web_sheet() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    let admin_token = app.db.session(walid.id).await;
    let made = invite(&app, &admin_token, json!({ "display_name": "Sam" })).await;
    let url = made["url"].as_str().unwrap();

    // Parameters that are not right use nothing up.
    let bad = app
        .get(&format!(
            "{}?client=app&redirect_uri=evil%3A%2F%2Fx",
            url.strip_prefix(APP_ORIGIN).unwrap()
        ))
        .await;
    assert_page(&bad, StatusCode::BAD_REQUEST, "not right");

    let mut browser = Browser::new(&app, &oidc);
    let (verifier, challenge) = pkce_pair();
    let open = format!("{url}?{}", app_login_query(&challenge, "st"));
    let done = browser.get(&open).await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.text());
    let to = location(&done).to_owned();
    assert!(to.starts_with("thuis://auth/callback?"), "{to}");
    assert_eq!(query_param(&to, "state").as_deref(), Some("st"));
    let swapped = swap(&app, &query_param(&to, "code").unwrap(), &verifier).await;
    assert_eq!(swapped.status, StatusCode::OK, "{}", swapped.text());
    assert_eq!(swapped.value()["user"]["display_name"], "Sam");

    // Used: the app hears why, on its own redirect.
    let again = browser.get(&open).await;
    let to = location(&again);
    assert!(to.starts_with("thuis://auth/callback?"), "{to}");
    assert_eq!(query_param(to, "error").as_deref(), Some("invite_invalid"));
    assert_eq!(query_param(to, "state").as_deref(), Some("st"));
}

/// A new phone, or one that was signed out: the admin shows a QR code for
/// that person. How the first admin gets in after `thuis admin create-user`
/// as well.
#[tokio::test]
async fn an_invite_signs_an_existing_person_in_on_another_phone() {
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let make = || async {
        let mut tx = app.db.system().begin().await.unwrap();
        let invite = invites::create(
            &mut tx,
            APP_ORIGIN,
            SYSTEM_USER_ID,
            &Invitee::Existing { user_id: walid.id },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        invite
    };
    let first = make().await;
    assert!(!first.new_person);
    let joined = join(&app, &first.url).await;
    assert_eq!(joined.status, StatusCode::OK, "{}", joined.text());
    let joined = joined.value();
    assert_eq!(joined["user"]["id"], walid.id.to_string());
    assert_eq!(joined["user"]["is_admin"], true);
    // Nobody joined: no notification.
    let mut conn = app.db.superuser_connection().await;
    let told: i64 = sqlx::query_scalar("SELECT count(*) FROM core.notifications")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(told, 0);

    // A new invite for the same person replaces open ones; the phone that
    // is in stays in.
    let second = make().await;
    let third = make().await;
    let gone = join(&app, &second.url).await;
    assert_problem(&gone, StatusCode::NOT_FOUND, "not_found");
    assert_eq!(join(&app, &third.url).await.status, StatusCode::OK);
    let me = app
        .get_as("/api/v1/me", joined["token"].as_str().unwrap())
        .await;
    assert_eq!(me.status, StatusCode::OK);
}

#[tokio::test]
async fn expired_revoked_and_garbage_invites_do_not_work() {
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let admin_token = app.db.session(walid.id).await;
    let kid = json!({ "display_name": "Kid" });
    let mut conn = app.db.superuser_connection().await;
    let refused = |url: String| {
        let app = &app;
        async move {
            let r = join(app, &url).await;
            assert_problem(&r, StatusCode::NOT_FOUND, "not_found");
            assert_eq!(r.value()["reason"], "identity.invite_invalid");
            let page = app.get(url.strip_prefix(APP_ORIGIN).unwrap()).await;
            assert_page(&page, StatusCode::GONE, "no longer works");
            // Nothing to try again: ask for a new one.
            assert!(!page.text().contains("href"), "{}", page.text());
        }
    };

    let expired = invite(&app, &admin_token, kid.clone()).await;
    sqlx::query("UPDATE core.invites SET expires_at = now() - interval '1 second'")
        .execute(&mut conn)
        .await
        .unwrap();
    refused(expired["url"].as_str().unwrap().to_owned()).await;
    assert_eq!(invite_state(&app, &admin_token, &expired).await, "expired");

    let revoked = invite(&app, &admin_token, kid.clone()).await;
    let revoke = || async {
        app.send(
            Method::DELETE,
            &format!("/api/v1/invites/{}", revoked["id"].as_str().unwrap()),
            Some(&admin_token),
            None::<&()>,
        )
        .await
    };
    assert_eq!(revoke().await.status, StatusCode::NO_CONTENT);
    refused(revoked["url"].as_str().unwrap().to_owned()).await;
    assert_eq!(invite_state(&app, &admin_token, &revoked).await, "revoked");
    assert_problem(&revoke().await, StatusCode::NOT_FOUND, "not_found");

    // Its person was switched off.
    let off = invite(&app, &admin_token, kid).await;
    let person: Uuid = off["user_id"].as_str().unwrap().parse().unwrap();
    app.db.set_status(person, "disabled").await;
    refused(off["url"].as_str().unwrap().to_owned()).await;
    assert_eq!(invite_state(&app, &admin_token, &off).await, "revoked");

    // Garbage, and codes of another kind.
    for code in ["nope", "thuis_i_..%2F..%2Fetc"] {
        let page = app.get(&format!("/invite/{code}")).await;
        assert_eq!(page.status, StatusCode::GONE, "{code}");
    }
    let mut tx = app.db.system().begin().await.unwrap();
    let link = invites::create_login_link(&mut tx, APP_ORIGIN, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for code in ["", "nope", link.code.expose()] {
        let r = join(&app, &format!("{APP_ORIGIN}/invite/{code}")).await;
        assert_problem(&r, StatusCode::NOT_FOUND, "not_found");
    }

    // Bad requests.
    for body in [
        json!({ "display_name": "X", "user_id": walid.id }),
        json!({
            "display_name": "X",
            "spaces": [{ "space_id": walid.personal_space, "role": "viewer" }],
        }),
    ] {
        let r = app
            .send(
                Method::POST,
                "/api/v1/invites",
                Some(&admin_token),
                Some(&body),
            )
            .await;
        assert_problem(&r, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
}

#[tokio::test]
async fn two_phones_scanning_one_invite_at_once_only_one_gets_in() {
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let admin_token = app.db.session(walid.id).await;
    let made = invite(&app, &admin_token, json!({ "display_name": "Sam" })).await;
    let url = made["url"].as_str().unwrap();

    let (a, b, c) = tokio::join!(join(&app, url), join(&app, url), join(&app, url));
    let mut statuses = [a.status, b.status, c.status];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::NOT_FOUND, StatusCode::NOT_FOUND]
    );
    let sam: Uuid = made["user_id"].as_str().unwrap().parse().unwrap();
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM core.sessions WHERE user_id = $1")
        .bind(sam)
        .fetch_one(&mut app.db.superuser_connection().await)
        .await
        .unwrap();
    assert_eq!(sessions, 1);
}

// ---------------------------------------------------------------------------
// The console's QR code, approved from the phone
// ---------------------------------------------------------------------------

const SIGN_IN: &str = "/admin/sign-in?next=%2Fadmin%2Fpeople";
const BROWSER_COOKIE: &str = "__Host-thuis_browser";
const CHROME: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

/// The value of `name="<name>" value="..."` in a page.
fn field(html: &str, name: &str) -> String {
    let (_, rest) = html
        .split_once(&format!("name=\"{name}\" value=\""))
        .unwrap_or_else(|| panic!("no field {name}: {html}"));
    rest.split('"').next().unwrap().to_owned()
}

/// The code in the QR code of the sign-in page. A test cannot scan: it
/// draws the QR code of each code it tries, so the kernel hands it over.
async fn ask(app: &TestApp, browser: &mut Browser<'_>) -> (Uuid, String) {
    let page = browser
        .get_with_headers(SIGN_IN, &[("user-agent", CHROME)])
        .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text());
    let html = page.text();
    assert!(html.contains("data:image/svg+xml;base64,"), "{html}");
    assert_eq!(field(&html, "next"), "/admin/people");
    // The same browser asks through the kernel, to learn the code.
    let secret = browser.cookie(BROWSER_COOKIE).expect("browser cookie");
    let identity = app
        .state()
        .services()
        .require::<identity::Identity>()
        .unwrap();
    let asked = identity.ask_browser_sign_in(secret, CHROME).unwrap();
    let code = asked.url.strip_prefix("http://thuis.test/sign-in/");
    (asked.id, code.expect("a sign-in URL").to_owned())
}

async fn wait(browser: &mut Browser<'_>, id: Uuid, htmx: bool) -> TestResponse {
    let mut headers = vec![("origin", APP_ORIGIN), ("user-agent", CHROME)];
    if htmx {
        headers.push(("hx-request", "true"));
    }
    browser
        .post_form(
            "/admin/sign-in/wait",
            &format!("id={id}&next=%2Fadmin%2Fpeople"),
            &headers,
        )
        .await
}

async fn phone(app: &TestApp, token: &str, what: &str, code: &str) -> TestResponse {
    app.send(
        Method::POST,
        &format!("/api/v1/auth/browser-sign-in/{what}"),
        Some(token),
        Some(&json!({ "code": code })),
    )
    .await
}

#[tokio::test]
async fn the_admin_signs_a_browser_in_from_their_phone() {
    let oidc = MockOidc::start().await;
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let phone_token = app.db.session(walid.id).await;
    let mut browser = Browser::new(&app, &oidc);
    let (id, code) = ask(&app, &mut browser).await;

    // Nothing yet.
    let r = wait(&mut browser, id, true).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    assert_eq!(r.header("hx-redirect"), None);

    // The camera's page opens the app.
    let page = app.get(&format!("/sign-in/{code}")).await;
    assert_page(&page, StatusCode::OK, "Sign in on your computer");
    assert!(
        page.text()
            .contains(&format!("href=\"thuis://sign-in/{code}\""))
    );
    let page = app.get("/sign-in/nope").await;
    assert_page(&page, StatusCode::GONE, "does not work");

    let looked = phone(&app, &phone_token, "look", &code).await;
    assert_eq!(looked.status, StatusCode::OK, "{}", looked.text());
    assert_eq!(looked.value()["browser"], "Chrome on Mac");
    let approved = phone(&app, &phone_token, "approve", &code).await;
    assert_eq!(
        approved.status,
        StatusCode::NO_CONTENT,
        "{}",
        approved.text()
    );
    // Once.
    let again = phone(&app, &phone_token, "approve", &code).await;
    assert_problem(&again, StatusCode::NOT_FOUND, "not_found");
    assert_eq!(again.value()["reason"], "identity.browser_sign_in_gone");

    // Another browser that knows the id gets a QR code of its own, no
    // session; a post from another site gets nothing.
    let mut other = Browser::new(&app, &oidc);
    let _ = ask(&app, &mut other).await;
    let r = wait(&mut other, id, true).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text().contains("data:image/svg+xml"), "{}", r.text());
    assert!(other.cookie(SESSION_COOKIE).is_none());
    let evil = browser
        .post_form(
            "/admin/sign-in/wait",
            &format!("id={id}"),
            &[("origin", "https://evil.example"), ("hx-request", "true")],
        )
        .await;
    assert_eq!(evil.status, StatusCode::FORBIDDEN);
    assert!(browser.cookie(SESSION_COOKIE).is_none());

    // The browser that asked is in, on the page it wanted.
    let r = wait(&mut browser, id, true).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    assert_eq!(r.header("hx-redirect"), Some("/admin/people"));
    let token = browser.cookie(SESSION_COOKIE).unwrap().to_owned();
    let people = app.console_get("/admin/people", &token).await;
    assert_eq!(people.status, StatusCode::OK);
    let sessions = app.get_as("/api/v1/sessions", &phone_token).await.value();
    assert!(
        sessions["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["kind"] == "web" && s["device_name"] == "Chrome on Mac"),
        "{sessions}"
    );
    let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM core.audit_log ORDER BY at")
        .fetch_all(&mut app.db.superuser_connection().await)
        .await
        .unwrap();
    assert_eq!(
        actions,
        [
            "identity.browser_sign_in.approved",
            "identity.browser_sign_in.used"
        ]
    );
}

#[tokio::test]
async fn only_the_admins_app_approves_a_browser() {
    let oidc = MockOidc::start().await;
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let sam = app.db.user("Sam").await;
    let mut browser = Browser::new(&app, &oidc);
    let (id, code) = ask(&app, &mut browser).await;

    // Not someone else in the house, not nobody, and not a console session
    // (it could renew itself for ever).
    let sam_token = app.db.session(sam.id).await;
    let web = app.db.session_of_kind(walid.id, SessionKind::Web).await;
    let csrf = thuis_testkit::areas::console::csrf_token(&web);
    for what in ["look", "approve"] {
        let r = phone(&app, &sam_token, what, &code).await;
        assert_problem(&r, StatusCode::FORBIDDEN, "forbidden");
        let r = phone(&app, "thuis_s_madeup", what, &code).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        let r = with_cookie(
            &app,
            Method::POST,
            &format!("/api/v1/auth/browser-sign-in/{what}"),
            &web,
            &[("origin", APP_ORIGIN), ("x-csrf-token", &csrf)],
            Some(json!({ "code": code })),
        )
        .await;
        assert_problem(&r, StatusCode::FORBIDDEN, "forbidden");
    }
    assert_eq!(
        wait(&mut browser, id, true).await.header("hx-redirect"),
        None
    );

    // Approved, but no longer the admin by the time the page asks.
    let phone_token = app.db.session(walid.id).await;
    let r = phone(&app, &phone_token, "approve", &code).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    app.db.set_status(walid.id, "disabled").await;
    let r = wait(&mut browser, id, true).await;
    assert_eq!(r.header("hx-redirect"), None);
    assert!(browser.cookie(SESSION_COOKIE).is_none());
}

#[tokio::test]
async fn the_sign_in_page_works_without_javascript_and_keeps_two_tabs_apart() {
    let oidc = MockOidc::start().await;
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let phone_token = app.db.session(walid.id).await;
    let mut browser = Browser::new(&app, &oidc);
    let (first, first_code) = ask(&app, &mut browser).await;
    let cookie = browser.cookie(BROWSER_COOKIE).unwrap().to_owned();
    // A second tab: the same browser, another code; the first still works.
    let (second, _) = ask(&app, &mut browser).await;
    assert_ne!(first, second);
    assert_eq!(browser.cookie(BROWSER_COOKIE), Some(cookie.as_str()));

    // The button before approving: the page again.
    let r = wait(&mut browser, first, false).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), SIGN_IN);
    let r = phone(&app, &phone_token, "approve", &first_code).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = wait(&mut browser, first, false).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), "/admin/people");
    assert!(browser.cookie(SESSION_COOKIE).is_some());

    // A browser that keeps no cookies is told to reload, once.
    let mut forgetful = Browser::new(&app, &oidc);
    let r = wait(&mut forgetful, second, true).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text().contains("Reload this page"), "{}", r.text());
    assert!(!r.text().contains("hx-trigger"), "{}", r.text());
}

// ---------------------------------------------------------------------------
// Login links
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_login_link_opens_one_console_session() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;

    let mut tx = app.db.system().begin().await.unwrap();
    let link = invites::create_login_link(&mut tx, APP_ORIGIN, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(link.user_id, walid.id);
    let path = link.url.strip_prefix(APP_ORIGIN).unwrap().to_owned();
    assert!(path.starts_with("/auth/link/thuis_l_"));

    let mut browser = Browser::new(&app, &oidc);
    // A link preview (GET) does not use it up.
    for _ in 0..2 {
        let page = browser.get(&path).await;
        assert_page(&page, StatusCode::OK, "Sign in to Thuis");
        assert!(page.text().contains("<form method=\"post\">"));
    }
    // A post from another site, or without origin, is refused.
    let blocked = browser.post_form(&path, "", &[]).await;
    assert_page(&blocked, StatusCode::FORBIDDEN, "blocked");
    let blocked = browser
        .post_form(&path, "", &[("origin", "https://evil.example")])
        .await;
    assert_page(&blocked, StatusCode::FORBIDDEN, "blocked");

    let used = browser
        .post_form(&path, "", &[("origin", APP_ORIGIN)])
        .await;
    // A page that goes on by itself, not a redirect: a redirect after a
    // form may not leave our origin, and Cloudflare Access is elsewhere.
    assert_page(&used, StatusCode::OK, "You are signed in");
    assert!(
        used.text().contains("content=\"0;url=/\""),
        "{}",
        used.text()
    );
    let token = browser.cookie(SESSION_COOKIE).unwrap().to_owned();
    let me = app.get_with_cookie("/api/v1/me", &token).await;
    assert_eq!(me.value()["user"]["id"], walid.id.to_string());

    let again = browser
        .post_form(&path, "", &[("origin", APP_ORIGIN)])
        .await;
    assert_page(&again, StatusCode::GONE, "This link no longer works");
    assert_page(
        &browser.get(&path).await,
        StatusCode::GONE,
        "no longer works",
    );

    // Several admins: the command asks which one.
    let _second = app.db.admin("Second").await;
    let mut tx = app.db.system().begin().await.unwrap();
    let err = invites::create_login_link(&mut tx, APP_ORIGIN, None)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("--user"), "{err}");
}

// ---------------------------------------------------------------------------
// CSRF, sign-out, sessions
// ---------------------------------------------------------------------------

#[tokio::test]
async fn cookie_writes_need_our_origin_and_the_csrf_token() {
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let token = app.db.session_of_kind(walid.id, SessionKind::Web).await;

    let csrf = app.get_with_cookie("/api/v1/auth/csrf", &token).await;
    assert_eq!(csrf.status, StatusCode::OK);
    assert_eq!(csrf.header("cache-control"), Some("no-store"));
    let csrf = csrf.value()["csrf_token"].as_str().unwrap().to_owned();
    assert!(csrf.starts_with("thuis_x_"));

    let post = |headers: Vec<(&'static str, String)>| {
        let app = &app;
        let token = token.clone();
        async move {
            let refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
            with_cookie(
                app,
                Method::POST,
                "/api/v1/invites",
                &token,
                &refs,
                Some(json!({ "display_name": "Sam" })),
            )
            .await
        }
    };
    // No token, no origin.
    assert_problem(&post(vec![]).await, StatusCode::FORBIDDEN, "forbidden");
    // Origin but no token.
    assert_problem(
        &post(vec![("origin", APP_ORIGIN.into())]).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    // Token but another site.
    assert_problem(
        &post(vec![
            ("origin", "https://evil.example".into()),
            ("x-csrf-token", csrf.clone()),
        ])
        .await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    // Token of another session.
    let other = app.db.session_of_kind(walid.id, SessionKind::Web).await;
    let other_csrf = identity::csrf::token_for(&other);
    assert_problem(
        &post(vec![
            ("origin", APP_ORIGIN.into()),
            ("x-csrf-token", other_csrf),
        ])
        .await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    // Right token, our origin (or our Referer).
    let ok = post(vec![
        ("origin", APP_ORIGIN.into()),
        ("x-csrf-token", csrf.clone()),
    ])
    .await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.text());
    let ok = post(vec![
        ("referer", format!("{APP_ORIGIN}/console/people")),
        ("x-csrf-token", csrf.clone()),
    ])
    .await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.text());
    // Reads need no token.
    assert_eq!(
        app.get_with_cookie("/api/v1/invites", &token).await.status,
        StatusCode::OK
    );
    // Bearer requests are exempt.
    let bearer = app.db.session(walid.id).await;
    let created = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&bearer),
            Some(&json!({ "display_name": "Kid" })),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);

    // Sign out with the cookie: session ended, cookie removed.
    let out = with_cookie(
        &app,
        Method::POST,
        "/api/v1/auth/logout",
        &token,
        &[("origin", APP_ORIGIN), ("x-csrf-token", &csrf)],
        None,
    )
    .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert!(set_cookies(&out)[0].starts_with("__Host-thuis_session=; Path=/; Max-Age=0"));
    assert_eq!(
        app.get_with_cookie("/api/v1/me", &token).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn the_sign_out_form_works_without_javascript() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    let token = app.db.session_of_kind(walid.id, SessionKind::Web).await;
    let csrf = identity::csrf::token_for(&token);

    let form = |body: String, origin: &'static str| {
        let app = &app;
        let token = token.clone();
        async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri("/auth/logout")
                .header(header::COOKIE, format!("{SESSION_COOKIE}={token}"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header("origin", origin)
                .body(axum::body::Body::from(body))
                .unwrap();
            app.request(request).await
        }
    };
    let missing = form(String::new(), APP_ORIGIN).await;
    assert_problem(&missing, StatusCode::FORBIDDEN, "forbidden");
    let foreign = form(format!("_csrf={csrf}"), "https://evil.example").await;
    assert_problem(&foreign, StatusCode::FORBIDDEN, "forbidden");
    let ok = form(format!("_csrf={csrf}"), APP_ORIGIN).await;
    assert_eq!(ok.status, StatusCode::SEE_OTHER, "{}", ok.text());
    assert_eq!(location(&ok), "/");
    assert!(set_cookies(&ok)[0].contains("Max-Age=0"));
    assert_eq!(
        app.get_with_cookie("/api/v1/me", &token).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn people_see_and_end_their_own_sessions_and_the_admin_anyones() {
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let sam = app.db.user("Sam").await;
    let kim = app.db.user("Kim").await;
    let sam_phone = app.db.session(sam.id).await;
    let sam_ipad = app.db.session(sam.id).await;
    let kim_phone = app.db.session(kim.id).await;
    let admin = app.db.session(walid.id).await;

    let own = app.get_as("/api/v1/sessions", &sam_phone).await.value();
    let items = own["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(
        items.iter().filter(|s| s["current"] == true).count(),
        1,
        "{own}"
    );
    let ipad_id = items.iter().find(|s| s["current"] == false).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Someone else's list: admin only.
    let path = format!("/api/v1/sessions?user_id={}", sam.id);
    assert_problem(
        &app.get_as(&path, &kim_phone).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    );
    let seen = app.get_as(&path, &admin).await.value();
    assert_eq!(seen["items"].as_array().unwrap().len(), 2);
    let paged = app.get_as(&format!("{path}&limit=1"), &admin).await.value();
    assert_eq!(paged["items"].as_array().unwrap().len(), 1);
    assert!(paged["next_after"].is_string());

    // Kim cannot end Sam's session (it does not exist for her).
    let denied = app
        .send(
            Method::DELETE,
            &format!("/api/v1/sessions/{ipad_id}"),
            Some(&kim_phone),
            None::<&()>,
        )
        .await;
    assert_problem(&denied, StatusCode::NOT_FOUND, "not_found");

    // Sam signs his iPad out from his phone.
    let ended = app
        .send(
            Method::DELETE,
            &format!("/api/v1/sessions/{ipad_id}"),
            Some(&sam_phone),
            None::<&()>,
        )
        .await;
    assert_eq!(ended.status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.get_as("/api/v1/me", &sam_ipad).await.status,
        StatusCode::UNAUTHORIZED
    );
    // Twice is fine.
    let twice = app
        .send(
            Method::DELETE,
            &format!("/api/v1/sessions/{ipad_id}"),
            Some(&sam_phone),
            None::<&()>,
        )
        .await;
    assert_eq!(twice.status, StatusCode::NO_CONTENT);

    // The admin ends Kim's session; the audit log says so.
    let kim_session = app
        .get_as(&format!("/api/v1/sessions?user_id={}", kim.id), &admin)
        .await
        .value()["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ended = app
        .send(
            Method::DELETE,
            &format!("/api/v1/sessions/{kim_session}"),
            Some(&admin),
            None::<&()>,
        )
        .await;
    assert_eq!(ended.status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.get_as("/api/v1/me", &kim_phone).await.status,
        StatusCode::UNAUTHORIZED
    );
    let mut conn = app.db.superuser_connection().await;
    let via_admin: bool = sqlx::query_scalar(
        "SELECT via_admin FROM core.audit_log WHERE action = 'identity.session.revoked' \
         AND entity_id = $1",
    )
    .bind(Uuid::parse_str(&kim_session).unwrap())
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert!(via_admin);

    let missing = app
        .send(
            Method::DELETE,
            &format!("/api/v1/sessions/{}", Uuid::now_v7()),
            Some(&admin),
            None::<&()>,
        )
        .await;
    assert_problem(&missing, StatusCode::NOT_FOUND, "not_found");

    // Bearer sign-out ends the session.
    let out = app
        .send(
            Method::POST,
            "/api/v1/auth/logout",
            Some(&sam_phone),
            None::<&()>,
        )
        .await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert!(out.header("set-cookie").is_none());
    assert_eq!(
        app.get_as("/api/v1/me", &sam_phone).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn app_sessions_register_their_push_token() {
    let app = TestApp::new().await;
    let sam = app.db.user("Sam").await;
    let phone = app.db.session(sam.id).await;
    let token = "a".repeat(64);

    let put = |session: String, body: Value| {
        let app = &app;
        async move {
            app.send(
                Method::PUT,
                "/api/v1/sessions/current/push",
                Some(&session),
                Some(&body),
            )
            .await
        }
    };
    let saved = put(
        phone.clone(),
        json!({ "apns_token": token.to_uppercase(), "environment": "sandbox" }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.text());
    let mut tx = app.db.system().begin().await.unwrap();
    let targets = session::push_targets(&mut tx, sam.id).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].apns_token, token);
    assert_eq!(targets[0].environment, ApnsEnvironment::Sandbox);
    let listed = app.get_as("/api/v1/sessions", &phone).await.value();
    assert_eq!(listed["items"][0]["push_enabled"], true);

    let bad = put(phone.clone(), json!({ "apns_token": "not hex" })).await;
    assert_problem(&bad, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // The device changed hands: the token moves to the new session.
    let kim = app.db.user("Kim").await;
    let kims_phone = app.db.session(kim.id).await;
    let moved = put(kims_phone.clone(), json!({ "apns_token": token })).await;
    assert_eq!(moved.status, StatusCode::NO_CONTENT);
    let mut tx = app.db.system().begin().await.unwrap();
    assert!(
        session::push_targets(&mut tx, sam.id)
            .await
            .unwrap()
            .is_empty()
    );
    let kims = session::push_targets(&mut tx, kim.id).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(kims[0].environment, ApnsEnvironment::Production);

    // null stops pushes; signing out does too.
    let cleared = put(kims_phone.clone(), json!({ "apns_token": null })).await;
    assert_eq!(cleared.status, StatusCode::NO_CONTENT);
    put(kims_phone.clone(), json!({ "apns_token": token })).await;
    app.send(
        Method::POST,
        "/api/v1/auth/logout",
        Some(&kims_phone),
        None::<&()>,
    )
    .await;
    let mut tx = app.db.system().begin().await.unwrap();
    assert!(
        session::push_targets(&mut tx, kim.id)
            .await
            .unwrap()
            .is_empty()
    );
    tx.commit().await.unwrap();

    // Web sessions do not receive pushes.
    let web = app.db.session_of_kind(sam.id, SessionKind::Web).await;
    let csrf = identity::csrf::token_for(&web);
    let refused = with_cookie(
        &app,
        Method::PUT,
        "/api/v1/sessions/current/push",
        &web,
        &[("origin", APP_ORIGIN), ("x-csrf-token", &csrf)],
        Some(json!({ "apns_token": token })),
    )
    .await;
    assert_problem(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
}

// ---------------------------------------------------------------------------
// Agents, rate limits, keys, housekeeping
// ---------------------------------------------------------------------------

#[tokio::test]
async fn agent_tokens_hold_only_their_scopes() {
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let sam = app.db.user("Sam").await;

    let mut tx = app.db.system().begin().await.unwrap();
    let agent = agents::create(
        &mut tx,
        &agents::NewAgent {
            name: "Print agent",
            scopes: &["printing.agent"],
            user_id: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(agent.user_id, walid.id);
    let token = agent.session.token.expose().to_owned();
    assert!(agent.session.expires_at.is_none());

    // Not a person: /me and the admin routes refuse it.
    let me = app.get_as("/api/v1/me", &token).await;
    assert_problem(&me, StatusCode::FORBIDDEN, "forbidden");
    let invites = app.get_as("/api/v1/invites", &token).await;
    assert_problem(&invites, StatusCode::FORBIDDEN, "forbidden");
    let actor = session::authenticate(&app.db.system(), &token)
        .await
        .unwrap()
        .unwrap();
    assert!(!actor.is_admin());
    assert!(actor.has_permission("printing.agent"));
    assert!(!actor.has_permission("system.backup_report"));

    // Listed with the admin's sessions, revocable there.
    let admin = app.db.session(walid.id).await;
    let listed = app.get_as("/api/v1/sessions", &admin).await.value();
    let row = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "agent")
        .unwrap()
        .clone();
    assert_eq!(row["device_name"], "Print agent");
    assert_eq!(row["scopes"], json!(["printing.agent"]));

    let mut tx = app.db.system().begin().await.unwrap();
    for (scopes, user) in [
        (&["inventory.read"][..], None),
        (&[][..], None),
        (&["printing.agent"][..], Some(sam.id)),
    ] {
        let refused = agents::create(
            &mut tx,
            &agents::NewAgent {
                name: "x",
                scopes,
                user_id: user,
            },
        )
        .await;
        assert!(refused.is_err(), "{scopes:?}");
    }
    tx.rollback().await.unwrap();
    // A person who holds the permission may own one.
    app.db.grant_permission(sam.id, "printing.agent").await;
    let mut tx = app.db.system().begin().await.unwrap();
    agents::create(
        &mut tx,
        &agents::NewAgent {
            name: "Sam's printer",
            scopes: &["printing.agent"],
            user_id: Some(sam.id),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// `thuis admin app-session`: the session `POST /api/v1/auth/token` makes,
/// for an active person whether or not they ever signed in with Pocket ID.
#[tokio::test]
async fn app_sessions_from_the_command_line_are_the_ones_sign_in_makes() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    let sam = app.db.user("Sam").await;
    app.db.bind_subject(sam.id, "sub-sam").await;
    // Made with `thuis admin create-user`: active, never signed in.
    let dev = app.db.user("Dev Returns").await;

    // Sam signs in on the iPhone, as a reference.
    oidc.sign_in_as("sub-sam");
    let mut browser = Browser::new(&app, &oidc);
    let (verifier, challenge) = pkce_pair();
    let to = app_redirect(&mut browser, &challenge, "st").await;
    let swapped = swap(&app, &query_param(&to, "code").unwrap(), &verifier).await;
    assert_eq!(swapped.status, StatusCode::OK, "{}", swapped.text());
    let signed_in: Uuid = swapped.value()["session_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let mint = |user_id: Uuid, device_name: Option<&'static str>| {
        let db = app.db.system();
        async move {
            let mut tx = db.begin().await.unwrap();
            let minted = identity::app_sessions::mint(
                &mut tx,
                &identity::app_sessions::NewAppSession {
                    user_id,
                    device_name,
                },
            )
            .await;
            tx.commit().await.unwrap();
            minted
        }
    };
    let for_sam = mint(sam.id, Some("  Dev iPhone\u{7}  ")).await.unwrap();
    let for_dev = mint(dev.id, None).await.unwrap();
    assert_eq!(for_dev.display_name, "Dev Returns");
    assert_eq!(for_dev.user_id, dev.id);

    // The same kind of row as a sign-in's: an app session without scopes
    // that slides 90 days after its last use.
    let mut conn = app.db.superuser_connection().await;
    let shape = "SELECT kind, scopes, idle_timeout_seconds, max_expires_at IS NULL, \
                        expires_at BETWEEN now() + interval '90 days' - interval '1 minute' \
                                       AND now() + interval '90 days', revoked_at IS NULL \
                 FROM core.sessions WHERE id = $1";
    type Shape = (String, Vec<String>, Option<i32>, bool, bool, bool);
    let reference: Shape = sqlx::query_as(shape)
        .bind(signed_in)
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        reference,
        ("app".into(), vec![], Some(90 * 24 * 3600), true, true, true)
    );
    for minted in [&for_sam, &for_dev] {
        let row: Shape = sqlx::query_as(shape)
            .bind(minted.session.id)
            .fetch_one(&mut conn)
            .await
            .unwrap();
        assert_eq!(row, reference);
    }

    // The tokens work as bearer sessions (and only as bearer).
    for (minted, person) in [(&for_sam, sam.id), (&for_dev, dev.id)] {
        let token = minted.session.token.expose();
        assert!(token.starts_with("thuis_s_"));
        let me = app.get_as("/api/v1/me", token).await;
        assert_eq!(me.status, StatusCode::OK, "{}", me.text());
        assert_eq!(me.value()["user"]["id"], person.to_string());
        assert_eq!(me.value()["session"]["kind"], "app");
        assert_eq!(
            app.get_with_cookie("/api/v1/me", token).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    // Listed with the person's devices under the cleaned name.
    let listed = app
        .get_as("/api/v1/sessions", for_sam.session.token.expose())
        .await
        .value();
    let row = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == for_sam.session.id.to_string())
        .unwrap()
        .clone();
    assert_eq!(row["device_name"], "Dev iPhone");
    assert_eq!(row["kind"], "app");
    assert!(row["platform"].is_null());

    // One audit row each, by the system identity from the command line;
    // never the token.
    let audited: Vec<(Uuid, Option<Uuid>, Value)> = sqlx::query_as(
        "SELECT entity_id, actor_id, details FROM core.audit_log \
         WHERE action = 'identity.app_session.created' ORDER BY at",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    assert_eq!(audited.len(), 2);
    assert_eq!(audited[0].0, for_sam.session.id);
    assert_eq!(audited[0].1, Some(SYSTEM_USER_ID));
    assert_eq!(
        audited[0].2,
        json!({"user_id": sam.id, "device_name": "Dev iPhone", "via": "command_line"})
    );
    assert_eq!(audited[1].2["device_name"], Value::Null);
    let all_details: Vec<Value> = sqlx::query_scalar("SELECT details FROM core.audit_log")
        .fetch_all(&mut conn)
        .await
        .unwrap();
    for minted in [&for_sam, &for_dev] {
        assert!(
            all_details
                .iter()
                .all(|d| !d.to_string().contains(minted.session.token.expose()))
        );
    }

    // Refused: someone deactivated (and their sessions stay revoked), someone
    // who has not accepted their invite, the system identity, nobody.
    app.db.deactivate(sam.id).await;
    let refused = mint(sam.id, None).await.unwrap_err();
    assert!(
        matches!(refused.base(), thuis_kernel::Error::Forbidden(_)),
        "{refused:?}"
    );
    assert!(refused.to_string().contains("deactivated"), "{refused}");
    assert_eq!(
        app.get_as("/api/v1/me", for_sam.session.token.expose())
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let kim = app.db.user("Kim").await;
    app.db.set_status(kim.id, "invited").await;
    let refused = mint(kim.id, None).await.unwrap_err();
    assert!(
        matches!(refused.base(), thuis_kernel::Error::Invalid(_)),
        "{refused:?}"
    );
    let refused = mint(SYSTEM_USER_ID, None).await.unwrap_err();
    assert!(
        matches!(refused.base(), thuis_kernel::Error::Invalid(_)),
        "{refused:?}"
    );
    let refused = mint(Uuid::now_v7(), None).await.unwrap_err();
    assert!(
        matches!(refused.base(), thuis_kernel::Error::NotFound(_)),
        "{refused:?}"
    );
    let made: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM core.audit_log WHERE action = 'identity.app_session.created'",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(made, 2);
    // The admin is a person like any other.
    assert!(mint(walid.id, Some("Walid's simulator")).await.is_ok());
}

#[tokio::test]
async fn public_sign_in_routes_are_rate_limited_per_address() {
    let oidc = MockOidc::start().await;
    let mut env = oidc.env();
    env.insert("THUIS_AUTH_RATE_BURST".into(), "3".into());
    env.insert("THUIS_AUTH_RATE_PER_MINUTE".into(), "1".into());
    let app = app_with(env).await;
    let mut browser = Browser::new(&app, &oidc);
    for _ in 0..3 {
        assert_eq!(
            browser.get("/auth/login").await.status,
            StatusCode::SEE_OTHER
        );
    }
    let limited = browser.get("/auth/login").await;
    assert_page(&limited, StatusCode::TOO_MANY_REQUESTS, "Too many attempts");
    assert!(
        limited
            .header("retry-after")
            .unwrap()
            .parse::<u64>()
            .unwrap()
            >= 1
    );
    // Guessing invite codes counts too.
    let guess = browser
        .get("/invite/thuis_i_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        .await;
    assert_eq!(guess.status, StatusCode::TOO_MANY_REQUESTS);
    // The JSON route answers with a problem.
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/token")
        .header("cf-connecting-ip", &browser.client_ip)
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({ "code": "x", "code_verifier": "y".repeat(43) }).to_string(),
        ))
        .unwrap();
    let limited = app.request(request).await;
    assert_problem(&limited, StatusCode::TOO_MANY_REQUESTS, "too_many_requests");
    assert!(limited.header("retry-after").is_some());

    // Another address is not affected.
    browser.client_ip = "198.51.100.99".into();
    assert_eq!(
        browser.get("/auth/login").await.status,
        StatusCode::SEE_OTHER
    );
}

#[tokio::test]
async fn signing_keys_rotate_and_rsa_keys_work() {
    let oidc = MockOidc::start().await;
    // Pocket ID signs with RS256 by default.
    oidc.use_rsa_key("rsa-1");
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    app.db.bind_subject(walid.id, "sub-walid").await;
    oidc.sign_in_as("sub-walid");

    let mut browser = Browser::new(&app, &oidc);
    assert_eq!(location(&browser.follow("/auth/login").await), "/");
    assert_eq!(oidc.jwks_fetches(), 1);
    // Cached.
    assert_eq!(location(&browser.follow("/auth/login").await), "/");
    assert_eq!(oidc.jwks_fetches(), 1);

    // Pocket ID rotates its key: the unknown key id triggers one refetch
    // (at most every 30 seconds).
    oidc.rotate_key("key-2");
    let refused = browser.follow("/auth/login").await;
    assert_page(&refused, StatusCode::BAD_REQUEST, "did not work");
    assert_eq!(oidc.jwks_fetches(), 1, "refetched too soon");
    app.clock.advance(Duration::seconds(31));
    assert_eq!(location(&browser.follow("/auth/login").await), "/");
    assert_eq!(oidc.jwks_fetches(), 2);
}

#[tokio::test]
async fn the_sweeper_removes_finished_sign_ins() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let mut browser = Browser::new(&app, &oidc);
    let _ = browser.get("/auth/login").await;
    let _ = browser.get("/auth/login").await;
    let mut conn = app.db.superuser_connection().await;
    sqlx::query("UPDATE core.auth_flows SET expires_at = now() - interval '2 hours'")
        .execute(&mut conn)
        .await
        .unwrap();
    let removed = identity::sweep(app.db.database()).await.unwrap();
    assert_eq!(removed, 2);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM core.auth_flows")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(left, 0);
}
