//! The admin web console end to end through the router: every page for
//! the admin, the 403 page for others, the sign-in redirect, CSRF and
//! origin checks on every form, escaping, htmx partials, security headers,
//! and that each action really changes what it says.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use axum::Router;
use axum::body::{Body, Bytes};
use axum::response::Response;
use axum::routing::{get, post};
use http::{Method, Request, StatusCode, header};
use maud::html;
use thuis_api::AppState;
use thuis_api::console::{CSP, Console, Fields, Section};
use thuis_kernel::identity::csrf;
use thuis_kernel::{
    ClientEntry, ConsolePages, ManifestContext, Module, ModuleRegistry, Permission, SpaceRole,
};
use thuis_testkit::areas::console::{Csrf, ORIGIN, csrf_token};
use thuis_testkit::{TestApp, TestResponse, TestUser};
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

struct Home {
    app: TestApp,
    walid: TestUser,
    alice: TestUser,
    bob: TestUser,
    house: Uuid,
    /// Walid's web session (the console cookie).
    cookie: String,
    /// Alice's web session (not the admin).
    alice_cookie: String,
}

/// Walid (admin), Alice (editor in House) and Bob; House is shared.
async fn home() -> Home {
    home_with(TestApp::new().await).await
}

async fn home_with(app: TestApp) -> Home {
    let walid = app.db.admin("Walid").await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let house = app.db.shared_space("House").await;
    app.db
        .add_member(house, walid.id, SpaceRole::Owner, None)
        .await;
    app.db
        .add_member(house, alice.id, SpaceRole::Editor, None)
        .await;
    let cookie = app.db.web_session(walid.id).await;
    let alice_cookie = app.db.web_session(alice.id).await;
    Home {
        app,
        walid,
        alice,
        bob,
        house,
        cookie,
        alice_cookie,
    }
}

impl Home {
    fn pages(&self) -> Vec<String> {
        vec![
            "/admin".to_owned(),
            "/admin/people".to_owned(),
            "/admin/people/new".to_owned(),
            format!("/admin/people/{}", self.alice.id),
            format!("/admin/people/{}", self.walid.id),
            "/admin/spaces".to_owned(),
            "/admin/spaces?tab=mine".to_owned(),
            "/admin/spaces?tab=all".to_owned(),
            format!("/admin/spaces/{}", self.house),
            "/admin/presets".to_owned(),
            "/admin/system".to_owned(),
            "/admin/printing".to_owned(),
            "/admin/account".to_owned(),
        ]
    }

    async fn scalar_i64(&self, sql: &str, id: Uuid) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .bind(id)
            .fetch_one(self.app.db.superuser())
            .await
            .unwrap()
    }

    async fn text(&self, sql: &str, id: Uuid) -> String {
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
            .bind(id)
            .fetch_one(self.app.db.superuser())
            .await
            .unwrap()
    }

    async fn version_of_person(&self, id: Uuid) -> String {
        let v: i32 = sqlx::query_scalar("SELECT version FROM core.users WHERE id = $1")
            .bind(id)
            .fetch_one(self.app.db.superuser())
            .await
            .unwrap();
        v.to_string()
    }

    async fn failed_job(&self, error: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO core.jobs (kind, status, attempts, max_attempts, last_error, finished_at) \
             VALUES ('console.check', 'failed', 5, 5, $1, now()) RETURNING id",
        )
        .bind(error)
        .fetch_one(self.app.db.superuser())
        .await
        .unwrap()
    }

    /// A print agent serving "Zebra"; returns the agent's token.
    async fn printer(&self) -> String {
        let agent = self
            .app
            .db
            .agent_session(self.walid.id, &["printing.agent"])
            .await;
        self.app.db.printer("Zebra", &agent).await;
        agent
    }
}

/// A request as a browser sends it, with any method; `cookie` is a session
/// token for the console cookie.
fn browser(method: Method, path: &str, cookie: Option<&str>) -> http::request::Builder {
    let builder = Request::builder().method(method).uri(path);
    match cookie {
        Some(token) => builder.header(
            header::COOKIE,
            format!("{}={token}", thuis_api::extract::SESSION_COOKIE),
        ),
        None => builder,
    }
}

impl Home {
    /// Walid's personal space.
    async fn my_space(&self) -> Uuid {
        sqlx::query_scalar("SELECT id FROM core.spaces WHERE owner_id = $1 AND kind = 'personal'")
            .bind(self.walid.id)
            .fetch_one(self.app.db.superuser())
            .await
            .unwrap()
    }

    /// Runs `sql` (with `$1` = `id`) as the kernel would: session
    /// lifetimes may only change in system mode.
    async fn as_system(&self, sql: &str, id: Uuid) {
        let mut tx = self.app.db.superuser().begin().await.unwrap();
        sqlx::query("SET LOCAL app.system = 'on'")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
            .bind(id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    /// When a session was last used and when it ends (seconds since 1970).
    async fn session_times(&self, session: Uuid) -> (f64, f64) {
        sqlx::query_as(
            "SELECT extract(epoch FROM last_seen_at)::float8, extract(epoch FROM expires_at)::float8 \
             FROM core.sessions WHERE id = $1",
        )
        .bind(session)
        .fetch_one(self.app.db.superuser())
        .await
        .unwrap()
    }

    /// A failed print job in Walid's space with the print agent's `error`.
    async fn failed_print(&self, error: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO printing.print_jobs \
                 (space_id, printer_id, status, source_type, idempotency_key, request_sha256, \
                  error, created_by, sent_at, finished_at) \
             SELECT s.id, p.id, 'failed', 'test', gen_random_uuid()::text, \
                    sha256(convert_to(gen_random_uuid()::text, 'UTF8')), $2, $1, now(), now() \
             FROM core.spaces s, printing.printers p \
             WHERE s.owner_id = $1 AND s.kind = 'personal' LIMIT 1 RETURNING id",
        )
        .bind(self.walid.id)
        .bind(error)
        .fetch_one(self.app.db.superuser())
        .await
        .unwrap()
    }
}

/// Whether `body` is a fragment whose first element is `<tag ... id="id"`.
fn starts_with_element(body: &str, tag: &str, id: &str) -> bool {
    body.starts_with(&format!("<{tag} "))
        && body
            .split('>')
            .next()
            .is_some_and(|first| first.contains(&format!("id=\"{id}\"")))
}

fn location(r: &TestResponse) -> &str {
    r.header("location").unwrap_or_default()
}

/// The page's text without tags or attributes.
fn visible_text(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// Whether `text` holds something shaped like a UUID.
fn has_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    let shape = [8, 4, 4, 4, 12];
    'start: for start in 0..bytes.len() {
        let mut i = start;
        for (n, len) in shape.iter().enumerate() {
            for _ in 0..*len {
                match bytes.get(i) {
                    Some(b) if b.is_ascii_hexdigit() => i += 1,
                    _ => continue 'start,
                }
            }
            if n < shape.len() - 1 {
                if bytes.get(i) != Some(&b'-') {
                    continue 'start;
                }
                i += 1;
            }
        }
        return true;
    }
    false
}

fn assert_console_headers(r: &TestResponse, what: &str) {
    assert_eq!(
        r.header("content-security-policy"),
        Some(CSP),
        "{what}: CSP"
    );
    assert_eq!(
        r.header("referrer-policy"),
        Some("same-origin"),
        "{what}: referrer policy"
    );
    assert_eq!(
        r.header("x-content-type-options"),
        Some("nosniff"),
        "{what}: nosniff"
    );
}

fn assert_page(r: &TestResponse, what: &str) {
    assert_console_headers(r, what);
    assert_eq!(
        r.header("cache-control"),
        Some("no-store"),
        "{what}: no-store"
    );
    assert!(
        r.header("content-type")
            .is_some_and(|v| v.starts_with("text/html")),
        "{what}: html"
    );
    let body = r.text();
    assert!(body.starts_with("<!DOCTYPE html>"), "{what}: a document");
    assert!(body.contains("<html lang=\"en\">"), "{what}: language");
    // Nothing inline: no <style>, no style attributes, no inline scripts,
    // no event handlers.
    assert!(!body.contains("<style"), "{what}: inline style element");
    assert!(!body.contains(" style="), "{what}: style attribute");
    assert!(!body.contains("<script>"), "{what}: inline script");
    assert!(!body.contains(" onclick="), "{what}: event handler");
    for script in body.split("<script").skip(1) {
        assert!(
            script.trim_start().starts_with("src=\"/admin/assets/"),
            "{what}: {script}"
        );
    }
    // The copy rules: no ids or technical words in what people read.
    let text = visible_text(&body);
    assert!(!has_uuid(&text), "{what}: an id in the text: {text}");
    for word in [
        "ZPL",
        "SSE",
        "CUPS",
        "OIDC",
        "JSON",
        "HTTP",
        "undefined",
        "null",
    ] {
        assert!(!text.contains(word), "{what}: {word:?} in the text");
    }
}

