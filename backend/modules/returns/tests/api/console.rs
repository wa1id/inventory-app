//! The returns pages of the admin console (`/admin/returns`): every page
//! and action as the admin, the plain 403 for members, CSRF on every post,
//! uploads, the frame's checks and the remember switch, printing, the note
//! and the refund, saved positions, and escaping.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use thuis_api::console::CSP;
use thuis_render::{FakePage, FakeRenderer, Rect, Size};
use thuis_testkit::TestResponse;
use thuis_testkit::areas::console::{Csrf, ORIGIN};
use thuis_testkit::areas::platform::samples;
use uuid::Uuid;

use crate::common::*;

/// The fixture the dev seed uploads too: an A4 page with a return label in
/// its top-left quarter.
const LABEL_PDF: &[u8] = include_bytes!("../../../../scripts/fixtures/return-label-a4.pdf");

/// Two pages: instructions, then a sideways label.
const TWO_PAGES_PDF: &[u8] =
    include_bytes!("../../../../scripts/fixtures/return-label-2-pages.pdf");

const BASE: &str = "/admin/returns";

/// What a person reads on a page (tags dropped).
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
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_uuid(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_hexdigit() || c == '-'))
        .any(|w| w.len() == 36 && w.parse::<Uuid>().is_ok())
}

/// A console page: its headers, nothing inline, and the copy rules.
fn assert_page(r: &TestResponse, what: &str) {
    assert_eq!(r.status, StatusCode::OK, "{what}: {}", r.text());
    assert_eq!(r.header("content-security-policy"), Some(CSP), "{what}");
    assert_eq!(r.header("cache-control"), Some("no-store"), "{what}");
    assert!(
        r.header("content-type")
            .is_some_and(|v| v.starts_with("text/html")),
        "{what}"
    );
    let body = r.text();
    assert!(body.starts_with("<!DOCTYPE html>"), "{what}");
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
    let text = visible_text(&body);
    assert!(!has_uuid(&text), "{what}: an id in the text: {text}");
    for word in [
        "ZPL",
        "pdfium",
        "crop",
        "dpi",
        "JSON",
        "HTTP",
        "undefined",
        "null",
        "_cents",
        "refund_days",
        "tracking_number",
    ] {
        assert!(!text.contains(word), "{what}: {word:?} in the text: {text}");
    }
    assert!(
        body.contains(&format!("href=\"{BASE}\"")),
        "{what}: the Returns link in the navigation"
    );
}

/// The admin's console cookie, and the household.
struct Console {
    h: Household,
    cookie: String,
}

impl Console {
    async fn new() -> Self {
        Self::with(household().await).await
    }

    async fn with(h: Household) -> Self {
        let cookie = h.app.db.web_session(h.admin.id).await;
        Self { h, cookie }
    }

    async fn get(&self, path: &str) -> TestResponse {
        self.h.app.console_get(path, &self.cookie).await
    }

    async fn post(&self, path: &str, fields: &[(&str, &str)]) -> TestResponse {
        self.h.app.console_post(path, &self.cookie, fields).await
    }

    async fn post_htmx(&self, path: &str, fields: &[(&str, &str)]) -> TestResponse {
        self.h
            .app
            .console_post_htmx(path, &self.cookie, fields)
            .await
    }

    async fn upload(
        &self,
        path: &str,
        fields: &[(&str, &str)],
        files: &[(&str, &str, &str, &[u8])],
    ) -> TestResponse {
        self.h
            .app
            .console_upload(path, &self.cookie, fields, files, Csrf::Header)
            .await
    }

    /// Uploads `bytes` as a label into Home; the new case's id.
    async fn upload_label(&self, bytes: &[u8], name: &str) -> Uuid {
        let home = self.h.home.to_string();
        let r = self
            .upload(
                &format!("{BASE}/upload"),
                &[("space_id", &home)],
                &[("file", name, "application/pdf", bytes)],
            )
            .await;
        assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
        let to = r.header("hx-redirect").unwrap().to_owned();
        let id = to
            .strip_prefix(&format!("{BASE}/"))
            .and_then(|rest| rest.strip_suffix("/label"))
            .unwrap_or_else(|| panic!("redirected to {to}"));
        id.parse().unwrap()
    }

    /// The case as the API shows it.
    async fn case(&self, id: Uuid) -> Value {
        let r = self
            .h
            .app
            .get_as(&api(&format!("/cases/{id}")), &self.h.admin_token)
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text());
        r.value()
    }

    async fn version(&self, id: Uuid) -> String {
        version(&self.case(id).await).to_string()
    }

    /// The live saved positions of every space: id, name, version.
    async fn positions(&self) -> Vec<(Uuid, String, i32)> {
        sqlx::query_as(
            "SELECT id, name, version FROM returns.templates WHERE deleted_at IS NULL ORDER BY id",
        )
        .fetch_all(self.h.app.db.superuser())
        .await
        .unwrap()
    }

    async fn jobs(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM printing.print_jobs")
            .fetch_one(self.h.app.db.superuser())
            .await
            .unwrap()
    }
}

