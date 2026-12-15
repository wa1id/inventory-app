//! Sign-in end to end: the web console and the iPhone app against a mock
//! Pocket ID, invites (single use, expiry, the race), login links, CSRF,
//! sessions, push tokens, agent credentials, rate limits.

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
    assert_eq!(response.header("referrer-policy"), Some("no-referrer"));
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
    assert!(body["passkey_setup_url"].is_null());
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

/// Account's "Passkeys": `/me` names the identity provider's account page
/// for everyone when sign-in goes through Pocket ID (not only for newcomers,
/// who get it as `passkey_setup_url`), and `null` when it does not.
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
    assert!(swapped["passkey_setup_url"].is_null());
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

#[tokio::test]
async fn an_invite_brings_in_a_new_person_once() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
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

    let created = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&admin_token),
            Some(&body),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text());
    let created = created.value();
    let url = created["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with("http://thuis.test/invite/thuis_i_"),
        "{url}"
    );
    assert_eq!(created["new_person"], true);
    let sam_id: Uuid = created["user_id"].as_str().unwrap().parse().unwrap();
    let invite_id = created["id"].as_str().unwrap().to_owned();

    // The QR code shows the URL; only the admin sees it and the list.
    let qr = app
        .get_as(created["qr_svg_url"].as_str().unwrap(), &admin_token)
        .await;
    assert_eq!(qr.status, StatusCode::OK);
    assert_eq!(qr.header("content-type"), Some("image/svg+xml"));
    assert!(qr.text().contains("<svg"));
    let qr_member = app
        .get_as(created["qr_svg_url"].as_str().unwrap(), &member_token)
        .await;
    assert_eq!(qr_member.status, StatusCode::FORBIDDEN);
    let list = app.get_as("/api/v1/invites", &admin_token).await.value();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["display_name"], "Sam");
    assert_eq!(
        app.get_as("/api/v1/invites", &member_token).await.status,
        StatusCode::FORBIDDEN
    );

    // Sam cannot sign in before redeeming (status invited).
    oidc.sign_in_as("sub-sam");
    let mut browser = Browser::new(&app, &oidc);
    let refused = browser.follow("/auth/login").await;
    assert_page(&refused, StatusCode::FORBIDDEN, "not part of this home");

    let done = browser.follow(&url).await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.text());
    assert_eq!(location(&done), "/");
    assert!(browser.cookie(SESSION_COOKIE).is_some());

    let mut conn = app.db.superuser_connection().await;
    let (status, sub): (String, Option<String>) =
        sqlx::query_as("SELECT status, oidc_sub FROM core.users WHERE id = $1")
            .bind(sam_id)
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), sub.as_deref()),
        ("active", Some("sub-sam"))
    );
    let role: String = sqlx::query_scalar(
        "SELECT role FROM core.space_members WHERE space_id = $1 AND user_id = $2",
    )
    .bind(house)
    .bind(sam_id)
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert_eq!(role, "editor");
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

    // Used: the link, the QR code and the list are done with it.
    let mut other = Browser::new(&app, &oidc);
    oidc.sign_in_as("sub-someone-else");
    let again = other.follow(&url).await;
    assert_page(&again, StatusCode::GONE, "This invite no longer works");
    let qr = app
        .get_as(&format!("/api/v1/invites/{invite_id}/qr.svg"), &admin_token)
        .await;
    assert_eq!(qr.status, StatusCode::NOT_FOUND);
    let list = app.get_as("/api/v1/invites", &admin_token).await.value();
    assert_eq!(list["items"].as_array().unwrap().len(), 0);

    // From now on Sam signs in normally.
    oidc.sign_in_as("sub-sam");
    let mut later = Browser::new(&app, &oidc);
    let done = later.follow("/auth/login").await;
    assert_eq!(location(&done), "/");
}

#[tokio::test]
async fn bootstrap_links_the_admin_to_their_pocket_id_account() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    // thuis admin create-user --admin, then thuis admin invite --user <id>.
    let walid = app.db.admin("Walid").await;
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
    assert!(!invite.new_person);

    // Opened on the iPhone, through the app.
    oidc.sign_in_as("sub-walid");
    let mut browser = Browser::new(&app, &oidc);
    let (verifier, challenge) = pkce_pair();
    let path = invite.url.strip_prefix(APP_ORIGIN).unwrap();
    let done = browser
        .follow(&format!("{path}?{}", app_login_query(&challenge, "boot")))
        .await;
    let code =
        query_param(location(&done), "code").unwrap_or_else(|| panic!("{}", location(&done)));
    let swapped = swap(&app, &code, &verifier).await;
    assert_eq!(swapped.status, StatusCode::OK);
    assert_eq!(swapped.value()["user"]["is_admin"], true);

    // A new invite for the same person replaces open ones.
    let mut tx = app.db.system().begin().await.unwrap();
    let first = invites::create(
        &mut tx,
        APP_ORIGIN,
        SYSTEM_USER_ID,
        &Invitee::Existing { user_id: walid.id },
    )
    .await
    .unwrap();
    let second = invites::create(
        &mut tx,
        APP_ORIGIN,
        SYSTEM_USER_ID,
        &Invitee::Existing { user_id: walid.id },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut b = Browser::new(&app, &oidc);
    let page = b.follow(first.url.strip_prefix(APP_ORIGIN).unwrap()).await;
    assert_page(&page, StatusCode::GONE, "no longer works");
    let done = b.follow(second.url.strip_prefix(APP_ORIGIN).unwrap()).await;
    assert_eq!(location(&done), "/");
}