#[tokio::test]
async fn every_page_works_for_the_admin() {
    let h = home().await;
    h.printer().await;
    h.failed_job("the network was down").await;
    for path in h.pages() {
        let r = h.app.console_get(&path, &h.cookie).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.text());
        assert_page(&r, &path);
        let body = r.text();
        // Forms and htmx carry this session's CSRF token.
        assert!(
            body.contains(&format!(
                "&quot;X-CSRF-Token&quot;:&quot;{}&quot;",
                csrf_token(&h.cookie)
            )),
            "{path}: hx-headers"
        );
        assert!(body.contains("aria-current=\"page\""), "{path}: navigation");
        assert!(body.contains("<main id=\"main\""), "{path}: landmark");
    }
}

#[tokio::test]
async fn pages_have_good_empty_states() {
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let cookie = app.db.web_session(walid.id).await;
    let overview = app.console_get("/admin", &cookie).await.text();
    assert!(overview.contains("No open invites."));
    assert!(overview.contains("No off-site copy yet"));
    assert!(overview.contains("No printer set up yet"));
    assert!(!overview.contains("Failed background tasks"));
    let people = app.console_get("/admin/people", &cookie).await.text();
    assert!(people.contains("No open invites."));
    let spaces = app.console_get("/admin/spaces", &cookie).await.text();
    assert!(spaces.contains("No spaces here."));
    let system = app.console_get("/admin/system", &cookie).await.text();
    assert!(system.contains("Nothing has failed."));
    assert!(system.contains("Has not reported yet."));
    assert!(system.contains("Off-site copy"));
    let printing = app.console_get("/admin/printing", &cookie).await.text();
    assert!(printing.contains("Nothing printed yet."));
    assert!(printing.contains("No print computer has connected yet."));
    assert!(printing.contains("thuis admin agent-token"));
}

#[tokio::test]
async fn signed_out_browsers_go_to_sign_in() {
    let h = home().await;
    for path in h.pages() {
        let r = h.app.get(&path).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{path}");
        let next: String = url::form_urlencoded::byte_serialize(path.as_bytes()).collect();
        assert_eq!(
            location(&r),
            format!("/admin/sign-in?next={next}"),
            "{path}"
        );
        assert_console_headers(&r, &path);
        // An expired or made-up cookie is the same as none.
        let r = h.app.console_get(&path, "thuis_s_madeup").await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{path}");
    }
    // An app session (Bearer) is not a console session.
    let app_token = h.app.db.session(h.walid.id).await;
    let r = h.app.get_as("/admin/people", &app_token).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    // htmx gets a redirect it follows itself.
    let r = h.app.console_htmx_get("/admin", "thuis_s_madeup").await;
    assert_eq!(
        r.header("hx-redirect"),
        Some("/admin/sign-in?next=%2Fadmin")
    );
    // A QR code for the phone, and what to do without one. Pocket ID is
    // not offered when it is not set up.
    let r = h.app.get("/admin/sign-in?next=%2Fadmin%2Fpeople").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_page(&r, "sign-in");
    let body = r.text();
    assert!(!body.contains("href=\"/auth/login"), "{body}");
    assert!(body.contains("data:image/svg+xml;base64,"), "{body}");
    assert!(body.contains("hx-post=\"/admin/sign-in/wait\""), "{body}");
    assert!(body.contains("thuis admin login-link"));
    // Signed in already: straight on.
    let r = h
        .app
        .console_get("/admin/sign-in?next=%2Fadmin%2Fsystem", &h.cookie)
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), "/admin/system");
    // Never out of the console by dot segments, plain or encoded.
    for next in [
        "%2Fadmin%2F..%2Fauth%2Flogin",
        "%2Fadmin%2F%252e%252e%2Fauth%2Flogin",
        "%2Fadmin%2F..%2F%2Fevil.example",
    ] {
        let r = h
            .app
            .console_get(&format!("/admin/sign-in?next={next}"), &h.cookie)
            .await;
        assert_eq!(location(&r), "/admin", "{next}");
    }
    // A post without a session changes nothing and goes to sign-in.
    let r = h
        .app
        .console_post("/admin/spaces", "thuis_s_madeup", &[("name", "Garage")])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), "/admin/sign-in?next=%2Fadmin");
    let spaces: i64 = sqlx::query_scalar("SELECT count(*) FROM core.spaces WHERE name = 'Garage'")
        .fetch_one(h.app.db.superuser())
        .await
        .unwrap();
    assert_eq!(spaces, 0);
    // `/` (where sign-in and sign-out land) opens the console.
    let r = h.app.get("/").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), "/admin");
}

#[tokio::test]
async fn members_get_the_admin_only_page() {
    let h = home().await;
    for path in h.pages() {
        let r = h.app.console_get(&path, &h.alice_cookie).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
        assert_page(&r, &path);
        let body = r.text();
        assert!(body.contains("This is for the admin"), "{path}");
        assert!(
            body.contains("action=\"/admin/sign-out\""),
            "{path}: a way to sign out"
        );
        assert!(!body.contains("People</a>"), "{path}: no navigation");
    }
    // Forms too, even with the right token.
    let r = h
        .app
        .console_post("/admin/spaces", &h.alice_cookie, &[("name", "Mine now")])
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text().contains("This is for the admin"));
}

/// Every form the console has, with fields that would change something.
async fn every_form(h: &Home) -> Vec<(String, Vec<(&'static str, String)>)> {
    let kid = h.app.db.preset("Kid").await;
    let alice_device = h.app.db.session(h.alice.id).await;
    let device = h.app.db.session_id_of(&alice_device).await;
    let my_other = h.app.db.session(h.walid.id).await;
    let my_other = h.app.db.session_id_of(&my_other).await;
    let job = h.failed_job("x").await;
    let (alice, house, bob) = (h.alice.id, h.house, h.bob.id);
    vec![
        (
            "/admin/people/new".to_owned(),
            vec![("name", "Sam".to_owned())],
        ),
        (
            format!("/admin/people/{alice}"),
            vec![("name", "Eve".to_owned()), ("version", "1".to_owned())],
        ),
        (
            format!("/admin/people/{alice}/permissions"),
            vec![("permission", "printing.print".to_owned())],
        ),
        (
            format!("/admin/people/{alice}/admin"),
            vec![("make", "yes".to_owned())],
        ),
        (format!("/admin/people/{alice}/deactivate"), vec![]),
        (format!("/admin/people/{alice}/reactivate"), vec![]),
        (format!("/admin/people/{alice}/link"), vec![]),
        (
            format!("/admin/people/{alice}/devices/{device}/sign-out"),
            vec![],
        ),
        (format!("/admin/invites/{}/cancel", Uuid::now_v7()), vec![]),
        (
            "/admin/spaces".to_owned(),
            vec![("name", "Garage".to_owned())],
        ),
        (
            format!("/admin/spaces/{house}"),
            vec![("name", "Shed".to_owned()), ("version", "1".to_owned())],
        ),
        (
            format!("/admin/spaces/{house}/delete"),
            vec![("version", "1".to_owned())],
        ),
        (format!("/admin/spaces/{house}/restore"), vec![]),
        (
            format!("/admin/spaces/{house}/members"),
            vec![("person", bob.to_string()), ("role", "viewer".to_owned())],
        ),
        (
            format!("/admin/spaces/{house}/members/{alice}"),
            vec![("role", "viewer".to_owned()), ("version", "1".to_owned())],
        ),
        (
            format!("/admin/spaces/{house}/members/{alice}/remove"),
            vec![],
        ),
        (
            format!("/admin/presets/{kid}"),
            vec![("name", "Child".to_owned()), ("version", "1".to_owned())],
        ),
        (format!("/admin/system/jobs/{job}/retry"), vec![]),
        ("/admin/printing/test".to_owned(), vec![]),
        (
            format!("/admin/account/devices/{my_other}/sign-out"),
            vec![],
        ),
    ]
}

#[tokio::test]
async fn forms_need_our_origin_and_the_token() {
    let h = home().await;
    h.printer().await;
    let other = h.app.db.web_session(h.walid.id).await;
    let other_token = csrf_token(&other);
    let forms = every_form(&h).await;
    let before = snapshot(&h).await;
    for (path, fields) in &forms {
        let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let cases = [
            ("no token", Some(ORIGIN), Csrf::Missing),
            ("wrong token", Some(ORIGIN), Csrf::Wrong("not-the-token")),
            (
                "another session's token",
                Some(ORIGIN),
                Csrf::Wrong(&other_token),
            ),
            ("another site", Some("https://evil.example"), Csrf::Field),
            ("no origin", None, Csrf::Field),
        ];
        for (what, origin, csrf) in cases {
            let r = h
                .app
                .console_post_with(path, &h.cookie, &fields, origin, csrf, false)
                .await;
            assert_eq!(
                r.status,
                StatusCode::FORBIDDEN,
                "{path}, {what}: {}",
                r.text()
            );
            assert_console_headers(&r, path);
            assert!(
                r.text().contains("This page is out of date"),
                "{path}, {what}"
            );
            // htmx gets the message for the page's message area.
            let r = h
                .app
                .console_post_with(path, &h.cookie, &fields, origin, csrf, true)
                .await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}, {what} (htmx)");
            assert_eq!(r.header("hx-retarget"), Some("#flash"));
            assert!(!r.text().contains("<html"));
        }
    }
    assert_eq!(
        snapshot(&h).await,
        before,
        "a refused form changed something"
    );
}