/// A plain post's answer: 303 to `to` (prefix).
fn assert_redirect(r: &TestResponse, to: &str) {
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text());
    let location = r.header("location").unwrap_or_default();
    assert!(location.starts_with(to), "{location} is not {to}");
}

/// The editor's form for `label`'s current frame (Next without moving),
/// with the switch on when `remember`.
fn unmoved(label: &Value, remember: bool) -> Vec<(&'static str, String)> {
    let crop = &label["crop"];
    let mut fields = vec![
        ("version", label["version"].to_string()),
        ("page_index", crop["page_index"].to_string()),
        ("x", crop["rect"]["x"].to_string()),
        ("y", crop["rect"]["y"].to_string()),
        ("width", crop["rect"]["width"].to_string()),
        ("height", crop["rect"]["height"].to_string()),
        ("rotation", crop["rotation"].to_string()),
    ];
    if remember {
        fields.push(("remember", "1".to_owned()));
    }
    fields
}

fn pairs<'a>(fields: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    fields.iter().map(|(n, v)| (*n, v.as_str())).collect()
}

#[tokio::test]
async fn every_page_works_for_the_admin() {
    let c = Console::new().await;
    let app = &c.h.app;
    let id = c.upload_label(LABEL_PDF, "zalando-retour.pdf").await;
    // A second return with a note and an amount, and a third whose refund
    // came.
    let other = new_case(app, &c.h.admin_token, c.h.home).await;
    let other_id = case_id(&other);
    let r = act(
        app,
        &c.h.admin_token,
        Method::PATCH,
        &format!("/cases/{other_id}"),
        version(&other),
        Some(json!({ "notes": "Winter coat\nsize M", "expected_amount_cents": 8995 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    let came = new_case(app, &c.h.admin_token, c.h.home).await;
    let came_id = case_id(&came);
    let r = act(
        app,
        &c.h.admin_token,
        Method::PATCH,
        &format!("/cases/{came_id}"),
        version(&came),
        Some(json!({ "notes": "Rain boots", "refund_received": true })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());

    let home = c.h.home;
    for path in [
        BASE.to_owned(),
        format!("{BASE}?show=waiting"),
        format!("{BASE}?show=all"),
        format!("{BASE}?show=all&space={home}"),
        format!("{BASE}?show=nonsense&space=nonsense"),
        format!("{BASE}/positions"),
        format!("{BASE}/{id}"),
        format!("{BASE}/{id}/label"),
        format!("{BASE}/{other_id}"),
        format!("{BASE}/{came_id}"),
    ] {
        let r = c.get(&path).await;
        assert_page(&r, &path);
    }

    // The list: the money waiting, newest first, named by the note.
    let list = c.get(BASE).await.text();
    assert!(list.contains("Money waiting"), "{list}");
    assert!(list.contains("€89.95"), "{list}");
    assert!(
        list.contains("from 1 return · 1 more has no amount yet"),
        "{list}"
    );
    assert!(list.contains("Not printed yet"));
    assert!(list.contains("Winter coat"));
    assert!(!list.contains("Rain boots"), "the refund came: not waiting");
    let newer = list.find("Winter coat").unwrap();
    let older = list.find(&format!("href=\"{BASE}/{id}\"")).unwrap();
    assert!(newer < older, "the newest return comes first");
    assert!(list.contains("data-drop"), "the upload takes dropped files");
    assert!(list.contains("hx-encoding=\"multipart/form-data\""));
    let all = c.get(&format!("{BASE}?show=all")).await.text();
    assert!(all.contains("Rain boots"), "{all}");
    assert!(all.contains("Received"));
    for gone in ["Refund late", "Drop off", "Shops", "Track the parcel"] {
        assert!(!all.contains(gone), "{gone}");
    }

    // A return named by its note: the import's name next to the space.
    let page = c.get(&format!("{BASE}/{other_id}")).await.text();
    let text = visible_text(&page);
    assert!(text.contains("Winter coat"), "{text}");
    assert!(text.contains("Zalando ·"), "{text}");
    assert!(page.contains("value=\"89.95\""));
    assert!(text.contains("Refund amount €89.95"), "{text}");
    assert!(text.contains("Mark refund as received"));
    assert!(page.contains("id=\"refund\""));
    assert!(page.contains("id=\"details\""));
    for gone in ["What happened", "Money received", "Dropped off", "Receipt"] {
        assert!(!text.contains(gone), "{gone}: {text}");
    }
    let page = c.get(&format!("{BASE}/{came_id}")).await.text();
    assert!(page.contains("Refund received on"), "{page}");
    assert!(page.contains(">Undo<"));

    // The editor: the hashed script, the frame in numbers, the controls.
    let editor = c.get(&format!("{BASE}/{id}/label")).await.text();
    assert!(
        editor.contains("src=\"/admin/assets/label-editor."),
        "{editor}"
    );
    for needle in [
        "data-label-editor",
        "data-action=\"rotate\"",
        "data-action=\"fit\"",
        "data-action=\"actual\"",
        "data-action=\"zoom-in\"",
        "data-action=\"zoom-out\"",
        "name=\"width\"",
        "name=\"rotation\"",
        "role=\"application\"",
        "Actual size",
        "Print size",
        "Remember this position for labels like this one",
    ] {
        assert!(editor.contains(needle), "{needle}");
    }

    // The pictures: a page of the file (cached, with a validator) and the
    // label exactly as it prints.
    let label = c.case(id).await["label"]["id"].as_str().unwrap().to_owned();
    let r = c.get(&format!("{BASE}/labels/{label}/pages/0?v=1")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("content-type"), Some("image/png"));
    assert_eq!(r.header("cache-control"), Some("private, max-age=86400"));
    let tag = r.header("etag").unwrap().to_owned();
    let again = app
        .request(
            Request::builder()
                .uri(format!("{BASE}/labels/{label}/pages/0?v=1"))
                .header(
                    "cookie",
                    format!("{}={}", thuis_api::extract::SESSION_COOKIE, c.cookie),
                )
                .header("if-none-match", &tag)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    let r = c.get(&format!("{BASE}/labels/{label}/pages/7")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = c.get(&format!("{BASE}/labels/{label}/preview?v=1")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("content-type"), Some("image/png"));
    assert!(r.body.starts_with(b"\x89PNG"));

    // Ids that are not ids, returns that don't exist, and the pages that
    // are gone: not found.
    for path in [
        format!("{BASE}/not-an-id"),
        format!("{BASE}/{}", Uuid::new_v4()),
        format!("{BASE}/{}/label", Uuid::new_v4()),
        format!("{BASE}/shops"),
        format!("{BASE}/{id}/receipt"),
    ] {
        let r = c.get(&path).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn members_get_the_plain_refusal() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    // Alice may use returns in the app, but the console is the admin's.
    let alice = c.h.app.db.web_session(c.h.owner.id).await;
    for path in [
        BASE.to_owned(),
        format!("{BASE}/positions"),
        format!("{BASE}/{id}"),
        format!("{BASE}/{id}/label"),
    ] {
        let r = c.h.app.console_get(&path, &alice).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
        assert!(!r.text().contains("Money waiting"));
    }
    let version = c.version(id).await;
    let r =
        c.h.app
            .console_post(
                &format!("{BASE}/{id}/refund-received"),
                &alice,
                &[("version", &version), ("received", "1")],
            )
            .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    let home = c.h.home.to_string();
    let r =
        c.h.app
            .console_upload(
                &format!("{BASE}/upload"),
                &alice,
                &[("space_id", &home)],
                &[("file", "a.pdf", "application/pdf", LABEL_PDF)],
                Csrf::Header,
            )
            .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // Signed out: to the sign-in page, and back here afterwards.
    let r = c.h.app.get(BASE).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(
        r.header("location")
            .is_some_and(|l| l.starts_with("/admin/sign-in?next=")),
        "{:?}",
        r.header("location")
    );
    assert!(c.case(id).await["case"]["refund_received_on"].is_null());
}

#[tokio::test]
async fn every_post_needs_the_csrf_token() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let template = Uuid::new_v4();
    let forms = [
        format!("{BASE}/{id}"),
        format!("{BASE}/{id}/label"),
        format!("{BASE}/{id}/print"),
        format!("{BASE}/{id}/refund-received"),
        format!("{BASE}/templates/{template}/delete"),
    ];
    let jobs = c.jobs().await;
    let before = c.case(id).await;
    let version = before["case"]["version"].to_string();
    for path in &forms {
        for (origin, csrf) in [
            (Some(ORIGIN), Csrf::Missing),
            (Some(ORIGIN), Csrf::Wrong("not-the-token")),
            (Some("http://evil.example"), Csrf::Field),
            (None, Csrf::Field),
        ] {
            let r =
                c.h.app
                    .console_post_with(
                        path,
                        &c.cookie,
                        &[("version", &version), ("received", "1"), ("notes", "x")],
                        origin,
                        csrf,
                        false,
                    )
                    .await;
            assert_eq!(
                r.status,
                StatusCode::FORBIDDEN,
                "{path} {origin:?} {csrf:?}"
            );
        }
    }
    let files = [format!("{BASE}/upload"), format!("{BASE}/{id}/labels")];
    let home = c.h.home.to_string();
    for path in &files {
        for csrf in [Csrf::Missing, Csrf::Wrong("not-the-token")] {
            let r =
                c.h.app
                    .console_upload(
                        path,
                        &c.cookie,
                        &[("space_id", &home), ("version", "1")],
                        &[("file", "b.pdf", "application/pdf", &samples_pdf("csrf"))],
                        csrf,
                    )
                    .await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path} {csrf:?}");
        }
    }
    // Nothing happened.
    assert_eq!(c.jobs().await, jobs);
    let case = c.case(id).await;
    assert!(case["case"]["refund_received_on"].is_null());
    assert!(case["case"]["notes"].is_null());
    assert_eq!(case["case"]["version"], before["case"]["version"]);
    assert_eq!(case["label"]["version"], before["label"]["version"]);
    let list =
        c.h.app
            .get_as(&api("/cases?filter=all"), &c.h.admin_token)
            .await
            .value();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
}

fn samples_pdf(marker: &str) -> Vec<u8> {
    samples::pdf(marker)
}

#[tokio::test]
async fn uploading_a_label_file_makes_a_return() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "zalando-retour.pdf").await;
    let case = c.case(id).await;
    assert_eq!(case["case"]["space_id"], c.h.home.to_string());
    assert_eq!(case["label"]["file_name"], "zalando-retour.pdf");
    // The renderer read the shop from the page: the return's name.
    assert_eq!(case["case"]["title"], "Zalando");

    // The same file again: its return, with a word about it.
    let home = c.h.home.to_string();
    let r = c
        .upload(
            &format!("{BASE}/upload"),
            &[("space_id", &home)],
            &[("file", "again.pdf", "application/pdf", LABEL_PDF)],
        )
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    assert_eq!(
        r.header("hx-redirect"),
        Some(format!("{BASE}/{id}?done=already-imported").as_str())
    );
    let page = c.get(&format!("{BASE}/{id}?done=already-imported")).await;
    assert!(page.text().contains("This file was uploaded before."));

    // The admin's own space works too.
    let mine: Uuid =
        sqlx::query_scalar("SELECT id FROM core.spaces WHERE owner_id = $1 AND kind = 'personal'")
            .bind(c.h.admin.id)
            .fetch_one(c.h.app.db.superuser())
            .await
            .unwrap();
    let r = c
        .upload(
            &format!("{BASE}/upload"),
            &[("space_id", &mine.to_string())],
            &[("file", "mine.pdf", "application/pdf", &samples_pdf("mine"))],
        )
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());

    // Refusals, in words, into the page's message area.
    let cases = [
        (
            vec![("space_id", home.as_str())],
            vec![("file", "notes.txt", "text/plain", b"hello there".as_slice())],
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Use a PDF, PNG or JPEG file.",
        ),
        (
            vec![("space_id", home.as_str())],
            vec![],
            StatusCode::UNPROCESSABLE_ENTITY,
            "Choose a label file first.",
        ),
        (
            vec![],
            vec![("file", "a.pdf", "application/pdf", LABEL_PDF)],
            StatusCode::UNPROCESSABLE_ENTITY,
            "Choose where the return goes.",
        ),
    ];
    for (fields, files, status, words) in cases {
        let r = c.upload(&format!("{BASE}/upload"), &fields, &files).await;
        assert_eq!(r.status, status, "{}", r.text());
        assert!(r.text().contains(words), "{}", r.text());
        assert_eq!(r.header("hx-retarget"), Some("#flash"));
    }
    // A space that isn't there.
    let r = c
        .upload(
            &format!("{BASE}/upload"),
            &[("space_id", &Uuid::new_v4().to_string())],
            &[("file", "a.pdf", "application/pdf", &samples_pdf("nowhere"))],
        )
        .await;
    assert!(r.status.is_client_error(), "{}", r.text());
}

#[tokio::test]
async fn a_two_page_file_offers_its_pages() {
    let renderer = FakeRenderer::new().with_pdf_pages(vec![
        FakePage::new(Size::new(595.0, 842.0), "Your return\nBol.com"),
        FakePage::new(Size::new(595.0, 842.0), "DHL Paket Retoure"),
    ]);
    let c = Console::with(household_with(renderer).await).await;
    let id = c.upload_label(TWO_PAGES_PDF, "bol-retour.pdf").await;
    let editor = c.get(&format!("{BASE}/{id}/label")).await;
    assert_page(&editor, "two pages");
    let text = editor.text();
    assert!(text.contains("Page 1 of 2"), "{text}");
    assert!(text.contains("Page 2 of 2"));
    assert!(text.contains("data-page"));
    // The frame on page 2, turned a quarter: saved as posted.
    let label = c.case(id).await["label"].clone();
    let r = c
        .post(
            &format!("{BASE}/{id}/label"),
            &[
                ("version", &label["version"].to_string()),
                ("page_index", "1"),
                ("x", "80"),
                ("y", "420"),
                ("width", "432"),
                ("height", "288"),
                ("rotation", "90"),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-saved"));
    let crop = &c.case(id).await["label"]["crop"];
    assert_eq!(crop["page_index"], 1);
    assert_eq!(crop["rotation"], 90);
    assert_eq!(crop["rect"]["width"], 432.0);
}

#[tokio::test]
async fn the_frame_is_checked() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let label = c.case(id).await["label"].clone();
    let v = label["version"].to_string();
    let path = format!("{BASE}/{id}/label");
    let frame = |x: &'static str, w: &'static str, h: &'static str, rotation: &'static str| {
        vec![
            ("page_index", "0"),
            ("x", x),
            ("y", "0"),
            ("width", w),
            ("height", h),
            ("rotation", rotation),
        ]
    };
    // Not a 4 x 6 shape, a turn that isn't a quarter, far too small, off
    // the page: the frame can't be printed.
    for fields in [
        frame("0", "100", "100", "0"),
        frame("0", "200", "300", "45"),
        frame("0", "10", "15", "0"),
        frame("5000", "200", "300", "0"),
    ] {
        let mut all = fields.clone();
        all.push(("version", &v));
        let r = c.post(&path, &all).await;
        assert_eq!(
            r.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{fields:?}: {}",
            r.text()
        );
        assert!(
            r.text()
                .contains("The frame can&#39;t be printed like that.")
                || r.text().contains("The frame can't be printed like that."),
            "{}",
            r.text()
        );
        assert!(!r.text().contains(" pt"), "{}", r.text());
    }
    // Not numbers at all: the page is out of date.
    for (name, value) in [
        ("x", "left"),
        ("width", "NaN"),
        ("rotation", "-90"),
        ("page_index", ""),
    ] {
        let mut all = frame("0", "200", "300", "0");
        all.retain(|(n, _)| *n != name);
        all.push((name, value));
        all.push(("version", &v));
        let r = c.post(&path, &all).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{name}={value}");
    }
    assert_eq!(c.case(id).await["label"]["version"], label["version"]);

    // A good frame: saved, then the case with the exact preview and Print.
    let mut good = frame("44", "200", "300", "0");
    good.push(("version", &v));
    let r = c.post(&path, &good).await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-saved#label"));
    let saved = c.case(id).await["label"].clone();
    assert_eq!(saved["crop"]["rect"]["x"], 44.0);
    assert_eq!(saved["crop"]["rect"]["width"], 200.0);
    assert_eq!(saved["crop"]["source"], "person");
    let page = c.get(&format!("{BASE}/{id}?done=frame-saved")).await.text();
    assert!(page.contains("This is exactly what prints."));
    assert!(page.contains(&format!(
        "/labels/{}/preview?v=",
        saved["id"].as_str().unwrap()
    )));
    // The same form again: the label moved on meanwhile.
    let r = c.post(&path, &good).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED, "{}", r.text());

    // Remembered for labels like this one: one position per layout, named
    // after the return.
    for round in 0..2 {
        let version = c.case(id).await["label"]["version"].to_string();
        let mut fields = frame("40", "210", "315", "0");
        fields.push(("version", &version));
        fields.push(("remember", "1"));
        let r = c.post(&path, &fields).await;
        assert_redirect(&r, &format!("{BASE}/{id}?done=frame-remembered"));
        let saved = c.positions().await;
        assert_eq!(saved.len(), 1, "round {round}: {saved:?}");
        assert_eq!(saved[0].1, "Zalando");
    }
    // This layout has a position now: the switch offers to replace it, off.
    let editor = c.get(&format!("{BASE}/{id}/label")).await.text();
    assert!(
        editor.contains("Replace the saved position for labels like this one"),
        "{editor}"
    );
    assert!(editor.contains("A position is saved for labels like this one."));
    assert!(!editor.contains("checked"), "{editor}");
    let positions = c.get(&format!("{BASE}/positions")).await;
    assert_page(&positions, "positions");
    assert!(positions.text().contains("Zalando"));
}

#[tokio::test]
async fn print_sends_the_label_and_asks_before_printing_again() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let path = format!("{BASE}/{id}/print");
    let page = c.get(&format!("{BASE}/{id}")).await.text();
    assert!(page.contains("hx-post=\"/admin/returns/"), "{page}");
    assert!(page.contains(">Print<"));

    let before = c.jobs().await;
    let key = Uuid::new_v4().to_string();
    let r = c.post_htmx(&path, &[("key", &key)]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert!(r.text().contains("Sent to the printer."), "{}", r.text());
    assert!(r.text().contains("id=\"label\""));
    assert_eq!(c.jobs().await, before + 1);
    assert_eq!(c.case(id).await["case"]["last_print"]["status"], "queued");
    // The same tap again (same key): no second job.
    let r = c.post_htmx(&path, &[("key", &key)]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(c.jobs().await, before + 1);

    // A new tap within ten minutes: a question first. The label hasn't
    // come out yet, so it is "sent", not "printed".
    let r = c
        .post_htmx(&path, &[("key", &Uuid::new_v4().to_string())])
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let text = r.text();
    assert!(text.contains("Send it again?"), "{text}");
    assert!(
        text.contains("hasn&#39;t come out yet") || text.contains("hasn't come out yet"),
        "{text}"
    );
    assert!(text.contains("name=\"confirm\" value=\"1\""));
    assert_eq!(c.jobs().await, before + 1);
    // The page itself asks in a dialog.
    let page = c.get(&format!("{BASE}/{id}")).await;
    assert_page(&page, "printed case");
    assert!(page.text().contains("data-dialog=\"print-again\""));
    // Nothing has come out yet: the button still says Print.
    assert!(!page.text().contains(">Print again<"), "{}", page.text());
    // Yes: printed again.
    let r = c
        .post(
            &path,
            &[("key", &Uuid::new_v4().to_string()), ("confirm", "1")],
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=print-sent"));
    assert_eq!(c.jobs().await, before + 2);

    // The printer's computer is off: the button says so, and a print
    // stays on the return.
    c.h.app.db.printer_last_seen_ago(c.h.printer, 3600).await;
    let page = c.get(&format!("{BASE}/{id}")).await;
    assert_page(&page, "printer off");
    let text = page.text();
    assert!(text.contains("The print computer is off"), "{text}");
    assert!(text.contains("The label stays on this return."));
    assert!(text.contains("disabled"));
    let r = c
        .post(
            &path,
            &[("key", &Uuid::new_v4().to_string()), ("confirm", "1")],
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=print-waiting"));
    let page = c
        .get(&format!("{BASE}/{id}?done=print-waiting"))
        .await
        .text();
    assert!(page.contains("The label stays on this return"), "{page}");
}

#[tokio::test]
async fn the_note_the_amount_and_the_refund_mark() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let base = format!("{BASE}/{id}");

    // The note and the amount, as typed (a comma works too).
    let v = c.version(id).await;
    let r = c
        .post(
            &base,
            &[
                ("version", &v),
                ("notes", "  Winter coat\r\nsize M  "),
                ("expected", "89,95"),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{base}?done=saved"));
    let case = c.case(id).await["case"].clone();
    assert_eq!(case["notes"], "Winter coat\nsize M");
    assert_eq!(case["expected_amount_cents"], 8995);
    let page = c.get(&format!("{base}?done=saved")).await;
    assert_page(&page, "saved");
    let text = visible_text(&page.text());
    assert!(text.contains("Your changes are saved."), "{text}");
    assert!(text.contains("Winter coat"));
    // The old form again: the return moved on meanwhile.
    let r = c
        .post(
            &base,
            &[("version", &v), ("notes", "Old"), ("expected", "")],
        )
        .await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED, "{}", r.text());

    // Refusals, in words.
    let v = c.version(id).await;
    let long = "x".repeat(2001);
    for (fields, words) in [
        (
            vec![
                ("version", v.as_str()),
                ("notes", "Coat"),
                ("expected", "a lot"),
            ],
            "Write the amount in euros, like 59.95.",
        ),
        (
            vec![
                ("version", v.as_str()),
                ("notes", long.as_str()),
                ("expected", ""),
            ],
            "Notes can be at most 2,000 characters.",
        ),
    ] {
        let r = c.post(&base, &fields).await;
        assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.text());
        assert!(r.text().contains(words), "{}", r.text());
    }
    // Both emptied: cleared.
    let r = c
        .post(&base, &[("version", &v), ("notes", " "), ("expected", "")])
        .await;
    assert_redirect(&r, &format!("{base}?done=saved"));
    let case = c.case(id).await["case"].clone();
    assert!(case["notes"].is_null());
    assert!(case["expected_amount_cents"].is_null());
    let page = c.get(&base).await.text();
    assert!(
        visible_text(&page).contains("Refund amount Not filled in"),
        "{page}"
    );

    // The refund came: marked, shown, out of the waiting list; then undone.
    let v = c.version(id).await;
    let r = c
        .post(
            &format!("{base}/refund-received"),
            &[("version", &v), ("received", "1")],
        )
        .await;
    assert_redirect(&r, &format!("{base}?done=refund-received#refund"));
    assert_eq!(c.case(id).await["case"]["refund_received_on"], "2026-12-13");
    let page = c.get(&format!("{base}?done=refund-received")).await;
    assert_page(&page, "received");
    let text = visible_text(&page.text());
    assert!(text.contains("The refund is marked as received."), "{text}");
    assert!(text.contains("Refund received on"), "{text}");
    assert!(text.contains("Undo"));
    assert!(!text.contains("Mark refund as received"));
    let waiting = c.get(BASE).await.text();
    assert!(!waiting.contains(&format!("href=\"{base}\"")), "{waiting}");
    assert!(waiting.contains("Nothing is waiting for a refund"));
    let all = c.get(&format!("{BASE}?show=all")).await.text();
    assert!(all.contains(&format!("href=\"{base}\"")));
    // Printing is still there.
    assert!(page.text().contains(">Print<"), "{}", page.text());

    let v = c.version(id).await;
    let r = c
        .post(
            &format!("{base}/refund-received"),
            &[("version", &v), ("received", "0")],
        )
        .await;
    assert_redirect(&r, &format!("{base}?done=refund-waiting#refund"));
    assert!(c.case(id).await["case"]["refund_received_on"].is_null());
    let page = c.get(&format!("{base}?done=refund-waiting")).await.text();
    assert!(page.contains("The refund is waiting again."), "{page}");
    // Neither yes nor no: the page is out of date.
    let v = c.version(id).await;
    let r = c
        .post(
            &format!("{base}/refund-received"),
            &[("version", &v), ("received", "maybe")],
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.text());
    assert_eq!(c.version(id).await, v);
}

#[tokio::test]
async fn saved_positions_are_listed_and_deleted() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let page = c.get(&format!("{BASE}/positions")).await;
    assert_page(&page, "no positions");
    assert!(page.text().contains("No saved positions"));
    let label = c.case(id).await["label"].clone();
    let r = c
        .post(
            &format!("{BASE}/{id}/label"),
            &pairs(&unmoved(&label, true)),
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-remembered"));
    let positions = c.positions().await;
    assert_eq!(positions.len(), 1);
    let (template, name, version) = positions[0].clone();
    assert_eq!(name, "Zalando");
    let page = c.get(&format!("{BASE}/positions")).await;
    assert_page(&page, "positions");
    let text = page.text();
    assert!(text.contains("Saved positions"), "{text}");
    assert!(text.contains("4 × 6 in"), "{text}");
    assert!(text.contains("100 %"));
    assert!(text.contains("Zalando"));
    let delete = format!("{BASE}/templates/{template}/delete");
    assert!(text.contains(&delete));
    let r = c.post(&delete, &[("version", &version.to_string())]).await;
    assert_redirect(&r, &format!("{BASE}/positions?done=position-deleted"));
    let page = c
        .get(&format!("{BASE}/positions?done=position-deleted"))
        .await
        .text();
    assert!(page.contains("The position is deleted."), "{page}");
    assert!(page.contains("No saved positions"));
    let r = c.post(&delete, &[("version", &version.to_string())]).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // The label it placed now has no saved position.
    let label = c.case(id).await["label"].clone();
    assert_eq!(label["has_saved_position"], false);
}

/// The switch "Remember this position for labels like this one": on when
/// the layout has no position yet, or when its position placed the label
/// (Next then saves only a moved frame); off, as "Replace", when the
/// layout has a position the label was not placed by. A picture has no
/// switch: its position would match no other label.
#[tokio::test]
async fn the_remember_switch_goes_by_the_layout() {
    let c = Console::new().await;
    let app = &c.h.app;
    let token = c.h.admin_token.as_str();
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let path = format!("{BASE}/{id}/label");
    let add_label = |marker: &'static str| async move {
        let r = upload(
            app,
            &api(&format!("/cases/{id}/labels")),
            Some(token),
            &samples::pdf(marker),
            Some("label.pdf"),
        )
        .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text());
        r.value()
    };

    // No position for this layout yet: on.
    let first = c.case(id).await["label"].clone();
    assert_eq!(first["has_saved_position"], false);
    let editor = c.get(&path).await.text();
    assert!(
        editor.contains("Remember this position for labels like this one"),
        "{editor}"
    );
    assert!(editor.contains("checked"), "{editor}");
    // Next without moving the frame: the layout gets its position.
    let r = c.post(&path, &pairs(&unmoved(&first, true))).await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-remembered"));
    let saved = c.positions().await;
    assert_eq!(saved.len(), 1);
    let now = c.case(id).await["label"].clone();
    assert_eq!(now["version"], first["version"]);
    assert_eq!(now["has_saved_position"], true);
    assert_eq!(now["at_saved_position"], false);
    // A position it was not placed by: "Replace", off.
    let editor = c.get(&path).await.text();
    assert!(
        editor.contains("Replace the saved position for labels like this one"),
        "{editor}"
    );
    assert!(!editor.contains("checked"), "{editor}");

    // The next label of that layout opens at the position: on, and Next
    // without moving keeps the position as it is.
    let label = add_label("second").await;
    assert_eq!(label["crop"]["source"], "template");
    assert_eq!(label["at_saved_position"], true);
    let editor = c.get(&path).await.text();
    assert!(editor.contains("checked"), "{editor}");
    let r = c.post(&path, &pairs(&unmoved(&label, true))).await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-saved"));
    let ids = |positions: Vec<(Uuid, String, i32)>| -> Vec<Uuid> {
        positions.into_iter().map(|(id, _, _)| id).collect()
    };
    assert_eq!(ids(c.positions().await), ids(saved.clone()));
    // Moved and remembered: the new position replaces the old one.
    let mut moved = unmoved(&label, true);
    for (name, value) in &mut moved {
        match *name {
            "width" => *value = "200".to_owned(),
            "height" => *value = "300".to_owned(),
            _ => {}
        }
    }
    let r = c.post(&path, &pairs(&moved)).await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-remembered"));
    let replaced = c.positions().await;
    assert_eq!(replaced.len(), 1);
    assert_ne!(replaced[0].0, saved[0].0);

    // A picture: no switch.
    let picture = import(app, token, c.h.home, &photo(812, 1218), Some("label.png"))
        .await
        .value();
    let editor = c.get(&format!("{BASE}/{}/label", case_id(&picture))).await;
    assert_page(&editor, "a picture");
    assert!(
        !editor.text().contains("name=\"remember\""),
        "{}",
        editor.text()
    );
}

#[tokio::test]
async fn hostile_names_are_shown_as_text() {
    // A page without text: the title comes from the file name.
    let c = Console::with(household_with(FakeRenderer::new()).await).await;
    let hostile = "<img src=x onerror=alert(1)>.pdf";
    let id = c.upload_label(LABEL_PDF, hostile).await;
    let v = c.version(id).await;
    let r = c
        .post(
            &format!("{BASE}/{id}"),
            &[
                ("version", &v),
                ("notes", "<script>alert('note')</script>\n\"><b>more</b>"),
                ("expected", ""),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/{id}"));
    // A position named after it.
    let label = c.case(id).await["label"].clone();
    let r = c
        .post(
            &format!("{BASE}/{id}/label"),
            &pairs(&unmoved(&label, true)),
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-remembered"));
    for path in [
        BASE.to_owned(),
        format!("{BASE}?show=all"),
        format!("{BASE}/{id}"),
        format!("{BASE}/{id}/label"),
        format!("{BASE}/positions"),
    ] {
        let r = c.get(&path).await;
        assert_page(&r, &path);
        let body = r.text();
        assert!(!body.contains("<script>alert"), "{path}: {body}");
        assert!(!body.contains("<img src=x"), "{path}");
        assert!(!body.contains("<b>more"), "{path}");
        assert!(body.contains("&lt;script&gt;alert("), "{path}");
    }
    let page = c.get(&format!("{BASE}/{id}")).await.text();
    assert!(
        page.contains("&lt;img src=x onerror=alert(1)&gt;"),
        "{page}"
    );
    assert!(page.contains("&quot;&gt;&lt;b&gt;more&lt;/b&gt;"));
}

/// Fit on a page the import did not look at (here the sixth) asks the
/// console where the label is: every page in the editor's list says where
/// (`fit_src`), and the answer is the frame as numbers.
#[tokio::test]
async fn fit_asks_where_the_label_is_on_later_pages() {
    let a4 = Size::new(595.0, 842.0);
    let mut pages: Vec<FakePage> = (1..=5)
        .map(|n| FakePage::new(a4, format!("Page {n}")))
        .collect();
    pages.push(FakePage::new(a4, "Page 6").with_outline(Rect::new(297.0, 421.0, 288.0, 432.0)));
    let c = Console::with(household_with(FakeRenderer::new().with_pdf_pages(pages)).await).await;
    let id = c.upload_label(TWO_PAGES_PDF, "six-pages.pdf").await;
    let label = c.case(id).await["label"].clone();
    assert!(label["pages"][5]["suggested"].is_null(), "{label}");
    let label_id = label["id"].as_str().unwrap();
    let editor = c.get(&format!("{BASE}/{id}/label")).await;
    assert_page(&editor, "six pages");
    let fit = format!("{BASE}/labels/{label_id}/pages/5/fit");
    assert!(editor.text().contains(&fit), "{}", editor.text());
    let r = c.get(&fit).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());
    assert_eq!(r.header("content-type"), Some("application/json"));
    assert_eq!(
        r.value(),
        json!({ "x": 297.0, "y": 421.0, "width": 288.0, "height": 432.0, "rotation": 0 })
    );
    let r = c
        .get(&format!("{BASE}/labels/{label_id}/pages/9/fit"))
        .await;
    assert!(r.status.is_client_error(), "{}", r.text());
}