#[tokio::test]
async fn expired_revoked_and_garbage_invites_do_not_work() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    let admin_token = app.db.session(walid.id).await;
    oidc.sign_in_as("sub-new");
    let mut browser = Browser::new(&app, &oidc);

    let make = || async {
        app.send(
            Method::POST,
            "/api/v1/invites",
            Some(&admin_token),
            Some(&json!({ "display_name": "Kid" })),
        )
        .await
        .value()
    };

    // Expired before it was opened.
    let invite = make().await;
    let mut conn = app.db.superuser_connection().await;
    sqlx::query("UPDATE core.invites SET expires_at = now() - interval '1 second'")
        .execute(&mut conn)
        .await
        .unwrap();
    let page = browser.follow(invite["url"].as_str().unwrap()).await;
    assert_page(&page, StatusCode::GONE, "no longer works");

    // Expired between opening it and finishing the sign-in.
    let invite = make().await;
    let start = browser.get(invite["url"].as_str().unwrap()).await;
    assert_eq!(start.status, StatusCode::SEE_OTHER);
    sqlx::query("UPDATE core.invites SET expires_at = now() - interval '1 second'")
        .execute(&mut conn)
        .await
        .unwrap();
    let page = browser.follow(location(&start)).await;
    assert_page(&page, StatusCode::GONE, "no longer works");
    assert!(browser.cookie(SESSION_COOKIE).is_none());

    // Revoked.
    let invite = make().await;
    let revoked = app
        .send(
            Method::DELETE,
            &format!("/api/v1/invites/{}", invite["id"].as_str().unwrap()),
            Some(&admin_token),
            None::<&()>,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    let page = browser.follow(invite["url"].as_str().unwrap()).await;
    assert_page(&page, StatusCode::GONE, "no longer works");
    let again = app
        .send(
            Method::DELETE,
            &format!("/api/v1/invites/{}", invite["id"].as_str().unwrap()),
            Some(&admin_token),
            None::<&()>,
        )
        .await;
    assert_problem(&again, StatusCode::NOT_FOUND, "not_found");

    // Garbage.
    for path in ["/invite/nope", "/invite/thuis_i_..%2F..%2Fetc"] {
        let page = browser.get(path).await;
        assert_eq!(page.status, StatusCode::GONE, "{path}");
    }

    // Bad requests.
    let both = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&admin_token),
            Some(&json!({ "display_name": "X", "user_id": walid.id })),
        )
        .await;
    assert_problem(&both, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let personal_space = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&admin_token),
            Some(&json!({
                "display_name": "X",
                "spaces": [{ "space_id": walid.personal_space, "role": "viewer" }],
            })),
        )
        .await;
    assert_problem(&personal_space, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
}