/// What the forms above would change.
async fn snapshot(h: &Home) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT concat_ws('|', \
            (SELECT string_agg(display_name || status || is_admin::text || coalesce((SELECT string_agg(permission, ',' ORDER BY permission) FROM core.user_permissions up WHERE up.user_id = u.id), ''), ';' ORDER BY id) FROM core.users u), \
            (SELECT string_agg(name || coalesce(deleted_at::text, ''), ';' ORDER BY id) FROM core.spaces), \
            (SELECT string_agg(space_id::text || user_id::text || role, ';' ORDER BY space_id, user_id) FROM core.space_members), \
            (SELECT string_agg(name || array_to_string(permissions, ','), ';' ORDER BY id) FROM core.presets), \
            (SELECT count(*) FROM core.sessions WHERE revoked_at IS NULL), \
            (SELECT count(*) FROM core.invites), \
            (SELECT string_agg(status, ';' ORDER BY id) FROM core.jobs), \
            (SELECT count(*) FROM printing.print_jobs))",
    )
    .fetch_all(h.app.db.superuser())
    .await
    .unwrap()
}

#[tokio::test]
async fn names_are_escaped_everywhere() {
    let h = home().await;
    let script = "<script>alert(1)</script>";
    let quote = "\"onmouseover=alert(1) x=\"";
    let evil = h.app.db.user(script).await;
    let evil2 = h.app.db.user(quote).await;
    let space = h.app.db.shared_space("<img src=x onerror=alert(1)>").await;
    h.app
        .db
        .add_member(space, evil.id, SpaceRole::Editor, None)
        .await;
    h.app
        .db
        .add_member(space, evil2.id, SpaceRole::Viewer, None)
        .await;
    // Something for the activity log about them.
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{}/deactivate", evil.id),
            &h.cookie,
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = h
        .app
        .console_post("/admin/people/new", &h.cookie, &[("name", script)])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let invite_page = location(&r).to_owned();
    let pages = [
        "/admin".to_owned(),
        "/admin/people".to_owned(),
        format!("/admin/people/{}", evil.id),
        format!("/admin/people/{}", evil2.id),
        "/admin/spaces?tab=all".to_owned(),
        format!("/admin/spaces/{space}"),
        "/admin/system".to_owned(),
        invite_page,
    ];
    for path in pages {
        let r = h.app.console_get(&path, &h.cookie).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        let body = r.text();
        assert!(!body.contains(script), "{path}: raw script");
        assert!(!body.contains("<img src=x"), "{path}: raw img");
        assert!(
            !body.contains("\"onmouseover"),
            "{path}: attribute broken out"
        );
        assert!(
            body.contains("&lt;script&gt;alert(1)&lt;/script&gt;")
                || body.contains("&quot;onmouseover=alert(1) x=&quot;")
                || body.contains("&lt;img src=x onerror=alert(1)&gt;"),
            "{path}: the names are shown, escaped"
        );
    }
    // A failed job's message is escaped too.
    h.failed_job("<script>alert(2)</script>").await;
    let body = h.app.console_get("/admin/system", &h.cookie).await.text();
    assert!(!body.contains("<script>alert(2)"));
    assert!(body.contains("&lt;script&gt;alert(2)&lt;/script&gt;"));
}

#[tokio::test]
async fn adding_a_person_shows_a_qr_code_and_cancelling_it_works() {
    let h = home().await;
    let partner = h.app.db.preset("Partner").await;
    let r = h
        .app
        .console_post(
            "/admin/people/new",
            &h.cookie,
            &[
                ("name", "Sam"),
                ("locale", "en"),
                ("preset", &partner.to_string()),
                (&format!("space-{}", h.house), "viewer"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text());
    let invite_page = location(&r).to_owned();
    assert!(invite_page.starts_with("/admin/invites/"));
    let invite: Uuid = invite_page
        .trim_start_matches("/admin/invites/")
        .parse()
        .unwrap();

    // Sam exists, invited, with the preset and the space.
    let sam = h
        .text(
            "SELECT user_id::text FROM core.invites WHERE id = $1",
            invite,
        )
        .await;
    let sam: Uuid = sam.parse().unwrap();
    assert_eq!(
        h.text("SELECT status FROM core.users WHERE id = $1", sam)
            .await,
        "invited"
    );
    assert_eq!(
        h.text(
            &format!(
                "SELECT role FROM core.space_members WHERE user_id = $1 AND space_id = '{}'",
                h.house
            ),
            sam
        )
        .await,
        "viewer"
    );

    let r = h.app.console_get(&invite_page, &h.cookie).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_page(&r, "invite");
    let body = r.text();
    assert!(
        body.contains("src=\"data:image/svg+xml;base64,"),
        "a QR code"
    );
    assert!(body.contains("Works once, until "));
    assert!(
        body.contains("value=\"http://thuis.test/invite/"),
        "the link"
    );
    assert!(body.contains("Invite for Sam"));

    // It is listed, with a way to see the QR again and to cancel it.
    let people = h.app.console_get("/admin/people", &h.cookie).await.text();
    assert!(people.contains(&format!("href=\"/admin/invites/{invite}\"")));
    assert!(people.contains("Cancel invite"));

    // Cancel with htmx: the invites section comes back without it.
    let r = h
        .app
        .console_post_htmx(&format!("/admin/invites/{invite}/cancel"), &h.cookie, &[])
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let part = r.text();
    assert!(starts_with_element(&part, "section", "invites"), "{part}");
    assert!(!part.contains("<html"));
    assert!(part.contains("The invite is cancelled"));
    assert!(part.contains("No open invites."));
    let revoked = h
        .scalar_i64(
            "SELECT count(*) FROM core.invites WHERE id = $1 AND revoked_at IS NOT NULL",
            invite,
        )
        .await;
    assert_eq!(revoked, 1);
    let r = h.app.console_get(&invite_page, &h.cookie).await;
    assert!(r.text().contains("This invite is no longer open"));

    // A bad name is said in plain words, and the form keeps its place.
    let r = h
        .app
        .console_post_htmx("/admin/people/new", &h.cookie, &[("name", "  ")])
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.header("hx-retarget"), Some("#flash"));
    assert!(r.text().contains("role=\"alert\""));
}

#[tokio::test]
async fn a_sign_in_qr_code_for_someone_who_is_in_already() {
    let h = home().await;
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{}/link", h.alice.id),
            &h.cookie,
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let page = location(&r).to_owned();
    let body = h.app.console_get(&page, &h.cookie).await.text();
    assert!(body.contains("Invite for Alice"));
    assert!(body.contains("data:image/svg+xml;base64,"));
    assert!(body.contains("It is then signed in as Alice"));
    let person = h
        .app
        .console_get(&format!("/admin/people/{}", h.alice.id), &h.cookie)
        .await;
    assert!(person.text().contains("An invite is waiting to be used"));
}

#[tokio::test]
async fn person_details_permissions_and_admin() {
    let h = home().await;
    let alice = h.alice.id;
    let kid = h.app.db.preset("Kid").await;
    let version = h.version_of_person(alice).await;
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{alice}"),
            &h.cookie,
            &[
                ("name", "Alice B"),
                ("locale", "en"),
                ("preset", &kid.to_string()),
                ("version", &version),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), format!("/admin/people/{alice}?done=saved"));
    assert_eq!(
        h.text("SELECT display_name FROM core.users WHERE id = $1", alice)
            .await,
        "Alice B"
    );
    let page = h.app.console_get(location(&r), &h.cookie).await.text();
    assert!(page.contains("Your changes are saved."));
    // A stale version: someone changed it meanwhile.
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{alice}"),
            &h.cookie,
            &[("name", "Old"), ("version", &version)],
        )
        .await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED);
    assert!(r.text().contains("Someone changed this in the meantime"));
    // A form that failed is not a missing page.
    assert!(r.text().contains("<h1>That didn"));
    assert!(!r.text().contains("This page is gone"));
    assert!(
        r.text()
            .contains(&format!("href=\"/admin/people/{alice}\"")),
        "a way back"
    );

    // Extra permission on, through htmx.
    let r = h
        .app
        .console_post_htmx(
            &format!("/admin/people/{alice}/permissions"),
            &h.cookie,
            &[("permission", "printing.print")],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let part = r.text();
    assert!(
        starts_with_element(&part, "section", "permissions"),
        "{part}"
    );
    assert!(part.contains("Permissions saved."));
    assert!(part.contains("value=\"printing.print\" checked"));
    let extra = h
        .text("SELECT coalesce(string_agg(permission, ','), '') FROM core.user_permissions WHERE user_id = $1", alice)
        .await;
    assert_eq!(extra, "printing.print");
    // And off again (nothing ticked).
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{alice}/permissions"),
            &h.cookie,
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let extra = h
        .text("SELECT coalesce(string_agg(permission, ','), '') FROM core.user_permissions WHERE user_id = $1", alice)
        .await;
    assert_eq!(extra, "");

    // The only admin is not offered "Remove admin" (and is told why);
    // making someone admin asks first.
    let me = h
        .app
        .console_get(&format!("/admin/people/{}", h.walid.id), &h.cookie)
        .await
        .text();
    assert!(me.contains("You are the only admin."));
    assert!(!me.contains("<dialog id=\"remove-admin\""));
    let alice_page = h
        .app
        .console_get(&format!("/admin/people/{alice}"), &h.cookie)
        .await
        .text();
    assert!(alice_page.contains("<dialog id=\"make-admin\""));
    assert!(alice_page.contains("Make Alice B an admin?"));
    // The last admin cannot stop being one.
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{}/admin", h.walid.id),
            &h.cookie,
            &[("make", "no")],
        )
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(r.text().contains("The household needs at least one admin"));
    // Make Alice admin; then Walid may step down.
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{alice}/admin"),
            &h.cookie,
            &[("make", "yes")],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        h.text("SELECT is_admin::text FROM core.users WHERE id = $1", alice)
            .await,
        "true"
    );
    let alice_page = h
        .app
        .console_get(&format!("/admin/people/{alice}"), &h.cookie)
        .await
        .text();
    assert!(alice_page.contains("Remove admin"));
    assert!(alice_page.contains("<dialog id=\"remove-admin\""));
    assert!(alice_page.contains("Remove Alice B as admin?"));
    // Two admins: Walid may step down, and is asked in his own words.
    let me = h
        .app
        .console_get(&format!("/admin/people/{}", h.walid.id), &h.cookie)
        .await
        .text();
    assert!(me.contains("Stop being an admin?"));
    // Someone deactivated is not offered admin.
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{}/deactivate", h.bob.id),
            &h.cookie,
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let bob_page = h
        .app
        .console_get(&format!("/admin/people/{}", h.bob.id), &h.cookie)
        .await
        .text();
    assert!(!bob_page.contains("<dialog id=\"make-admin\""));
    assert!(bob_page.contains("Reactivate them first."));
}

