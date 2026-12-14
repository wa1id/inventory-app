//! The returns pages of the admin console (`/admin/returns`): every page
//! and action as the admin, the plain 403 for members, CSRF on every post,
//! uploads, the frame's checks, printing, and escaping.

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

#[tokio::test]
async fn every_page_works_for_the_admin() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "zalando-retour.pdf").await;
    // A second return with a shop, a tracking number and an amount, late.
    let other = created(
        &c.h.app,
        &c.h.admin_token,
        c.h.home,
        json!({
            "title": "Winter coat",
            "shop_name": "Bol.com",
            "tracking_number": "JJD000390007735",
            "carrier": "dhl",
            "expected_amount_cents": 8995,
            "requested_on": "2026-01-02",
        }),
    )
    .await;
    let other_id = case_id(&other);
    let r = act(
        &c.h.app,
        &c.h.admin_token,
        Method::POST,
        &format!("/cases/{other_id}/drop-off"),
        version(&other),
        Some(json!({ "dropped_off_on": "2026-01-03" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text());

    let home = c.h.home;
    for path in [
        BASE.to_owned(),
        format!("{BASE}?show=late"),
        format!("{BASE}?show=done"),
        format!("{BASE}?show=all"),
        format!("{BASE}?show=open&space={home}"),
        format!("{BASE}?show=nonsense&space=nonsense"),
        format!("{BASE}/shops"),
        format!("{BASE}/{id}"),
        format!("{BASE}/{id}/label"),
        format!("{BASE}/{other_id}"),
    ] {
        let r = c.get(&path).await;
        assert_page(&r, &path);
    }

    // The list: money waiting, late first, words for the statuses.
    let list = c.get(&format!("{BASE}?show=all")).await.text();
    assert!(list.contains("€89.95"), "{list}");
    assert!(list.contains("Money waiting"));
    assert!(list.contains("Refund late"));
    assert!(list.contains("Not printed yet"));
    let late = list.find("Winter coat").unwrap();
    let new = list.find(&format!("href=\"{BASE}/{id}\"")).unwrap();
    assert!(late < new, "the late return comes first");
    assert!(list.contains("data-drop"), "the upload takes dropped files");
    assert!(list.contains("hx-encoding=\"multipart/form-data\""));

    // The late case: its carrier's tracking page, its money in euros.
    let page = c.get(&format!("{BASE}/{other_id}")).await.text();
    assert!(
        page.contains("https://www.dhl.com/be-en/home/tracking.html?tracking-id=JJD000390007735"),
        "{page}"
    );
    assert!(page.contains("Track the parcel"));
    assert!(page.contains("value=\"89.95\""));
    assert!(page.contains("Money received"));
    assert!(page.contains("What happened"));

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
    let again =
        c.h.app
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

    // Ids that are not ids, and returns that don't exist: not found pages.
    for path in [
        format!("{BASE}/not-an-id"),
        format!("{BASE}/{}", Uuid::new_v4()),
        format!("{BASE}/{}/label", Uuid::new_v4()),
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
        format!("{BASE}/shops"),
        format!("{BASE}/{id}"),
        format!("{BASE}/{id}/label"),
    ] {
        let r = c.h.app.console_get(&path, &alice).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
        assert!(!r.text().contains("Money waiting"));
    }
    let r =
        c.h.app
            .console_post(&format!("{BASE}/{id}/cancel"), &alice, &[("version", "1")])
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
    assert_eq!(c.case(id).await["case"]["status"], "imported");
}

#[tokio::test]
async fn every_post_needs_the_csrf_token() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let template = Uuid::new_v4();
    let shop = Uuid::new_v4();
    let forms = [
        format!("{BASE}/{id}"),
        format!("{BASE}/{id}/label"),
        format!("{BASE}/{id}/print"),
        format!("{BASE}/{id}/refund"),
        format!("{BASE}/{id}/dispute"),
        format!("{BASE}/{id}/cancel"),
        format!("{BASE}/{id}/reopen"),
        format!("{BASE}/{id}/receipt/remove"),
        format!("{BASE}/shops/{shop}"),
        format!("{BASE}/templates/{template}/delete"),
    ];
    let jobs = c.jobs().await;
    let before = c.case(id).await;
    for path in &forms {
        for (origin, csrf) in [
            (Some(ORIGIN), Csrf::Missing),
            (Some(ORIGIN), Csrf::Wrong("not-the-token")),
            (Some("http://evil.example"), Csrf::Field),
            (None, Csrf::Field),
        ] {
            let r =
                c.h.app
                    .console_post_with(path, &c.cookie, &[("version", "1")], origin, csrf, false)
                    .await;
            assert_eq!(
                r.status,
                StatusCode::FORBIDDEN,
                "{path} {origin:?} {csrf:?}"
            );
        }
    }
    let files = [
        format!("{BASE}/upload"),
        format!("{BASE}/{id}/drop-off"),
        format!("{BASE}/{id}/receipt"),
        format!("{BASE}/{id}/labels"),
    ];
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
    assert_eq!(case["case"]["status"], "imported");
    assert_eq!(case["case"]["version"], before["case"]["version"]);
    assert_eq!(case["label"]["version"], before["label"]["version"]);
    let list =
        c.h.app
            .get_as(&api("/cases?status=all"), &c.h.admin_token)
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
    assert_eq!(case["case"]["status"], "imported");
    assert_eq!(case["case"]["space_id"], c.h.home.to_string());
    assert_eq!(case["label"]["file_name"], "zalando-retour.pdf");
    // The renderer read the shop from the page.
    assert_eq!(case["case"]["shop"]["name"], "Zalando");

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

    // Remembered for the shop: one position per shop and page size.
    let templates = || async {
        c.h.app
            .get_as(&api("/templates?scope=all"), &c.h.admin_token)
            .await
            .value()["items"]
            .as_array()
            .unwrap()
            .clone()
    };
    for round in 0..2 {
        let version = c.case(id).await["label"]["version"].to_string();
        let mut fields = frame("40", "210", "315", "0");
        fields.push(("version", &version));
        fields.push(("remember", "1"));
        let r = c.post(&path, &fields).await;
        assert_redirect(&r, &format!("{BASE}/{id}?done=frame-remembered"));
        let saved = templates().await;
        assert_eq!(saved.len(), 1, "round {round}: {saved:?}");
        assert_eq!(saved[0]["shop"]["name"], "Zalando");
        assert_eq!(saved[0]["name"], "Zalando");
    }
    // The shop has a position now: the switch offers to replace it, off.
    let editor = c.get(&format!("{BASE}/{id}/label")).await.text();
    assert!(
        editor.contains("Replace the saved position for Zalando"),
        "{editor}"
    );
    assert!(!editor.contains("checked"), "{editor}");
    let shops = c.get(&format!("{BASE}/shops")).await;
    assert_page(&shops, "shops with a position");
    assert!(shops.text().contains("Zalando"));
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
async fn the_details_and_what_happened_next() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let base = format!("{BASE}/{id}");

    // The details, as typed.
    let v = c.version(id).await;
    let r = c
        .post(
            &base,
            &[
                ("version", &v),
                ("title", "Red shoes"),
                ("shop", "Zalando"),
                ("order_ref", "10203040506"),
                ("tracking_number", "3s abcd 1234567"),
                ("carrier", "postnl"),
                ("expected", "€ 59,95"),
                ("requested_on", "2026-12-01"),
                ("drop_off_by", ""),
                ("refund_days", "30"),
                ("notes", "Size 42 was too small."),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{base}?done=saved"));
    let case = c.case(id).await["case"].clone();
    assert_eq!(case["title"], "Red shoes");
    assert_eq!(case["expected_amount_cents"], 5995);
    assert_eq!(case["tracking_number"], "3SABCD1234567");
    assert_eq!(case["carrier"], "postnl");
    assert_eq!(case["refund_days"], 30);
    let page = c.get(&format!("{base}?done=saved")).await;
    assert_page(&page, "saved");
    assert!(page.text().contains("Your changes are saved."));
    assert!(
        page.text()
            .contains("https://postnl.nl/tracktrace/?B=3SABCD1234567")
    );

    // Refusals in plain words, not field names.
    let v = c.version(id).await;
    for (field, value, words) in [
        (
            "tracking_number",
            "ab",
            "A tracking number has 6 to 40 letters and digits.",
        ),
        ("expected", "lots", "Write the amount in euros, like 59.95."),
        ("refund_days", "400", "Write a number of days from 1 to 365"),
        ("title", "", "Give the return a name"),
    ] {
        let mut fields = vec![
            ("version", v.as_str()),
            ("title", "Red shoes"),
            ("requested_on", "2026-12-01"),
        ];
        fields.retain(|(n, _)| *n != field);
        fields.push((field, value));
        let r = c.post(&base, &fields).await;
        assert_eq!(
            r.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{field}: {}",
            r.text()
        );
        let text = r.text();
        assert!(text.contains(words), "{field}: {text}");
        assert!(!visible_text(&text).contains("tracking_number"), "{text}");
        // "Go back" returns to the case.
        assert!(text.contains(&format!("href=\"{base}\"")), "{text}");
    }

    // A drop-off day in the future (the clock says 13 December): refused,
    // and the receipt sent with it is not kept.
    let files = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM core.files WHERE deleted_at IS NULL")
            .fetch_one(c.h.app.db.superuser())
            .await
            .unwrap()
    };
    let files_before = files().await;
    let v = c.version(id).await;
    let r = c
        .upload(
            &format!("{base}/drop-off"),
            &[("version", &v), ("dropped_off_on", "2026-12-20")],
            &[("receipt", "receipt.png", "image/png", &photo(40, 60))],
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", r.text());
    assert!(
        r.text()
            .contains("The drop-off day can&#39;t be in the future.")
            || r.text()
                .contains("The drop-off day can't be in the future."),
        "{}",
        r.text()
    );
    assert_eq!(files().await, files_before);

    // Dropped off, with a receipt photo.
    let v = c.version(id).await;
    let receipt = photo(40, 60);
    let r = c
        .upload(
            &format!("{base}/drop-off"),
            &[("version", &v), ("dropped_off_on", "2026-12-10")],
            &[("receipt", "receipt.png", "image/png", &receipt)],
        )
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    assert_eq!(
        r.header("hx-redirect"),
        Some(format!("{base}?done=dropped-off").as_str())
    );
    let case = c.case(id).await["case"].clone();
    assert_eq!(case["status"], "dropped_off");
    assert_eq!(case["dropped_off_on"], "2026-12-10");
    assert!(case["receipt_file_id"].is_string());
    let r = c.get(&format!("{base}/receipt")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("content-type"), Some("image/png"));
    assert_eq!(r.body.as_ref(), receipt.as_slice());
    let page = c.get(&base).await;
    assert_page(&page, "dropped off");
    assert!(page.text().contains("Drop-off receipt"));
    assert!(page.text().contains(&format!("src=\"{base}/receipt\"")));

    // Remove the receipt, then add one again.
    let r = c.post(&format!("{base}/receipt/remove"), &[]).await;
    assert_redirect(&r, &format!("{base}?done=receipt-removed"));
    assert!(c.case(id).await["case"]["receipt_file_id"].is_null());
    let r = c.get(&format!("{base}/receipt")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = c
        .upload(
            &format!("{base}/receipt"),
            &[],
            &[("receipt", "bon.pdf", "application/pdf", &samples_pdf("bon"))],
        )
        .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.text());
    let page = c.get(&base).await.text();
    assert!(page.contains("Open the receipt"), "{page}");
    assert!(page.contains("bon.pdf"));
    let r = c.get(&format!("{base}/receipt")).await;
    assert_eq!(r.header("content-type"), Some("application/pdf"));
    assert!(
        r.header("content-disposition")
            .is_some_and(|d| d.starts_with("attachment")),
        "{:?}",
        r.header("content-disposition")
    );
    // The label, the first receipt (unlinked, kept) and the second one.
    assert_eq!(files().await, files_before + 2);

    // Part of the money, then a dispute, then the rest.
    let v = c.version(id).await;
    let r = c
        .post(
            &format!("{base}/refund"),
            &[
                ("version", &v),
                ("amount", "20"),
                ("refunded_on", "2026-12-12"),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{base}?done=refunded"));
    let case = c.case(id).await["case"].clone();
    assert_eq!(case["status"], "partly_refunded");
    assert_eq!(case["refunded_amount_cents"], 2000);
    let v = c.version(id).await;
    let r = c
        .post(
            &format!("{base}/refund"),
            &[
                ("version", &v),
                ("amount", "0"),
                ("refunded_on", "2026-12-12"),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.text().contains("Write an amount above zero."));
    let r = c
        .post(
            &format!("{base}/dispute"),
            &[
                ("version", &v),
                ("disputed_on", "2026-12-13"),
                ("note", "Only €20 came back."),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{base}?done=disputed"));
    assert_eq!(c.case(id).await["case"]["status"], "disputed");
    let v = c.version(id).await;
    let r = c
        .post(
            &format!("{base}/refund"),
            &[
                ("version", &v),
                ("amount", "39.95"),
                ("refunded_on", "2026-12-13"),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{base}?done=refunded"));
    assert_eq!(c.case(id).await["case"]["status"], "refunded");

    // Reopen, then cancel; a stale form is refused.
    let v = c.version(id).await;
    let r = c.post(&format!("{base}/reopen"), &[("version", &v)]).await;
    assert_redirect(&r, &format!("{base}?done=reopened"));
    let r = c.post(&format!("{base}/cancel"), &[("version", &v)]).await;
    assert_eq!(r.status, StatusCode::PRECONDITION_FAILED, "{}", r.text());
    let v = c.version(id).await;
    let r = c
        .post(
            &format!("{base}/cancel"),
            &[("version", &v), ("note", "Kept it.")],
        )
        .await;
    assert_redirect(&r, &format!("{base}?done=cancelled"));
    assert_eq!(c.case(id).await["case"]["status"], "cancelled");

    // The timeline says who did what.
    let page = c.get(&base).await;
    assert_page(&page, "cancelled");
    let text = visible_text(&page.text());
    for line in [
        "Walid · Uploaded the label",
        "Walid · Changed the details",
        "Walid · Dropped off the parcel",
        "Walid · Received €20.00",
        "Walid · Disputed the refund",
        "Walid · Cancelled the return",
        "Kept it.",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(text.contains("This return is closed"));
}

/// The details form always holds the drop-off day it shows. Saved
/// unchanged, a day from the shop stays one (it keeps following the shop and
/// the request day); only a day the admin types, or empties, is sent.
#[tokio::test]
async fn saving_the_details_keeps_a_drop_off_day_from_the_shop() {
    let c = Console::new().await;
    let app = &c.h.app;
    let shop = app
        .send(
            Method::POST,
            &api("/shops"),
            Some(&c.h.admin_token),
            Some(&json!({ "space_id": c.h.home, "name": "Zalando", "drop_off_days": 7 })),
        )
        .await;
    assert_eq!(shop.status, StatusCode::CREATED, "{}", shop.text());
    let made = created(
        app,
        &c.h.admin_token,
        c.h.home,
        json!({ "title": "Boots", "shop_name": "Zalando", "requested_on": "2026-12-01" }),
    )
    .await;
    let id = case_id(&made);
    let base = format!("{BASE}/{id}");
    assert_eq!(made["case"]["drop_off_by"], "2026-12-08");
    assert_eq!(made["case"]["drop_off_by_set"], false);

    // The page shows the day, where it comes from, and keeps what it showed.
    let page = c.get(&base).await;
    assert_page(&page, "a day from the shop");
    let html = page.text();
    assert!(
        html.contains(r#"name="drop_off_by_was" value="2026-12-08""#),
        "{html}"
    );
    assert!(
        html.contains("From the shop&#39;s drop-off days")
            || html.contains("From the shop's drop-off days")
    );

    // The form as the browser sends it, with the drop-off day as shown.
    let (c, base) = (&c, base.as_str());
    let save = |requested: &'static str,
                drop_off: &'static str,
                was: &'static str,
                notes: &'static str| {
        async move {
            let v = c.version(id).await;
            let r = c
                .post(
                    base,
                    &[
                        ("version", &v),
                        ("title", "Boots"),
                        ("shop", "Zalando"),
                        ("order_ref", ""),
                        ("tracking_number", ""),
                        ("carrier", ""),
                        ("expected", ""),
                        ("requested_on", requested),
                        ("drop_off_by", drop_off),
                        ("drop_off_by_was", was),
                        ("refund_days", ""),
                        ("notes", notes),
                    ],
                )
                .await;
            assert_redirect(&r, &format!("{base}?done=saved"));
            c.case(id).await["case"].clone()
        }
    };
    // Only the notes changed: still the shop's day.
    let case = save("2026-12-01", "2026-12-08", "2026-12-08", "Too small.").await;
    assert_eq!(case["notes"], "Too small.");
    assert_eq!(case["drop_off_by"], "2026-12-08");
    assert_eq!(case["drop_off_by_set"], false);
    // The request day corrected: the shop's day follows it.
    let case = save("2026-12-03", "2026-12-08", "2026-12-08", "Too small.").await;
    assert_eq!(case["drop_off_by"], "2026-12-10");
    assert_eq!(case["drop_off_by_set"], false);
    // A day typed in stays.
    let case = save("2026-12-03", "2026-12-24", "2026-12-10", "Too small.").await;
    assert_eq!(case["drop_off_by"], "2026-12-24");
    assert_eq!(case["drop_off_by_set"], true);
    let case = save("2026-12-04", "2026-12-24", "2026-12-24", "Too small.").await;
    assert_eq!(case["drop_off_by"], "2026-12-24");
    assert_eq!(case["drop_off_by_set"], true);
    // Emptied: the shop's day again.
    let case = save("2026-12-04", "", "2026-12-24", "Too small.").await;
    assert_eq!(case["drop_off_by"], "2026-12-11");
    assert_eq!(case["drop_off_by_set"], false);
}

#[tokio::test]
async fn shops_and_positions() {
    let c = Console::new().await;
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let shops =
        c.h.app
            .get_as(&api("/shops?scope=all"), &c.h.admin_token)
            .await
            .value();
    let shop = &shops["items"][0];
    assert_eq!(shop["name"], "Zalando");
    let shop_id = shop["id"].as_str().unwrap();
    let path = format!("{BASE}/shops/{shop_id}");
    let v = shop["version"].to_string();
    let r = c
        .post(
            &path,
            &[
                ("version", &v),
                ("refund_days", "30"),
                ("drop_off_days", ""),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/shops?done=shop-saved"));
    let case = c.case(id).await["case"].clone();
    assert_eq!(case["refund_days"], 30);
    let page = c.get(&format!("{BASE}/shops?done=shop-saved")).await;
    assert_page(&page, "shops");
    assert!(page.text().contains("The shop is saved."));
    assert!(page.text().contains("value=\"30\""));
    // Out of range.
    let r = c
        .post(&path, &[("version", "2"), ("refund_days", "0")])
        .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(r.text().contains("Write a number of days from 1 to 365"));
    // Back to the usual.
    let r = c
        .post(&path, &[("version", "2"), ("refund_days", "")])
        .await;
    assert_redirect(&r, &format!("{BASE}/shops"));
    assert_eq!(c.case(id).await["case"]["refund_days"], 14);

    // A remembered position, deleted.
    let label = c.case(id).await["label"].clone();
    let r = c
        .post(
            &format!("{BASE}/{id}/label"),
            &[
                ("version", &label["version"].to_string()),
                ("page_index", "0"),
                ("x", "0"),
                ("y", "0"),
                ("width", "288"),
                ("height", "432"),
                ("rotation", "0"),
                ("remember", "1"),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-remembered"));
    let templates =
        c.h.app
            .get_as(&api("/templates?scope=all"), &c.h.admin_token)
            .await
            .value();
    let template = &templates["items"][0];
    let page = c.get(&format!("{BASE}/shops")).await.text();
    assert!(page.contains("4 × 6 in"), "{page}");
    assert!(page.contains("100 %"));
    let delete = format!(
        "{BASE}/templates/{}/delete",
        template["id"].as_str().unwrap()
    );
    assert!(page.contains(&delete));
    let r = c
        .post(&delete, &[("version", &template["version"].to_string())])
        .await;
    assert_redirect(&r, &format!("{BASE}/shops?done=position-deleted"));
    let page = c
        .get(&format!("{BASE}/shops?done=position-deleted"))
        .await
        .text();
    assert!(page.contains("No saved positions"));
    let r = c
        .post(&delete, &[("version", &template["version"].to_string())])
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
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
                ("title", "<script>alert('title')</script>"),
                ("shop", "<script>alert('shop')</script>"),
                ("requested_on", "2026-12-01"),
                ("order_ref", "\"><b>order</b>"),
            ],
        )
        .await;
    assert_redirect(&r, &format!("{BASE}/{id}"));
    for path in [
        BASE.to_owned(),
        format!("{BASE}?show=all"),
        format!("{BASE}/{id}"),
        format!("{BASE}/{id}/label"),
        format!("{BASE}/shops"),
    ] {
        let r = c.get(&path).await;
        assert_page(&r, &path);
        let body = r.text();
        assert!(!body.contains("<script>alert"), "{path}: {body}");
        assert!(!body.contains("<img src=x"), "{path}");
        assert!(!body.contains("<b>order"), "{path}");
        assert!(body.contains("&lt;script&gt;alert("), "{path}");
    }
    let page = c.get(&format!("{BASE}/{id}")).await.text();
    assert!(
        page.contains("&lt;img src=x onerror=alert(1)&gt;.pdf"),
        "{page}"
    );
    assert!(page.contains("&quot;&gt;&lt;b&gt;order&lt;/b&gt;"));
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

/// "Remember for Zalando" goes by whose position placed the label: one of
/// another shop (bol) leaves Zalando without a position, so the switch is
/// on and Next saves it even when the frame did not move; once Zalando has
/// one, bol's frame leaves it alone unless asked; Zalando's own frame is
/// already saved.
#[tokio::test]
async fn remember_goes_by_whose_position_placed_the_label() {
    let c = Console::new().await;
    let app = &c.h.app;
    let token = c.h.admin_token.as_str();
    let id = c.upload_label(LABEL_PDF, "label.pdf").await;
    let first = c.case(id).await["label"].clone();
    let bol = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(token),
            Some(&json!({ "label_id": first["id"], "shop_name": "bol" })),
        )
        .await;
    assert_eq!(bol.status, StatusCode::CREATED, "{}", bol.text());
    let bol = bol.value()["id"].as_str().unwrap().parse::<Uuid>().unwrap();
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
    let zalando_positions = || async {
        app.get_as(&api("/templates?scope=all"), token)
            .await
            .value()["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["shop"]["name"] == "Zalando")
            .map(|t| t["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let path = format!("{BASE}/{id}/label");
    let next = |label: &Value, remember: bool| {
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
    };
    let post = |fields: Vec<(&'static str, String)>| {
        let path = path.clone();
        let c = &c;
        async move {
            let fields: Vec<(&str, &str)> = fields.iter().map(|(n, v)| (*n, v.as_str())).collect();
            c.post(&path, &fields).await
        }
    };

    // bol's position placed the new label of this Zalando return.
    let label = add_label("second").await;
    assert_eq!(label["crop"]["source"], "template");
    assert_eq!(label["template_id"], bol.to_string());
    assert_eq!(label["shop_has_position"], false);
    assert_eq!(label["at_shop_position"], false);
    let editor = c.get(&path).await.text();
    assert!(
        editor.contains("Remember this position for Zalando"),
        "{editor}"
    );
    assert!(editor.contains("checked"), "{editor}");
    // Next without moving the frame: Zalando gets its position.
    let r = post(next(&label, true)).await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-remembered"));
    let saved = zalando_positions().await;
    assert_eq!(saved.len(), 1);
    let now = c.case(id).await["label"].clone();
    assert_eq!(now["version"], label["version"]);
    assert_eq!(now["shop_has_position"], true);

    // Zalando has a position; bol's frame (used last) places the next
    // label: the switch offers to replace Zalando's, off.
    sqlx::query(
        "UPDATE returns.templates SET last_used_at = now() + interval '1 day' WHERE id = $1",
    )
    .bind(bol)
    .execute(app.db.superuser())
    .await
    .unwrap();
    let label = add_label("third").await;
    assert_eq!(label["template_id"], bol.to_string());
    assert_eq!(label["shop_has_position"], true);
    assert_eq!(label["at_shop_position"], false);
    let editor = c.get(&path).await.text();
    assert!(
        editor.contains("Replace the saved position for Zalando"),
        "{editor}"
    );
    assert!(!editor.contains("checked"), "{editor}");

    // Zalando's own position places the next one: on, and Next without
    // moving the frame keeps the position as it is.
    sqlx::query("UPDATE returns.templates SET deleted_at = now() WHERE id = $1")
        .bind(bol)
        .execute(app.db.superuser())
        .await
        .unwrap();
    let label = add_label("fourth").await;
    assert_eq!(label["template_id"].as_str(), Some(saved[0].as_str()));
    assert_eq!(label["at_shop_position"], true);
    let editor = c.get(&path).await.text();
    assert!(editor.contains("checked"), "{editor}");
    let r = post(next(&label, true)).await;
    assert_redirect(&r, &format!("{BASE}/{id}?done=frame-saved"));
    assert_eq!(zalando_positions().await, saved);
}