#[tokio::test]
async fn two_people_redeeming_one_invite_at_once_only_one_wins() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    let admin_token = app.db.session(walid.id).await;
    let invite = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&admin_token),
            Some(&json!({ "display_name": "Sam" })),
        )
        .await
        .value();
    let url = invite["url"].as_str().unwrap();

    // Both open the invite and sign in at Pocket ID with their own account.
    let mut first = Browser::new(&app, &oidc);
    let mut second = Browser::new(&app, &oidc);
    second.client_ip = "198.51.100.2".into();
    let a = first.get(url).await;
    let b = second.get(url).await;
    oidc.sign_in_as("sub-a");
    let a_cb = first.get(location(&a)).await;
    oidc.sign_in_as("sub-b");
    let b_cb = second.get(location(&b)).await;
    let (a_cb, b_cb) = (location(&a_cb).to_owned(), location(&b_cb).to_owned());

    let (a_done, b_done) = tokio::join!(first.get(&a_cb), second.get(&b_cb));
    let winners = [&a_done, &b_done]
        .iter()
        .filter(|r| r.status == StatusCode::SEE_OTHER)
        .count();
    let losers = [&a_done, &b_done]
        .iter()
        .filter(|r| r.status == StatusCode::GONE)
        .count();
    assert_eq!(
        (winners, losers),
        (1, 1),
        "{} / {}",
        a_done.text(),
        b_done.text()
    );

    let mut conn = app.db.superuser_connection().await;
    let subs: Vec<Option<String>> =
        sqlx::query_scalar("SELECT oidc_sub FROM core.users WHERE display_name = 'Sam'")
            .fetch_all(&mut conn)
            .await
            .unwrap();
    assert_eq!(subs.len(), 1);
    let winner = if a_done.status == StatusCode::SEE_OTHER {
        "sub-a"
    } else {
        "sub-b"
    };
    assert_eq!(subs[0].as_deref(), Some(winner));

    // The kernel's consume, raced directly: exactly one transaction wins.
    let mut tx = app.db.system().begin().await.unwrap();
    let again = invites::create(
        &mut tx,
        APP_ORIGIN,
        SYSTEM_USER_ID,
        &Invitee::Existing { user_id: walid.id },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let race = |db: thuis_db::SystemDb| async move {
        let mut tx = db.begin().await.unwrap();
        let won = sqlx::query_scalar::<_, Uuid>(
            "UPDATE core.invites SET used_at = now() WHERE id = $1 AND used_at IS NULL \
             AND revoked_at IS NULL AND expires_at > now() RETURNING user_id",
        )
        .bind(again.id)
        .fetch_optional(&mut *tx)
        .await
        .unwrap()
        .is_some();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        tx.commit().await.unwrap();
        won
    };
    let (x, y) = tokio::join!(race(app.db.system()), race(app.db.system()));
    assert!(x ^ y, "exactly one wins: {x} {y}");
}

#[tokio::test]
async fn an_account_already_linked_to_someone_else_cannot_take_an_invite() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env()).await;
    let walid = app.db.admin("Walid").await;
    app.db.bind_subject(walid.id, "sub-walid").await;
    let admin_token = app.db.session(walid.id).await;
    let invite = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&admin_token),
            Some(&json!({ "display_name": "Sam" })),
        )
        .await
        .value();
    // Walid scans Sam's invite while signed in to Pocket ID himself.
    oidc.sign_in_as("sub-walid");
    let mut browser = Browser::new(&app, &oidc);
    let page = browser.follow(invite["url"].as_str().unwrap()).await;
    assert_page(
        &page,
        StatusCode::CONFLICT,
        "already belongs to someone else",
    );
    // The invite still works for Sam.
    oidc.sign_in_as("sub-sam");
    let done = browser.follow(invite["url"].as_str().unwrap()).await;
    assert_eq!(location(&done), "/");
}