#[tokio::test]
async fn deactivating_signs_someone_out_everywhere() {
    let h = home().await;
    let alice = h.alice.id;
    let app_token = h.app.db.session(alice).await;
    assert_eq!(
        h.app.get_as("/api/v1/me", &app_token).await.status,
        StatusCode::OK
    );
    let page = h
        .app
        .console_get(&format!("/admin/people/{alice}"), &h.cookie)
        .await
        .text();
    assert!(page.contains("<dialog id=\"deactivate\""), "a confirmation");
    assert!(page.contains(&format!("action=\"/admin/people/{alice}/deactivate\"")));

    let r = h
        .app
        .console_post(&format!("/admin/people/{alice}/deactivate"), &h.cookie, &[])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        location(&r),
        format!("/admin/people/{alice}?done=deactivated")
    );
    let done_page = location(&r).to_owned();
    let live = h
        .scalar_i64(
            "SELECT count(*) FROM core.sessions WHERE user_id = $1 AND revoked_at IS NULL",
            alice,
        )
        .await;
    assert_eq!(live, 0, "every session of hers is gone");
    assert_eq!(
        h.app.get_as("/api/v1/me", &app_token).await.status,
        StatusCode::UNAUTHORIZED
    );
    let page = h.app.console_get(&done_page, &h.cookie).await.text();
    assert!(page.contains("Deactivated. They are signed out everywhere."));
    assert!(page.contains("Reactivate"));

    let r = h
        .app
        .console_post(&format!("/admin/people/{alice}/reactivate"), &h.cookie, &[])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        h.text("SELECT status FROM core.users WHERE id = $1", alice)
            .await,
        "active"
    );

    // Nobody deactivates themselves: the page does not offer it.
    let me = h
        .app
        .console_get(&format!("/admin/people/{}", h.walid.id), &h.cookie)
        .await
        .text();
    assert!(me.contains("You cannot deactivate yourself"));
}

#[tokio::test]
async fn devices_can_be_signed_out() {
    let h = home().await;
    let token = h.app.db.session(h.alice.id).await;
    let device = h.app.db.session_id_of(&token).await;
    let page = h
        .app
        .console_get(&format!("/admin/people/{}", h.alice.id), &h.cookie)
        .await
        .text();
    assert!(page.contains("test device"));
    let r = h
        .app
        .console_post(
            &format!("/admin/people/{}/devices/{device}/sign-out", h.alice.id),
            &h.cookie,
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        h.app.get_as("/api/v1/me", &token).await.status,
        StatusCode::UNAUTHORIZED
    );

    // My account: my own other device, and this one ("This device").
    let mine = h.app.db.session(h.walid.id).await;
    let mine_id = h.app.db.session_id_of(&mine).await;
    let account = h.app.console_get("/admin/account", &h.cookie).await.text();
    assert!(account.contains("This device"));
    assert!(account.contains("action=\"/admin/sign-out\""));
    let r = h
        .app
        .console_post(
            &format!("/admin/account/devices/{mine_id}/sign-out"),
            &h.cookie,
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), "/admin/account?done=signed-out");
    assert_eq!(
        h.app.get_as("/api/v1/me", &mine).await.status,
        StatusCode::UNAUTHORIZED
    );
    // Unknown device.
    let r = h
        .app
        .console_post(
            &format!("/admin/account/devices/{}/sign-out", Uuid::now_v7()),
            &h.cookie,
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn spaces_and_their_members() {
    let h = home().await;
    // A new shared space.
    let r = h
        .app
        .console_post("/admin/spaces", &h.cookie, &[("name", "Garage")])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let page = location(&r).to_owned();
    assert!(page.ends_with("?done=space-created"));
    let garage: Uuid = page
        .trim_start_matches("/admin/spaces/")
        .split('?')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let shared = h
        .app
        .console_get("/admin/spaces?tab=shared", &h.cookie)
        .await
        .text();
    assert!(shared.contains("Garage") && shared.contains("House"));

    // Add Bob through htmx: the members section comes back.
    let r = h
        .app
        .console_post_htmx(
            &format!("/admin/spaces/{garage}/members"),
            &h.cookie,
            &[
                ("person", &h.bob.id.to_string()),
                ("role", "viewer"),
                ("until", ""),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let part = r.text();
    assert!(starts_with_element(&part, "section", "members"), "{part}");
    assert!(part.contains("Bob") && part.contains("Added."));
    let role = h
        .text(
            &format!(
                "SELECT role FROM core.space_members WHERE space_id = '{garage}' AND user_id = $1"
            ),
            h.bob.id,
        )
        .await;
    assert_eq!(role, "viewer");

    // Change his role and give an end date.
    let version: i32 = sqlx::query_scalar(
        "SELECT version FROM core.space_members WHERE space_id = $1 AND user_id = $2",
    )
    .bind(garage)
    .bind(h.bob.id)
    .fetch_one(h.app.db.superuser())
    .await
    .unwrap();
    let r = h
        .app
        .console_post(
            &format!("/admin/spaces/{garage}/members/{}", h.bob.id),
            &h.cookie,
            &[
                ("role", "editor"),
                ("until", "2099-01-31"),
                ("version", &version.to_string()),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text());
    let (role, until): (String, String) = sqlx::query_as(
        "SELECT role, to_char(expires_at AT TIME ZONE 'Europe/Brussels', 'YYYY-MM-DD HH24:MI') \
         FROM core.space_members WHERE space_id = $1 AND user_id = $2",
    )
    .bind(garage)
    .bind(h.bob.id)
    .fetch_one(h.app.db.superuser())
    .await
    .unwrap();
    assert_eq!(
        (role.as_str(), until.as_str()),
        ("editor", "2099-01-31 23:59")
    );
    let page = h
        .app
        .console_get(&format!("/admin/spaces/{garage}"), &h.cookie)
        .await
        .text();
    assert!(page.contains("until 31 Jan 2099"));
    assert!(page.contains("value=\"2099-01-31\""));

    // Remove him.
    let r = h
        .app
        .console_post_htmx(
            &format!("/admin/spaces/{garage}/members/{}/remove", h.bob.id),
            &h.cookie,
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text().contains("Removed."));
    let left = h
        .scalar_i64(
            &format!("SELECT count(*) FROM core.space_members WHERE space_id = '{garage}' AND user_id = $1"),
            h.bob.id,
        )
        .await;
    assert_eq!(left, 0);

    // Rename, delete (with a confirmation), restore.
    let version = h
        .text(
            "SELECT version::text FROM core.spaces WHERE id = $1",
            garage,
        )
        .await;
    let r = h
        .app
        .console_post(
            &format!("/admin/spaces/{garage}"),
            &h.cookie,
            &[("name", "Shed"), ("version", &version)],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(
        h.text("SELECT name FROM core.spaces WHERE id = $1", garage)
            .await,
        "Shed"
    );
    let page = h
        .app
        .console_get(&format!("/admin/spaces/{garage}"), &h.cookie)
        .await
        .text();
    assert!(page.contains("<dialog id=\"delete-space\""));
    let version = h
        .text(
            "SELECT version::text FROM core.spaces WHERE id = $1",
            garage,
        )
        .await;
    let r = h
        .app
        .console_post(
            &format!("/admin/spaces/{garage}/delete"),
            &h.cookie,
            &[("version", &version)],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let deleted = h
        .scalar_i64(
            "SELECT count(*) FROM core.spaces WHERE id = $1 AND deleted_at IS NOT NULL",
            garage,
        )
        .await;
    assert_eq!(deleted, 1);
    let all = h.app.console_get(location(&r), &h.cookie).await.text();
    assert!(all.contains("Deleted spaces") && all.contains("Restore space"));
    let r = h
        .app
        .console_post(&format!("/admin/spaces/{garage}/restore"), &h.cookie, &[])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let deleted = h
        .scalar_i64(
            "SELECT count(*) FROM core.spaces WHERE id = $1 AND deleted_at IS NOT NULL",
            garage,
        )
        .await;
    assert_eq!(deleted, 0);

    // Personal spaces show in Mine and All; Walid's is his.
    let mine = h
        .app
        .console_get("/admin/spaces?tab=mine", &h.cookie)
        .await
        .text();
    assert!(mine.contains("Personal"));
    // A space that does not exist: the console's own 404.
    let r = h
        .app
        .console_get(&format!("/admin/spaces/{}", Uuid::now_v7()), &h.cookie)
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.text().contains("That could not be found"));
    // "Go back" leads to the spaces, not to the same missing page.
    assert!(r.text().contains("<h1>This page is gone</h1>"));
    assert!(r.text().contains("href=\"/admin/spaces\""));
    let r = h
        .app
        .console_get("/admin/spaces/not-an-id", &h.cookie)
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn presets_can_be_changed() {
    let h = home().await;
    let kid = h.app.db.preset("Kid").await;
    let version = h
        .text("SELECT version::text FROM core.presets WHERE id = $1", kid)
        .await;
    let page = h.app.console_get("/admin/presets", &h.cookie).await.text();
    assert!(page.contains("Print labels on the household's label printer"));
    assert!(page.contains("From parts not installed yet"));
    let r = h
        .app
        .console_post(
            &format!("/admin/presets/{kid}"),
            &h.cookie,
            &[
                ("name", "Kid"),
                ("description", "Inventory and labels"),
                ("permission", "printing.print"),
                ("permission", "inventory.read"),
                ("version", &version),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text());
    assert_eq!(location(&r), "/admin/presets?done=preset-saved");
    let perms = h
        .text("SELECT (SELECT string_agg(p, ',' ORDER BY p) FROM unnest(permissions) p) FROM core.presets WHERE id = $1", kid)
        .await;
    assert_eq!(perms, "inventory.read,printing.print");
    let page = h.app.console_get(location(&r), &h.cookie).await.text();
    assert!(page.contains("The preset is saved."));
    assert!(page.contains("Inventory and labels"));
}

#[tokio::test]
async fn failed_jobs_can_be_tried_again() {
    let h = home().await;
    let job = h.failed_job("the network was down").await;
    let page = h.app.console_get("/admin/system", &h.cookie).await.text();
    assert!(page.contains("Console check"));
    assert!(page.contains("The network was down."));
    assert!(page.contains("Try again<span class=\"visually-hidden\"> Console check</span>"));
    let overview = h.app.console_get("/admin", &h.cookie).await.text();
    assert!(overview.contains("1 task failed"));

    let r = h
        .app
        .console_post_htmx(&format!("/admin/system/jobs/{job}/retry"), &h.cookie, &[])
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let part = r.text();
    assert!(
        starts_with_element(&part, "section", "failed-jobs"),
        "{part}"
    );
    assert!(part.contains("It will run again in a moment."));
    assert!(part.contains("Nothing has failed."));
    assert_eq!(
        h.text("SELECT status FROM core.jobs WHERE id = $1", job)
            .await,
        "queued"
    );

    // Again: it is not failed any more, said plainly.
    let r = h
        .app
        .console_post(&format!("/admin/system/jobs/{job}/retry"), &h.cookie, &[])
        .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert!(
        r.text()
            .contains("Only failed or cancelled jobs can be retried")
    );
    assert!(r.text().contains("href=\"/admin/system\""));
}

#[tokio::test]
async fn system_shows_checks_in_plain_words() {
    let h = home().await;
    sqlx::query(
        "INSERT INTO core.system_status (check_name, status, last_run_at, last_ok_at, last_error, last_error_at, details) VALUES \
         ('backup.offsite', 'ok', now() - interval '2 hours', now() - interval '2 hours', NULL, NULL, '{}'), \
         ('backup.dump', 'failed', now() - interval '1 hour', now() - interval '2 days', 'pg_dump: could not connect', now() - interval '1 hour', '{}'), \
         ('storage.files', 'ok', now(), now(), NULL, NULL, '{\"free_bytes\": 250000000000, \"total_bytes\": 2000000000000, \"free_percent\": 12.5}'), \
         ('storage.database', 'ok', now(), now(), NULL, NULL, '{\"bytes\": 1234000000}')",
    )
    .execute(h.app.db.superuser())
    .await
    .unwrap();
    let page = h.app.console_get("/admin/system", &h.cookie).await.text();
    assert!(page.contains("Database backup"));
    assert!(page.contains("Not working"));
    assert!(page.contains("pg_dump: could not connect"));
    assert!(
        page.contains("250 GB free of 2.0 TB (12% free)")
            || page.contains("250 GB free of 2.0 TB (13% free)")
    );
    assert!(page.contains("The database is 1.2 GB."));
    assert!(
        page.contains("Restore test"),
        "expected checks are listed before they report"
    );
    let overview = h.app.console_get("/admin", &h.cookie).await.text();
    assert!(overview.contains("Last off-site copy:"));
    assert!(overview.contains("Database backup: Last worked"));
}

#[tokio::test]
async fn the_activity_log_filters_and_pages() {
    let h = home().await;
    // 30 changes by Walid in House, 5 by Alice.
    sqlx::query(
        "INSERT INTO core.audit_log (actor_id, action, space_id, entity, entity_id) \
         SELECT $1, 'space.renamed', $2, 'space', $2 FROM generate_series(1, 30)",
    )
    .bind(h.walid.id)
    .bind(h.house)
    .execute(h.app.db.superuser())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO core.audit_log (actor_id, action, entity, entity_id) \
         SELECT $1, 'person.updated', 'person', $1 FROM generate_series(1, 5)",
    )
    .bind(h.alice.id)
    .execute(h.app.db.superuser())
    .await
    .unwrap();
    let page = h.app.console_get("/admin/system", &h.cookie).await.text();
    assert!(page.contains("Renamed a space"));
    assert!(page.contains("Changed a person: <strong>Alice</strong>"));
    let older = page
        .split("href=\"")
        .find(|s| s.starts_with("/admin/system?") && s.contains("after="))
        .map(|s| s.split('"').next().unwrap().replace("&amp;", "&"))
        .expect("an Older link");
    let r = h.app.console_get(&older, &h.cookie).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text().contains("Newest"));
    // Filtered pages keep their filters both ways.
    let walid = h.walid.id;
    let page = h
        .app
        .console_get(&format!("/admin/system?person={walid}"), &h.cookie)
        .await
        .text();
    let older = page
        .split("href=\"")
        .find(|s| s.starts_with("/admin/system?") && s.contains("after="))
        .map(|s| s.split('"').next().unwrap().replace("&amp;", "&"))
        .expect("an Older link");
    assert!(older.contains(&format!("person={walid}")), "{older}");
    let r = h.app.console_get(&older, &h.cookie).await.text();
    assert!(
        r.contains(&format!(
            "href=\"/admin/system?person={walid}#audit\">Newest<"
        )),
        "Newest keeps the filter"
    );

    // Only Alice's, through htmx: just the activity section.
    let r = h
        .app
        .console_htmx_get(
            &format!("/admin/system?person={}&period=today", h.alice.id),
            &h.cookie,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let part = r.text();
    assert!(starts_with_element(&part, "section", "audit"), "{part}");
    assert!(part.contains("Changed a person"));
    assert!(!part.contains("Renamed a space"));
    assert!(part.contains("Clear filters"));
    let r = h
        .app
        .console_get(
            &format!("/admin/system?what=presets&space={}", h.house),
            &h.cookie,
        )
        .await;
    assert!(r.text().contains("Nothing matches these filters."));
}

#[tokio::test]
async fn test_label_makes_a_print_job() {
    let h = home().await;
    let page = h.app.console_get("/admin/printing", &h.cookie).await.text();
    assert!(page.contains("No printer set up yet"));
    h.printer().await;
    let page = h.app.console_get("/admin/printing", &h.cookie).await.text();
    assert!(page.contains("Ready"));
    assert!(page.contains("test device"), "the print computer's name");
    assert!(page.contains("Connected"));
    assert!(page.contains("Print test label"));
    assert!(!page.contains("thuis_s_"), "no tokens on the page");

    let r = h
        .app
        .console_post("/admin/printing/test", &h.cookie, &[("key", "k-1")])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), "/admin/printing?done=test-sent");
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM printing.print_jobs WHERE source_type = 'test' AND created_by = $1",
    )
    .bind(h.walid.id)
    .fetch_one(h.app.db.superuser())
    .await
    .unwrap();
    assert_eq!(jobs, 1);
    // The same form sent twice (a double click) prints once.
    let r = h
        .app
        .console_post("/admin/printing/test", &h.cookie, &[("key", "k-1")])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    // htmx: the live part comes back with the new job.
    let r = h
        .app
        .console_post_htmx("/admin/printing/test", &h.cookie, &[("key", "k-2")])
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let part = r.text();
    assert!(starts_with_element(&part, "div", "printing-live"), "{part}");
    // The confirmation goes to the page's message area: the next refresh
    // replaces the live part.
    assert!(part.contains(
        "<div hx-swap-oob=\"innerHTML:#flash\"><p class=\"notice\">The test label is on its way"
    ));
    assert!(part.contains("Test label"));
    assert!(part.contains("Waiting"));
    let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM printing.print_jobs")
        .fetch_one(h.app.db.superuser())
        .await
        .unwrap();
    assert_eq!(jobs, 2);
}

#[tokio::test]
async fn htmx_refreshes_get_fragments() {
    let h = home().await;
    for (path, tag, id) in [
        ("/admin", "div", "overview-live"),
        ("/admin/printing", "div", "printing-live"),
        ("/admin/system", "section", "audit"),
    ] {
        let r = h.app.console_htmx_get(path, &h.cookie).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        assert_console_headers(&r, path);
        let body = r.text();
        assert!(starts_with_element(&body, tag, id), "{path}: {body}");
        assert!(!body.contains("<html"), "{path}");
        assert!(body.contains("hx-trigger=\"every 10s\"") || path == "/admin/system");
    }
}

#[tokio::test]
async fn assets_are_vendored_hashed_and_cached() {
    let h = home().await;
    let page = h.app.console_get("/admin", &h.cookie).await.text();
    let urls: Vec<String> = page
        .split("=\"/admin/assets/")
        .skip(1)
        .map(|s| format!("/admin/assets/{}", s.split('"').next().unwrap()))
        .collect();
    assert_eq!(urls.len(), 3, "css, htmx and console.js: {urls:?}");
    assert!(urls.iter().any(|u| u.contains("/htmx-2.0.11.")));
    for url in &urls {
        let r = h.app.get(url).await;
        assert_eq!(r.status, StatusCode::OK, "{url}");
        assert_eq!(
            r.header("cache-control"),
            Some("public, max-age=31536000, immutable"),
            "{url}"
        );
        assert_console_headers(&r, url);
        let kind = r.header("content-type").unwrap();
        assert!(
            kind.starts_with("text/css") || kind.starts_with("text/javascript"),
            "{url}"
        );
        let body = r.text();
        assert!(
            !body.contains("http://") || url.contains("htmx"),
            "{url}: no external requests"
        );
    }
    let css = urls.iter().find(|u| u.ends_with(".css")).unwrap();
    let css = h.app.get(css).await.text();
    assert!(!css.contains("@import") && !css.contains("@font-face") && !css.contains("url("));
    assert!(css.contains("#e84700"));
    let r = h.app.get("/admin/assets/htmx.js").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_console_headers(&r, "missing asset");
    // htmx is configured without eval, inline styles or scripts.
    assert!(page.contains("name=\"htmx-config\""));
    assert!(page.contains("&quot;allowEval&quot;:false"));
    assert!(page.contains("&quot;includeIndicatorStyles&quot;:false"));
}

#[tokio::test]
async fn unknown_console_pages_are_the_consoles_own() {
    let h = home().await;
    let r = h.app.console_get("/admin/nothing-here", &h.cookie).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_page(&r, "404");
    assert!(r.text().contains("That could not be found"));
    // Signed out, even a missing page goes to sign-in (nothing leaks).
    let r = h.app.get("/admin/nothing-here").await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    // The JSON API keeps its own 404.
    let r = h.app.get("/api/v1/nothing-here").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.header("content-security-policy").is_none());
}

#[tokio::test]
async fn wrong_methods_stay_behind_the_gate() {
    let h = home().await;
    // Signed out: to sign-in, whatever the method, with the headers.
    for (method, path) in [
        (Method::GET, "/admin/printing/test"),
        (Method::PUT, "/admin/spaces"),
        (Method::DELETE, "/admin/people"),
    ] {
        let r = h
            .app
            .request(
                browser(method.clone(), path, None)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{method} {path}");
        assert!(
            location(&r).starts_with("/admin/sign-in"),
            "{method} {path}"
        );
        assert_console_headers(&r, path);
    }
    // Not the admin: the admin-only page.
    let r = h
        .app
        .console_get("/admin/printing/test", &h.alice_cookie)
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_page(&r, "member, wrong method");
    assert!(r.text().contains("This is for the admin"));
    // The admin opening a form's address: the console's own page, with a
    // way back to the section.
    let r = h.app.console_get("/admin/printing/test", &h.cookie).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_page(&r, "admin, wrong method");
    assert!(r.text().contains("<h1>This page is gone</h1>"));
    assert!(r.text().contains("href=\"/admin/printing\""));
    // A wrong unsafe method needs our origin and the token like any other.
    let r = h
        .app
        .request(
            browser(Method::PUT, "/admin/spaces", Some(&h.cookie))
                .header(header::ORIGIN, ORIGIN)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_console_headers(&r, "PUT without a token");
    // Outside the gate: an HTML page with the same headers.
    for (method, path) in [
        (Method::POST, "/admin/sign-in"),
        (Method::GET, "/admin/sign-out"),
        (Method::POST, "/admin/assets/console.css"),
    ] {
        let r = h
            .app
            .request(
                browser(method.clone(), path, None)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        assert_console_headers(&r, path);
        assert!(
            r.header("content-type")
                .is_some_and(|v| v.starts_with("text/html")),
            "{method} {path}"
        );
    }
    // The API keeps its problem JSON.
    let r = h
        .app
        .request(
            browser(Method::DELETE, "/api/openapi.json", None)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(r.header("content-security-policy").is_none());
    assert!(r.header("content-type").is_some_and(|v| v.contains("json")));
}

#[tokio::test]
async fn background_refreshes_do_not_keep_a_session_alive() {
    let h = home().await;
    // A sliding web session (12 hours after the last use), used 2 minutes
    // ago.
    let session = h.app.db.session_id_of(&h.cookie).await;
    h.as_system(
        "UPDATE core.sessions SET last_seen_at = now() - interval '2 minutes', \
         expires_at = now() + interval '1 hour', idle_timeout_seconds = 43200 WHERE id = $1",
        session,
    )
    .await;
    let before = h.session_times(session).await;
    let refresh = |path: &str, id: &str| {
        browser(Method::GET, path, Some(&h.cookie))
            .header("hx-request", "true")
            .header("hx-trigger", id)
            .body(Body::empty())
            .unwrap()
    };
    for (path, id) in [
        ("/admin", "overview-live"),
        ("/admin/printing", "printing-live"),
    ] {
        let r = h.app.request(refresh(path, id)).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
    }
    assert_eq!(
        h.session_times(session).await,
        before,
        "a refresh is not someone using the console"
    );
    // What the person does through htmx (a filter, a button) counts.
    let r = h
        .app
        .request(
            browser(Method::GET, "/admin/system", Some(&h.cookie))
                .header("hx-request", "true")
                .header("hx-trigger", "audit-filters")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let after = h.session_times(session).await;
    assert!(
        after.0 > before.0 + 60.0 && after.1 > before.1,
        "{before:?} -> {after:?}"
    );
    // Past the idle limit, a refresh finds the session over.
    h.as_system(
        "UPDATE core.sessions SET expires_at = now() - interval '1 second' WHERE id = $1",
        session,
    )
    .await;
    let r = h.app.request(refresh("/admin", "overview-live")).await;
    assert_eq!(
        r.header("hx-redirect"),
        Some("/admin/sign-in?next=%2Fadmin")
    );
}

/// `POST /admin/sign-out` with a form body.
fn sign_out(cookie: Option<&str>, origin: Option<&str>, token: Option<&str>) -> Request<Body> {
    let mut builder = browser(Method::POST, "/admin/sign-out", cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    let body = token.map_or_else(String::new, |t| {
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair(csrf::FORM_FIELD, t)
            .finish()
    });
    builder.body(Body::from(body)).unwrap()
}

#[tokio::test]
async fn signing_out_ends_the_session_and_never_shows_an_error() {
    let h = home().await;
    let token = csrf_token(&h.cookie);
    let session = h.app.db.session_id_of(&h.cookie).await;
    let live = || async {
        h.scalar_i64(
            "SELECT count(*) FROM core.sessions WHERE id = $1 AND revoked_at IS NULL",
            session,
        )
        .await
    };
    // A live session needs our origin and its token.
    for (what, origin, form) in [
        ("no token", Some(ORIGIN), None),
        ("wrong token", Some(ORIGIN), Some("nope")),
        (
            "another site",
            Some("https://evil.example"),
            Some(token.as_str()),
        ),
    ] {
        let r = h.app.request(sign_out(Some(&h.cookie), origin, form)).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{what}");
        assert_page(&r, what);
        assert!(r.text().contains("This page is out of date"), "{what}");
        assert_eq!(live().await, 1, "{what}: still signed in");
    }
    let r = h
        .app
        .request(sign_out(Some(&h.cookie), Some(ORIGIN), Some(&token)))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert_eq!(location(&r), "/admin/sign-in?done=signed-out");
    assert_console_headers(&r, "signed out");
    assert!(
        r.header("set-cookie")
            .is_some_and(|c| c.starts_with(thuis_api::extract::SESSION_COOKIE)),
        "the cookie is cleared"
    );
    assert_eq!(live().await, 0, "the session is over");
    // The same tab again (or another tab of the same browser), and a
    // browser without a session: the sign-in page, never an error.
    for (what, cookie) in [
        ("already signed out", Some(h.cookie.as_str())),
        ("made-up cookie", Some("thuis_s_madeup")),
        ("no cookie", None),
    ] {
        let r = h.app.request(sign_out(cookie, None, None)).await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{what}");
        assert_eq!(location(&r), "/admin/sign-in?done=signed-out", "{what}");
        assert_console_headers(&r, what);
    }
    let r = h.app.get("/admin/sign-in?done=signed-out").await;
    assert_page(&r, "signed out");
    assert!(r.text().contains("You are signed out."));
}

#[tokio::test]
async fn pocket_id_is_the_other_way_in_while_it_is_set_up() {
    let oidc = thuis_testkit::areas::identity::MockOidc::start().await;
    let app = TestApp::with_modules_and_env(ModuleRegistry::new(), oidc.env()).await;
    let r = app.get("/admin/sign-in?next=%2Fadmin%2Fpeople").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_page(&r, "sign-in");
    let body = r.text();
    assert!(body.contains("href=\"/auth/login?return_to=%2Fadmin%2Fpeople\""));
    assert!(body.contains(">Sign in with Pocket ID<"));
    assert!(body.contains("data:image/svg+xml;base64,"), "{body}");
    // Only console paths come back.
    for next in [
        "https%3A%2F%2Fevil.example",
        "%2Fadmin%2F..%2Fauth%2Flogin",
        "%2Fadmin%2F%2e%2e%2Fapi",
    ] {
        let r = app.get(&format!("/admin/sign-in?next={next}")).await;
        assert!(
            r.text().contains("href=\"/auth/login?return_to=%2Fadmin\""),
            "{next}"
        );
    }
}

#[tokio::test]
async fn invites_that_ended_offer_a_new_one() {
    let h = home().await;
    let r = h
        .app
        .console_post("/admin/people/new", &h.cookie, &[("name", "Sam")])
        .await;
    let invite_page = location(&r).to_owned();
    let invite: Uuid = invite_page
        .trim_start_matches("/admin/invites/")
        .parse()
        .unwrap();
    let sam: Uuid = h
        .text(
            "SELECT user_id::text FROM core.invites WHERE id = $1",
            invite,
        )
        .await
        .parse()
        .unwrap();
    let overview = h.app.console_get("/admin", &h.cookie).await.text();
    assert!(
        overview.contains(&format!("id=\"ov-invite-{invite}\"")),
        "links in the refreshed cards keep their focus"
    );
    // It runs out before Sam scans it.
    sqlx::query("UPDATE core.invites SET expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(invite)
        .execute(h.app.db.superuser())
        .await
        .unwrap();
    let r = h.app.console_get(&invite_page, &h.cookie).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_page(&r, "invite ran out");
    let body = r.text();
    assert!(body.contains("This invite is no longer open"));
    assert!(body.contains(&format!("action=\"/admin/people/{sam}/link\"")));
    assert!(body.contains(&format!("href=\"/admin/people/{sam}\"")));
    assert!(body.contains("Back to Sam"));
    let person = h
        .app
        .console_get(&format!("/admin/people/{sam}"), &h.cookie)
        .await;
    assert_page(&person, "invited person");
    let person = person.text();
    assert!(person.contains("Their invite is no longer open"));
    assert!(person.contains(&format!("action=\"/admin/people/{sam}/link\"")));
    assert!(
        !person.contains("pocket-h"),
        "one way to invite them, not two"
    );
    // A new one, straight to its QR code.
    let r = h
        .app
        .console_post(&format!("/admin/people/{sam}/link"), &h.cookie, &[])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let fresh = location(&r).to_owned();
    let fresh_id: Uuid = fresh.trim_start_matches("/admin/invites/").parse().unwrap();
    let body = h.app.console_get(&fresh, &h.cookie).await.text();
    assert!(body.contains("data:image/svg+xml;base64,"));

    // Deactivating Sam ends his open invite: not listed, not usable.
    let r = h
        .app
        .console_post(&format!("/admin/people/{sam}/deactivate"), &h.cookie, &[])
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let open = h
        .scalar_i64(
            "SELECT count(*) FROM core.invites WHERE user_id = $1 \
             AND revoked_at IS NULL AND used_at IS NULL",
            sam,
        )
        .await;
    assert_eq!(open, 0);
    let people = h.app.console_get("/admin/people", &h.cookie).await.text();
    assert!(!people.contains(&format!("/admin/invites/{fresh_id}")));
    let body = h.app.console_get(&fresh, &h.cookie).await.text();
    assert!(body.contains("This invite is no longer open"));
    assert!(
        !body.contains("/link\""),
        "no new invite for someone deactivated"
    );

    // An open invite whose QR code this server no longer has (it was made
    // before a restart): said plainly, with a way to make a new one.
    let noor = h.app.db.user("Noor").await;
    sqlx::query("UPDATE core.users SET status = 'invited' WHERE id = $1")
        .bind(noor.id)
        .execute(h.app.db.superuser())
        .await
        .unwrap();
    let kept: Uuid = sqlx::query_scalar(
        "INSERT INTO core.invites (user_id, code_hash, created_by, expires_at) \
         VALUES ($1, sha256(convert_to(gen_random_uuid()::text, 'UTF8')), $2, \
                 now() + interval '10 minutes') RETURNING id",
    )
    .bind(noor.id)
    .bind(h.walid.id)
    .fetch_one(h.app.db.superuser())
    .await
    .unwrap();
    let person = h
        .app
        .console_get(&format!("/admin/people/{}", noor.id), &h.cookie)
        .await
        .text();
    assert!(person.contains("This QR code can't be shown again."));
    assert!(!person.contains(&format!("href=\"/admin/invites/{kept}\"")));
    assert!(person.contains(&format!("action=\"/admin/people/{}/link\"", noor.id)));
    let people = h.app.console_get("/admin/people", &h.cookie).await.text();
    assert!(!people.contains(&format!("href=\"/admin/invites/{kept}\"")));
    // Someone deactivated some other way keeps no invite in the lists.
    sqlx::query("UPDATE core.users SET status = 'disabled' WHERE id = $1")
        .bind(noor.id)
        .execute(h.app.db.superuser())
        .await
        .unwrap();
    let overview = h.app.console_get("/admin", &h.cookie).await.text();
    assert!(!overview.contains(&format!("ov-invite-{kept}")));
    assert!(overview.contains("No open invites."));
}

#[tokio::test]
async fn personal_and_deleted_spaces_offer_only_what_works() {
    let h = home().await;
    let mine = h.my_space().await;
    let r = h
        .app
        .console_get(&format!("/admin/spaces/{mine}"), &h.cookie)
        .await;
    assert_page(&r, "personal space");
    let body = r.text();
    assert!(body.contains("A personal space belongs to its person alone"));
    assert!(!body.contains(&format!("action=\"/admin/spaces/{mine}/members")));
    assert!(body.contains("id=\"space-name\""), "it can be renamed");

    // A shared space: members are named groups, dialogs are described.
    let body = h
        .app
        .console_get(&format!("/admin/spaces/{}", h.house), &h.cookie)
        .await
        .text();
    let alice = h.alice.id;
    assert!(body.contains(&format!(
        "<li role=\"group\" aria-labelledby=\"m-{alice}-name\">"
    )));
    assert!(body.contains("Remove<span class=\"visually-hidden\"> Alice</span>"));
    assert!(body.contains("aria-describedby=\"delete-space-text\""));
    assert!(body.contains("<p id=\"delete-space-text\">"));

    // Deleted: restore first; the page says until when that works.
    let version = h
        .text(
            "SELECT version::text FROM core.spaces WHERE id = $1",
            h.house,
        )
        .await;
    let r = h
        .app
        .console_post(
            &format!("/admin/spaces/{}/delete", h.house),
            &h.cookie,
            &[("version", &version)],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = h
        .app
        .console_get(&format!("/admin/spaces/{}", h.house), &h.cookie)
        .await;
    assert_page(&r, "deleted space");
    let body = r.text();
    assert!(body.contains("Restore the space to change its name or its members."));
    assert!(!body.contains("id=\"space-name\""));
    assert!(!body.contains(&format!("action=\"/admin/spaces/{}/members", h.house)));
    assert!(body.contains("can be restored until"));
    assert!(!body.contains("forever"));
    let list = h
        .app
        .console_get("/admin/spaces?tab=all", &h.cookie)
        .await
        .text();
    assert!(list.contains("can be restored until"));
    assert!(list.contains("Restore space<span class=\"visually-hidden\"> House</span>"));

    // The admin's role in a space they are not in.
    h.app.db.shared_space("Attic").await;
    let list = h
        .app
        .console_get("/admin/spaces?tab=all", &h.cookie)
        .await
        .text();
    assert!(list.contains("Your role"));
    assert!(list.contains("Not a member"));
    assert!(!list.contains("No access"));
}

#[tokio::test]
async fn activity_names_what_changed() {
    let h = home().await;
    let mine = h.my_space().await;
    sqlx::query(
        "INSERT INTO core.audit_log (actor_id, action, space_id, entity, details) VALUES \
         ($1, 'identity.agent_token.created', NULL, 'session', \
          jsonb_build_object('user_id', $1, 'name', 'Desk computer')), \
         ($1, 'preset.updated', NULL, 'preset', '{\"name\": \"Kid\"}'), \
         (NULL, 'system.purged', NULL, 'file', '{}'), \
         ($1, 'printing.job_created', $2, 'print_job', '{}')",
    )
    .bind(h.walid.id)
    .bind(mine)
    .execute(h.app.db.superuser())
    .await
    .unwrap();
    let r = h.app.console_get("/admin/system", &h.cookie).await;
    assert_page(&r, "activity");
    let page = r.text();
    assert!(page.contains("Connected a computer: <strong>Desk computer</strong>"));
    assert!(page.contains("Changed a preset: <strong>Kid</strong>"));
    assert!(page.contains("Removed something deleted over 30 days ago"));
    assert!(page.contains("Printed a label"));
    assert!(page.contains("Walid's space"));
    // One page only: no empty page navigation.
    assert!(!page.contains("class=\"pager\""));
}

#[tokio::test]
async fn printing_says_what_went_wrong_in_words() {
    let h = home().await;
    h.printer().await;
    sqlx::query("UPDATE printing.printers SET model = 'gk420d'")
        .execute(h.app.db.superuser())
        .await
        .unwrap();
    let known = h
        .failed_print("the printer is stopped in CUPS (cupsenable starts it again)")
        .await;
    let unknown = h
        .failed_print("lp: Error - The printer or class does not exist.")
        .await;
    let r = h.app.console_get("/admin/printing", &h.cookie).await;
    assert_page(&r, "printing");
    let body = r.text();
    // The agent's words become a sentence; unknown ones are kept for
    // troubleshooting, under a sentence.
    assert!(body.contains("The printer is paused on the print computer."));
    assert!(body.contains("The print computer could not print the label."));
    assert!(body.contains("Details for troubleshooting"));
    assert!(body.contains("lp: Error - The printer or class does not exist."));
    assert!(body.contains(&format!("<details id=\"job-{known}-why\">")));
    assert!(body.contains(&format!("id=\"job-{unknown}-raw\"")));
    assert!(body.contains("GK420d") && !body.contains("gk420d"));
    assert!(body.contains("Walid's space"));
    // Everything on the page refreshes together, the print computer too.
    let part = h
        .app
        .console_htmx_get("/admin/printing", &h.cookie)
        .await
        .text();
    assert!(starts_with_element(&part, "div", "printing-live"), "{part}");
    assert!(part.contains("id=\"computer-h\""));
    assert!(part.contains("Connected"));
}

#[tokio::test]
async fn the_print_computer_is_disconnected_on_purpose() {
    let h = home().await;
    let agent = h.printer().await;
    let agent_id = h.app.db.session_id_of(&agent).await;
    for path in [
        "/admin/account".to_owned(),
        format!("/admin/people/{}", h.walid.id),
    ] {
        let r = h.app.console_get(&path, &h.cookie).await;
        assert_page(&r, &path);
        let body = r.text();
        assert!(
            body.contains(&format!("<dialog id=\"disconnect-{agent_id}\"")),
            "{path}: asks first"
        );
        assert!(body.contains("Disconnect test device?"), "{path}");
        assert!(
            body.contains("Disconnect<span class=\"visually-hidden\"> test device</span>"),
            "{path}"
        );
    }
}

// A module with a console page: mounted under /admin/<key>, in the
// navigation, behind the same gate.

struct Notes;

impl Module<AppState> for Notes {
    fn key(&self) -> &'static str {
        "notes"
    }

    fn permissions(&self) -> &'static [Permission] {
        &[]
    }

    fn routes(&self) -> OpenApiRouter<AppState> {
        OpenApiRouter::new()
    }

    fn manifest(&self, _cx: &ManifestContext<'_>) -> ClientEntry {
        ClientEntry {
            key: String::new(),
            title: "Notes".into(),
            icon: "note".into(),
            order: 50,
            home_card: false,
        }
    }

    fn console(&self) -> Option<ConsolePages<AppState>> {
        Some(ConsolePages {
            title: "Notes",
            router: Router::new()
                .route("/", get(notes_page).post(notes_post))
                .route("/upload", post(notes_upload)),
        })
    }
}

async fn notes_page(cx: Console) -> Response {
    cx.page(
        Section::Module("notes"),
        "Notes",
        html! {
            h1 { "Notes of " (cx.actor().display_name()) }
        },
    )
}

async fn notes_post(cx: Console, form: Fields) -> Response {
    cx.page(
        Section::Module("notes"),
        "Notes",
        html! {
            p.got { "Got " (form.text("text")) }
        },
    )
}

/// An upload: the handler reads the whole body itself.
async fn notes_upload(cx: Console, body: Bytes) -> Response {
    cx.page(
        Section::Module("notes"),
        "Notes",
        html! { p.got { "Got " (body.len()) " bytes" } },
    )
}

#[tokio::test]
async fn modules_add_pages_behind_the_same_gate() {
    let modules = ModuleRegistry::new().register(Notes).unwrap();
    let h = home_with(TestApp::with_modules(modules).await).await;
    let r = h.app.console_get("/admin/notes", &h.cookie).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_page(&r, "module page");
    let body = r.text();
    assert!(body.contains("Notes of Walid"));
    assert!(body.contains("<a href=\"/admin/notes\" aria-current=\"page\">Notes</a>"));
    // Other pages list it too.
    let people = h.app.console_get("/admin/people", &h.cookie).await.text();
    assert!(people.contains("<a href=\"/admin/notes\">Notes</a>"));
    // Same rules: not the admin, signed out, no token.
    assert_eq!(
        h.app
            .console_get("/admin/notes", &h.alice_cookie)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        h.app.get("/admin/notes").await.status,
        StatusCode::SEE_OTHER
    );
    let r = h
        .app
        .console_post_with(
            "/admin/notes",
            &h.cookie,
            &[("text", "hi")],
            Some(ORIGIN),
            Csrf::Missing,
            false,
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = h
        .app
        .console_post("/admin/notes", &h.cookie, &[("text", "<b>hi</b>")])
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.text().contains("Got &lt;b&gt;hi&lt;/b&gt;"));
    // Wrong methods: the same gate, and the console's own page.
    let r = h
        .app
        .request(
            browser(Method::DELETE, "/admin/notes", None)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = h.app.console_get("/admin/notes/upload", &h.cookie).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_page(&r, "module, wrong method");
    assert!(r.text().contains("href=\"/admin/notes\""));

    // An upload carries the token in the header: the gate neither reads
    // nor limits its body.
    let boundary = "thuis-test-boundary";
    let multipart = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"_csrf\"\r\n\r\n{}\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\n\
         Content-Type: text/plain\r\n\r\n{}\r\n--{boundary}--\r\n",
        csrf_token(&h.cookie),
        "x".repeat(300 * 1024)
    );
    let upload = |token: Option<&str>| {
        let mut builder = browser(Method::POST, "/admin/notes/upload", Some(&h.cookie))
            .header(header::ORIGIN, ORIGIN)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            );
        if let Some(token) = token {
            builder = builder.header(csrf::HEADER, token);
        }
        builder.body(Body::from(multipart.clone())).unwrap()
    };
    let r = h.app.request(upload(Some(&csrf_token(&h.cookie)))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert!(r.text().contains(&format!("Got {} bytes", multipart.len())));
    // A `_csrf` part inside a multipart body is not looked for: the
    // header is the way.
    let r = h.app.request(upload(None)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let r = h.app.request(upload(Some("not-the-token"))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // A plain form is read for its `_csrf` field, up to 256 KB.
    let big = "y".repeat(300 * 1024);
    let r = h
        .app
        .console_post("/admin/notes", &h.cookie, &[("text", &big)])
        .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    // A form with the token in the header has the same limit.
    let r = h
        .app
        .console_post_htmx("/admin/notes", &h.cookie, &[("text", &big)])
        .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
}