#[tokio::test]
async fn with_pocket_ids_api_a_newcomer_gets_an_account_and_a_passkey_page() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env_with_pocket_id()).await;
    let walid = app.db.admin("Walid").await;
    let admin_token = app.db.session(walid.id).await;
    let invite = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&admin_token),
            Some(&json!({ "display_name": "Zoë" })),
        )
        .await
        .value();
    let url = invite["url"].as_str().unwrap();

    let mut browser = Browser::new(&app, &oidc);
    // Opening it shows a Continue page and makes nothing: a link preview
    // (in a chat, say) cannot take the invite for itself.
    let mut preview = Browser::new(&app, &oidc);
    preview.client_ip = "198.51.100.77".to_owned();
    for b in [&mut preview, &mut browser] {
        let page = b.get(url).await;
        assert_page(&page, StatusCode::OK, "You are invited to Thuis");
        assert!(page.text().contains("<form method=\"post\">"));
        assert!(set_cookies(&page).is_empty());
    }
    assert!(oidc.users().is_empty());
    assert_eq!(oidc.unused_login_codes(), 0);
    // A post from another site, or without origin, is refused.
    for headers in [&[][..], &[("origin", "https://evil.example")][..]] {
        let blocked = browser.post_form(url, "", headers).await;
        assert_page(&blocked, StatusCode::FORBIDDEN, "blocked");
    }
    assert!(oidc.users().is_empty());

    let open = browser.post_form(url, "", &[("origin", APP_ORIGIN)]).await;
    let to = location(&open).to_owned();
    assert!(to.starts_with(&format!("{}/lc/", oidc.issuer)), "{to}");
    let redirect = query_param(&to, "redirect").unwrap();
    assert!(redirect.starts_with("/authorize?"), "{redirect}");
    let users = oidc.users();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].1, "Zoë");

    // The first open bound the invite to this browser with a cookie.
    let invite_cookie = set_cookies(&open)
        .into_iter()
        .find(|c| c.starts_with("__Host-thuis_invite_"))
        .expect("invite cookie");
    for attr in ["Path=/;", "HttpOnly", "Secure", "SameSite=Lax"] {
        assert!(invite_cookie.contains(attr), "{invite_cookie} lacks {attr}");
    }
    assert_eq!(oidc.unused_login_codes(), 1);

    // Someone who saw the invite URL opens it in another browser: refused,
    // with no account and no one-time code for them.
    let mut other_browser = Browser::new(&app, &oidc);
    other_browser.client_ip = "198.51.100.66".to_owned();
    let refused = other_browser
        .post_form(url, "", &[("origin", APP_ORIGIN)])
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text());
    assert!(
        refused.text().contains("opened on another device"),
        "{}",
        refused.text()
    );
    assert!(set_cookies(&refused).is_empty());
    assert_eq!(oidc.users().len(), 1);
    assert_eq!(oidc.unused_login_codes(), 1);
    // A forged cookie does not help either.
    let forged_cookie = format!(
        "{}=thuis_x_forged",
        invite_cookie.split('=').next().unwrap()
    );
    let forged = other_browser
        .post_form(
            url,
            "",
            &[("origin", APP_ORIGIN), ("cookie", forged_cookie.as_str())],
        )
        .await;
    assert_eq!(forged.status, StatusCode::CONFLICT);
    assert_eq!(oidc.unused_login_codes(), 1);
    // Nor does the app's way in, which skips the page.
    let (_, challenge) = pkce_pair();
    let app_way = other_browser
        .get(&format!("{url}?{}", app_login_query(&challenge, "z")))
        .await;
    assert_eq!(app_way.status, StatusCode::CONFLICT);
    assert_eq!(oidc.unused_login_codes(), 1);

    // The browser that opened it first may open it again (a reload, a
    // second tab): a fresh code for the same account, no second account.
    let again = browser.post_form(url, "", &[("origin", APP_ORIGIN)]).await;
    assert_eq!(again.status, StatusCode::SEE_OTHER, "{}", again.text());
    assert!(location(&again).starts_with(&format!("{}/lc/", oidc.issuer)));
    assert_eq!(oidc.users().len(), 1);
    assert_eq!(oidc.unused_login_codes(), 2);

    // The one-time code signs them in at Pocket ID, then Thuis, then the
    // passkey page.
    let done = browser.follow(&to).await;
    assert_eq!(done.status, StatusCode::SEE_OTHER, "{}", done.text());
    assert_eq!(location(&done), format!("{}/settings/account", oidc.issuer));
    assert!(browser.cookie(SESSION_COOKIE).is_some());
    let mut conn = app.db.superuser_connection().await;
    let sub: Option<String> =
        sqlx::query_scalar("SELECT oidc_sub FROM core.users WHERE display_name = 'Zoë'")
            .fetch_one(&mut conn)
            .await
            .unwrap();
    assert_eq!(sub.as_deref(), Some(users[0].0.as_str()));
}

#[tokio::test]
async fn with_pocket_ids_api_the_app_gets_the_passkey_page_and_the_wrong_account_is_refused() {
    let oidc = MockOidc::start().await;
    let app = app_with(oidc.env_with_pocket_id()).await;
    let walid = app.db.admin("Walid").await;
    app.db.bind_subject(walid.id, "sub-walid").await;
    let admin_token = app.db.session(walid.id).await;
    let invite = app
        .send(
            Method::POST,
            "/api/v1/invites",
            Some(&admin_token),
            Some(&json!({ "display_name": "Sam" })),
        )
        .await
        .value();
    let path = invite["url"]
        .as_str()
        .unwrap()
        .strip_prefix(APP_ORIGIN)
        .unwrap()
        .to_owned();

    // Someone else's Pocket ID session answers: refused, invite kept.
    let mut browser = Browser::new(&app, &oidc);
    let (_, challenge) = pkce_pair();
    let open = browser
        .get(&format!("{path}?{}", app_login_query(&challenge, "x")))
        .await;
    let lc = browser.get(location(&open)).await; // signs in the new account
    oidc.sign_in_as("sub-intruder");
    let cb = browser.get(location(&lc)).await;
    let back = browser.get(location(&cb)).await;
    assert_eq!(
        query_param(location(&back), "error").as_deref(),
        Some("wrong_account")
    );

    // The newcomer, through the app.
    let (verifier, challenge) = pkce_pair();
    let done = browser
        .follow(&format!("{path}?{}", app_login_query(&challenge, "y")))
        .await;
    let code =
        query_param(location(&done), "code").unwrap_or_else(|| panic!("{}", location(&done)));
    let swapped = swap(&app, &code, &verifier).await.value();
    assert_eq!(
        swapped["passkey_setup_url"],
        format!("{}/settings/account", oidc.issuer)
    );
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
    assert_eq!(used.status, StatusCode::SEE_OTHER, "{}", used.text());
    assert_eq!(location(&used), "/");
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
