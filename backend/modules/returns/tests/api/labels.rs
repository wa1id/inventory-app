//! Label import and the name it gives the return, the frame, previews,
//! saved positions on the next import, and renderer errors in plain words.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::json;
use thuis_render::{FakePage, FakeRenderer, RenderError, Size};
use thuis_testkit::areas::platform::samples;
use uuid::Uuid;

use crate::common::*;

fn png_size(bytes: &[u8]) -> (u32, u32) {
    let image = image::load_from_memory(bytes).unwrap();
    (image.width(), image.height())
}

#[tokio::test]
async fn a_pdf_label_becomes_a_case_named_by_its_shop_with_a_suggested_frame() {
    let h = household().await;
    let app = &h.app;
    let response = import(
        app,
        &h.editor_token,
        h.home,
        &samples::pdf("one"),
        Some("zalando.pdf"),
    )
    .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    assert_eq!(response.header("etag"), Some("\"2\""));
    let detail = response.value();
    let case = &detail["case"];
    // The shop the label names, only as the name of the return.
    assert_eq!(case["title"], "Zalando");
    assert!(case["notes"].is_null());
    assert!(case["expected_amount_cents"].is_null());
    assert!(case["refund_received_on"].is_null());
    assert!(case["printed_at"].is_null());
    assert_eq!(case["currency"], "EUR");
    assert_eq!(case["created_by"], h.editor.id.to_string());
    assert_eq!(case["actions"], json!(["edit", "print"]));
    for gone in [
        "status",
        "shop",
        "order_ref",
        "tracking_number",
        "carrier",
        "owner_id",
    ] {
        assert!(case.get(gone).is_none(), "{gone}: {case}");
    }
    assert_eq!(detail["already_imported"], false);
    let label = &detail["label"];
    assert_eq!(case["label_id"], label["id"]);
    assert_eq!(label["media_type"], "application/pdf");
    assert_eq!(label["file_name"], "zalando.pdf");
    assert_eq!(label["pages"].as_array().unwrap().len(), 1);
    assert_eq!(label["pages"][0]["width"], 288.0);
    assert_eq!(label["pages"][0]["has_text"], true);
    assert_eq!(label["crop"]["source"], "suggested");
    assert_eq!(label["crop"]["suggestion_reason"], "whole_page");
    assert_eq!(label["crop"]["rotation"], 0);
    assert_eq!(label["crop"]["scale_percent"], 100.0);
    assert!(label.get("fields").is_none(), "{label}");
    assert_eq!(label["has_saved_position"], false);
    assert_eq!(label["at_saved_position"], false);
    assert_eq!(label["rendered"], true);
    assert!(label["warnings"].as_array().unwrap().is_empty());
    assert_eq!(h.renderer.label_renders(), 1);

    // The original is a kernel file of the space.
    let file = label["file_id"].as_str().unwrap();
    let stored = app
        .get_as(&format!("/api/v1/files/{file}"), &h.viewer_token)
        .await;
    assert_eq!(stored.status, StatusCode::OK);
    assert_eq!(stored.value()["mime"], "application/pdf");

    // Nothing of the shop is kept but the name.
    let kept: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT to_jsonb(c) FROM returns.cases c WHERE id = $1")
            .bind(case_id(&detail))
            .fetch_optional(app.db.superuser())
            .await
            .unwrap();
    let kept = kept.unwrap();
    for gone in [
        "shop_id",
        "order_ref",
        "tracking_number",
        "carrier",
        "status",
    ] {
        assert!(kept.get(gone).is_none(), "{gone}: {kept}");
    }
}

/// The name of a new return: `?title`, else the shop the label names,
/// else the file name, else "Return" (or "Retour" in Dutch).
#[tokio::test]
async fn the_name_comes_from_the_title_the_shop_the_file_or_a_word() {
    let h = household_with(FakeRenderer::new().with_pdf_pages(vec![FakePage::new(
        LABEL_PAGE,
        "Bestelnummer: 10203040506\n3S ABCD 1234567",
    )]))
    .await;
    let app = &h.app;
    // No shop on the page: the file name without its extension.
    let named = import(
        app,
        &h.editor_token,
        h.home,
        &samples::pdf("file"),
        Some("winter-coat.pdf"),
    )
    .await;
    assert_eq!(named.status, StatusCode::CREATED, "{}", named.text());
    assert_eq!(named.value()["case"]["title"], "winter-coat");
    // No file name either: a word in the person's language.
    let dutch = import(app, &h.editor_token, h.home, &samples::pdf("dutch"), None).await;
    assert_eq!(dutch.status, StatusCode::CREATED, "{}", dutch.text());
    assert_eq!(dutch.value()["case"]["title"], "Retour");
    sqlx::query("UPDATE core.users SET locale = 'en' WHERE id = $1")
        .bind(h.editor.id)
        .execute(app.db.superuser())
        .await
        .unwrap();
    let english = import(app, &h.editor_token, h.home, &samples::pdf("english"), None).await;
    assert_eq!(english.value()["case"]["title"], "Return");
    // A title wins; it is one line of at most 120 characters.
    let titled = upload(
        app,
        &api(&format!(
            "/cases/import?space_id={}&title=My%20lamp",
            h.home
        )),
        Some(&h.editor_token),
        &samples::pdf("titled"),
        Some("winter-coat.pdf"),
    )
    .await;
    assert_eq!(titled.value()["case"]["title"], "My lamp");
    // Only spaces: no title asked for.
    let blank = upload(
        app,
        &api(&format!("/cases/import?space_id={}&title=%20%20", h.home)),
        Some(&h.editor_token),
        &samples::pdf("blank"),
        Some("winter-coat.pdf"),
    )
    .await;
    assert_eq!(blank.status, StatusCode::CREATED, "{}", blank.text());
    assert_eq!(blank.value()["case"]["title"], "winter-coat");
    for bad in ["two%0Alines", &"x".repeat(121)] {
        let refused = upload(
            app,
            &api(&format!("/cases/import?space_id={}&title={bad}", h.home)),
            Some(&h.editor_token),
            &samples::pdf(bad),
            None,
        )
        .await;
        assert_problem(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
        assert_eq!(refused.value()["reason"], "returns.title_invalid", "{bad}");
    }
}

#[tokio::test]
async fn the_same_file_twice_is_one_case() {
    let h = household().await;
    let app = &h.app;
    let first = imported(app, &h.editor_token, h.home, "same").await;
    let again = import(
        app,
        &h.owner_token,
        h.home,
        &samples::pdf("same"),
        Some("other.pdf"),
    )
    .await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text());
    let again = again.value();
    assert_eq!(again["already_imported"], true);
    assert_eq!(again["case"]["id"], first["case"]["id"]);
    assert_eq!(h.renderer.label_renders(), 1);
    // Another space is another case.
    let mine = import(
        app,
        &h.editor_token,
        h.editor.personal_space,
        &samples::pdf("same"),
        None,
    )
    .await;
    assert_eq!(mine.status, StatusCode::CREATED);
    // A deleted case does not count.
    let id = case_id(&first);
    let version = first["case"]["version"].as_i64().unwrap();
    let deleted = act(
        app,
        &h.editor_token,
        Method::DELETE,
        &format!("/cases/{id}"),
        i32::try_from(version).unwrap(),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let fresh = import(app, &h.editor_token, h.home, &samples::pdf("same"), None).await;
    assert_eq!(fresh.status, StatusCode::CREATED);
    // No header, no shop text: "Return"; a title parameter wins.
    let titled = upload(
        app,
        &api(&format!(
            "/cases/import?space_id={}&title=My%20lamp",
            h.home
        )),
        Some(&h.editor_token),
        &photo(812, 1218),
        None,
    )
    .await;
    assert_eq!(titled.status, StatusCode::CREATED, "{}", titled.text());
    assert_eq!(titled.value()["case"]["title"], "My lamp");
}

#[tokio::test]
async fn an_image_label_gets_its_pixel_size_and_a_low_resolution_warning() {
    let h = household().await;
    let app = &h.app;
    let response = import(
        app,
        &h.editor_token,
        h.home,
        &photo(406, 609),
        Some("photo.png"),
    )
    .await;
    assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
    let detail = response.value();
    let label = &detail["label"];
    assert_eq!(detail["case"]["title"], "photo");
    assert_eq!(label["media_type"], "image/png");
    assert_eq!(label["pages"][0]["source_width_px"], 406);
    assert_eq!(label["pages"][0]["has_text"], false);
    let warnings = label["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w["kind"] == "low_resolution" && w["source_pixels"] == 406),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn uploads_are_checked_before_and_while_reading() {
    let h = household().await;
    let app = &h.app;
    let zip = import(app, &h.editor_token, h.home, &samples::zip(), None).await;
    assert_problem(
        &zip,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "unsupported_media_type",
    );
    assert_eq!(zip.value()["detail"], "Use a PDF, PNG or JPEG file.");
    let empty = import(app, &h.editor_token, h.home, b"", None).await;
    assert_problem(&empty, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let big = Request::builder()
        .method(Method::POST)
        .uri(api(&format!("/cases/import?space_id={}", h.home)))
        .header(header::AUTHORIZATION, format!("Bearer {}", h.editor_token))
        .header(header::CONTENT_LENGTH, 21 * 1024 * 1024)
        .body(Body::empty())
        .unwrap();
    let big = app.request(big).await;
    assert_problem(&big, StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large");
    assert_eq!(
        big.value()["detail"],
        "This file is too large (at most 20 MB)."
    );
    // Not allowed in the space: refused before the body is read.
    let viewer = import(app, &h.viewer_token, h.home, &samples::pdf("v"), None).await;
    assert_problem(&viewer, StatusCode::FORBIDDEN, "forbidden");
    let nowhere = import(app, &h.editor_token, Uuid::nil(), &samples::pdf("n"), None).await;
    assert_problem(&nowhere, StatusCode::FORBIDDEN, "forbidden");
    assert_eq!(
        nowhere.value()["detail"],
        "you are not a member of this space"
    );
}

#[tokio::test]
async fn render_errors_are_said_plainly() {
    for (error, status, detail) in [
        (
            RenderError::Encrypted,
            StatusCode::UNPROCESSABLE_ENTITY,
            "This PDF is protected with a password. Save a copy without one and try again.",
        ),
        (
            RenderError::Unreadable,
            StatusCode::UNPROCESSABLE_ENTITY,
            "This file can't be opened. It may be damaged.",
        ),
        (
            RenderError::TooManyPages { pages: 30, max: 20 },
            StatusCode::UNPROCESSABLE_ENTITY,
            "This PDF has 30 pages; labels can have at most 20.",
        ),
        (
            RenderError::Timeout { seconds: 20 },
            StatusCode::SERVICE_UNAVAILABLE,
            "This file took too long to prepare. Try again.",
        ),
        (
            RenderError::RendererUnavailable("no library".into()),
            StatusCode::SERVICE_UNAVAILABLE,
            "This label can't be opened right now. Try a picture of it, or try again later.",
        ),
        (
            RenderError::Busy,
            StatusCode::SERVICE_UNAVAILABLE,
            "Many labels are being prepared right now. Try again in a minute.",
        ),
    ] {
        let h = household_with(FakeRenderer::failing(error)).await;
        let response = import(&h.app, &h.editor_token, h.home, &samples::pdf("e"), None).await;
        assert_eq!(response.status, status, "{}", response.text());
        assert_eq!(response.value()["detail"], detail);
        // Nothing was stored.
        let list = h
            .app
            .get_as(&api("/cases?filter=all"), &h.editor_token)
            .await;
        assert!(list.value()["items"].as_array().unwrap().is_empty());
    }
}

#[tokio::test]
async fn the_frame_moves_and_previews_show_it() {
    let h = household_with(FakeRenderer::new().with_pdf_pages(vec![
        FakePage::new(FakeRenderer::A4, "Page one"),
        FakePage::new(Size::new(842.0, 595.0), "Page two"),
    ]))
    .await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "a4").await;
    let label = label_id(&detail);
    assert_eq!(detail["label"]["pages"].as_array().unwrap().len(), 2);
    let path = format!("/labels/{label}/crop");

    for (body, why) in [
        (
            json!({ "page_index": 5, "rect": { "x": 0, "y": 0, "width": 288, "height": 432 }, "rotation": 0 }),
            "page",
        ),
        (
            json!({ "page_index": 0, "rect": { "x": 0, "y": 0, "width": 288, "height": 300 }, "rotation": 0 }),
            "ratio",
        ),
        (
            json!({ "page_index": 0, "rect": { "x": 0, "y": 0, "width": 288, "height": 432 }, "rotation": 45 }),
            "rotation",
        ),
        (
            json!({ "page_index": 0, "rect": { "x": 5000, "y": 5000, "width": 288, "height": 432 }, "rotation": 0 }),
            "outside",
        ),
    ] {
        let response = act(app, &h.editor_token, Method::PUT, &path, 1, Some(body)).await;
        assert_problem(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
        assert!(
            !response.value()["detail"].as_str().unwrap().is_empty(),
            "{why}"
        );
    }
    let renders = h.renderer.label_renders();
    let moved = act(
        app,
        &h.editor_token,
        Method::PUT,
        &path,
        1,
        Some(json!({ "page_index": 1, "rect": { "x": 10, "y": 10, "width": 432, "height": 288 }, "rotation": 90 })),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text());
    assert_eq!(moved.header("etag"), Some("\"2\""));
    let moved = moved.value();
    assert_eq!(moved["crop"]["page_index"], 1);
    assert_eq!(moved["crop"]["rotation"], 90);
    assert_eq!(moved["crop"]["source"], "person");
    assert!(moved["crop"]["suggestion_reason"].is_null());
    assert_eq!(h.renderer.label_renders(), renders + 1);
    let stale = act(
        app,
        &h.editor_token,
        Method::PUT,
        &path,
        1,
        Some(json!({ "page_index": 0, "rect": { "x": 0, "y": 0, "width": 288, "height": 432 }, "rotation": 0 })),
    )
    .await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );

    // The page preview: the whole page, cached by content.
    let page = app
        .get_as(
            &api(&format!("/labels/{label}/pages/1/preview?max_px=400")),
            &h.viewer_token,
        )
        .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text());
    assert_eq!(page.header("content-type"), Some("image/png"));
    assert_eq!(page.header("cache-control"), Some("private, max-age=86400"));
    assert_eq!(png_size(&page.body), (400, 283));
    let tag = page.header("etag").unwrap().to_owned();
    assert!(tag.ends_with("-1-400\""), "{tag}");
    let cached = app
        .request(
            Request::builder()
                .uri(api(&format!("/labels/{label}/pages/1/preview?max_px=400")))
                .header(header::AUTHORIZATION, format!("Bearer {}", h.viewer_token))
                .header(header::IF_NONE_MATCH, &tag)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(cached.status, StatusCode::NOT_MODIFIED);
    for bad in [
        "/pages/2/preview",
        "/pages/0/preview?max_px=10",
        "/pages/0/preview?max_px=4000",
    ] {
        let response = app
            .get_as(&api(&format!("/labels/{label}{bad}")), &h.viewer_token)
            .await;
        assert_problem(&response, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    }
    let default = app
        .get_as(
            &api(&format!("/labels/{label}/pages/0/preview")),
            &h.viewer_token,
        )
        .await;
    assert_eq!(png_size(&default.body), (848, 1200));

    // The label preview: exactly what prints.
    let preview = app
        .get_as(&api(&format!("/labels/{label}/preview")), &h.viewer_token)
        .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.text());
    assert_eq!(png_size(&preview.body), (812, 1218));
    assert_eq!(preview.header("etag"), Some("\"2\""));
    assert_eq!(preview.header("cache-control"), Some("private, no-cache"));
    let read = app
        .get_as(&api(&format!("/labels/{label}")), &h.viewer_token)
        .await;
    assert_eq!(read.value()["crop"]["rotation"], 90);

    // The frame moved: the label remembers when.
    let framed: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT framed_at FROM returns.labels WHERE id = $1")
            .bind(label)
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert!(framed.is_some());
}

#[tokio::test]
async fn a_saved_template_frames_the_next_label_of_that_layout() {
    let h = household().await;
    let app = &h.app;
    let first = imported(app, &h.editor_token, h.home, "first").await;
    let label = label_id(&first);
    let moved = act(
        app,
        &h.editor_token,
        Method::PUT,
        &format!("/labels/{label}/crop"),
        1,
        Some(json!({ "page_index": 0, "rect": { "x": 0, "y": 0, "width": 200, "height": 300 }, "rotation": 0 })),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text());
    let template = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(&h.editor_token),
            Some(&json!({ "label_id": label, "name": "Zalando A6" })),
        )
        .await;
    assert_eq!(template.status, StatusCode::CREATED, "{}", template.text());
    let template = template.value();
    assert!(template.get("shop").is_none(), "{template}");
    assert_eq!(template["name"], "Zalando A6");
    assert_eq!(template["page_width"], 288.0);
    assert_eq!(template["rect"]["width"], 200.0);
    assert_eq!(template["use_count"], 0);

    assert_eq!(h.renderer.suggest_calls(), 1);
    let next = imported(app, &h.owner_token, h.home, "second").await;
    let crop = &next["label"]["crop"];
    assert_eq!(crop["source"], "template");
    assert_eq!(crop["rect"]["width"], 200.0);
    assert_eq!(next["label"]["template_id"], template["id"]);
    // A saved position placed it.
    assert_eq!(next["label"]["at_saved_position"], true);
    assert_eq!(next["label"]["has_saved_position"], true);
    assert_eq!(first["label"]["at_saved_position"], false);
    assert_eq!(first["label"]["has_saved_position"], false);
    // A saved position decides the frame: nothing was asked of the
    // renderer about where the label is (Fit asks when it is pressed).
    assert_eq!(h.renderer.suggest_calls(), 1);
    assert!(next["label"]["pages"][0]["suggested"].is_null());
    let (uses, last_used): (i32, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT use_count, last_used_at FROM returns.templates WHERE id = $1")
            .bind(template["id"].as_str().unwrap().parse::<Uuid>().unwrap())
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(uses, 1);
    assert_eq!(
        last_used.map(|t| t.to_rfc3339()),
        Some("2026-12-13T09:00:00+00:00".to_owned())
    );
    // Moved by hand, the label is no longer at its saved position, but
    // its layout still has one.
    let moved = act(
        app,
        &h.owner_token,
        Method::PUT,
        &format!("/labels/{}/crop", label_id(&next)),
        i32::try_from(next["label"]["version"].as_i64().unwrap()).unwrap(),
        Some(json!({ "page_index": 0, "rect": { "x": 10, "y": 10, "width": 200, "height": 300 }, "rotation": 0 })),
    )
    .await
    .value();
    assert_eq!(moved["at_saved_position"], false);
    assert_eq!(moved["has_saved_position"], true);
    // The first label now matches the saved position too.
    let first_now = app
        .get_as(&api(&format!("/labels/{label}")), &h.viewer_token)
        .await
        .value();
    assert_eq!(first_now["has_saved_position"], true);
    assert_eq!(first_now["at_saved_position"], false);

    // Another space does not see it.
    let elsewhere = imported(app, &h.editor_token, h.editor.personal_space, "third").await;
    assert_eq!(elsewhere["label"]["crop"]["source"], "suggested");
}

#[tokio::test]
async fn a_new_label_for_a_case_becomes_its_label() {
    let h = household().await;
    let app = &h.app;
    let made = new_case(app, &h.editor_token, h.home).await;
    let id = case_id(&made);
    let path = api(&format!("/cases/{id}/labels"));
    let added = upload(
        app,
        &path,
        Some(&h.editor_token),
        &samples::pdf("new"),
        Some("new.pdf"),
    )
    .await;
    assert_eq!(added.status, StatusCode::CREATED, "{}", added.text());
    assert_eq!(added.header("etag"), Some("\"1\""));
    let label = added.value();
    let again = upload(
        app,
        &path,
        Some(&h.editor_token),
        &samples::pdf("new"),
        Some("new.pdf"),
    )
    .await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.value()["id"], label["id"]);
    let case = app
        .get_as(&api(&format!("/cases/{id}")), &h.viewer_token)
        .await
        .value();
    assert_eq!(case["case"]["label_id"], label["id"]);
    assert_eq!(case["label"]["id"], label["id"]);
    let second = upload(
        app,
        &path,
        Some(&h.editor_token),
        &samples::pdf("newer"),
        None,
    )
    .await;
    assert_eq!(second.status, StatusCode::CREATED);
    let case = app
        .get_as(&api(&format!("/cases/{id}")), &h.viewer_token)
        .await
        .value();
    assert_eq!(case["case"]["label_id"], second.value()["id"]);
    let viewer = upload(app, &path, Some(&h.viewer_token), &samples::pdf("v"), None).await;
    assert_problem(&viewer, StatusCode::FORBIDDEN, "forbidden");
}

/// A shop's file with the instructions first and the label on page two:
/// the label's page is chosen and framed where the label was found, and
/// every page keeps what was found on it, for Fit.
#[tokio::test]
async fn the_label_page_is_found_after_an_instructions_page() {
    let outline = thuis_render::Rect::new(297.0, 421.0, 288.0, 432.0);
    let h = household_with(FakeRenderer::new().with_pdf_pages(vec![
        FakePage::new(
            Size::new(595.0, 842.0),
            "How to return your order\nPack it well",
        ),
        FakePage::new(Size::new(595.0, 842.0), LABEL_TEXT).with_outline(outline),
    ]))
    .await;
    let detail = imported(&h.app, &h.editor_token, h.home, "two-pages").await;
    let label = &detail["label"];
    assert_eq!(label["crop"]["page_index"], 1, "{label}");
    assert_eq!(label["crop"]["source"], "suggested");
    assert_eq!(label["crop"]["suggestion_reason"], "label_outline");
    assert_eq!(label["crop"]["rect"]["x"], 297.0);
    assert_eq!(label["crop"]["scale_percent"], 100.0);
    let pages = label["pages"].as_array().unwrap();
    assert_eq!(pages[0]["suggested"]["reason"], "whole_page");
    assert_eq!(pages[1]["suggested"]["reason"], "label_outline");
    assert_eq!(pages[1]["suggested"]["rect"]["width"], 288.0);
}

/// Saving the frame it already has changes nothing: same version, the
/// frame's time stays unset.
#[tokio::test]
async fn the_same_frame_again_changes_nothing() {
    let h = household().await;
    let app = &h.app;
    let detail = imported(app, &h.editor_token, h.home, "same").await;
    let label = &detail["label"];
    let version = i32::try_from(label["version"].as_i64().unwrap()).unwrap();
    let crop = &label["crop"];
    let same = act(
        app,
        &h.editor_token,
        Method::PUT,
        &format!("/labels/{}/crop", label_id(&detail)),
        version,
        Some(json!({
            "page_index": crop["page_index"],
            "rect": crop["rect"],
            "rotation": crop["rotation"],
        })),
    )
    .await;
    assert_eq!(same.status, StatusCode::OK, "{}", same.text());
    let same = same.value();
    assert_eq!(same["version"], label["version"]);
    assert_eq!(same["crop"]["source"], "suggested");
    let framed: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT framed_at FROM returns.labels WHERE id = $1")
            .bind(label_id(&detail))
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert!(framed.is_none());
}

/// "Remember this position" from the app: the new position replaces the
/// older ones of the same layout (whatever their uses), the name defaults
/// to the return's name, and the next label of that layout opens with it.
#[tokio::test]
async fn a_saved_position_replaces_the_older_ones_of_its_layout() {
    let h = household().await;
    let app = &h.app;
    let first = imported(app, &h.editor_token, h.home, "pos-one").await;
    assert_eq!(first["label"]["has_saved_position"], false);
    let token = h.editor_token.as_str();
    let save = |body: serde_json::Value| async move {
        let response = app
            .send(Method::POST, &api("/templates"), Some(token), Some(&body))
            .await;
        assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
        response.value()
    };
    let older = save(json!({ "label_id": label_id(&first) })).await;
    assert_eq!(older["name"], "Zalando");
    // An older position with uses: a fresh save still replaces it.
    sqlx::query(
        "UPDATE returns.templates SET use_count = 5, last_used_at = now() - interval '1 day' \
         WHERE id = $1",
    )
    .bind(older["id"].as_str().unwrap().parse::<Uuid>().unwrap())
    .execute(app.db.superuser())
    .await
    .unwrap();
    let second = imported(app, &h.editor_token, h.home, "pos-two").await;
    assert_eq!(second["label"]["has_saved_position"], true);
    assert_eq!(second["label"]["at_saved_position"], true);
    // A note names the return; the position takes that name.
    let noted = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{}", case_id(&second)),
        version(&second),
        Some(json!({ "notes": "\n  Winter coat  \nsize M" })),
    )
    .await;
    assert_eq!(noted.status, StatusCode::OK, "{}", noted.text());
    let moved = act(
        app,
        &h.editor_token,
        Method::PUT,
        &format!("/labels/{}/crop", label_id(&second)),
        i32::try_from(second["label"]["version"].as_i64().unwrap()).unwrap(),
        Some(json!({ "page_index": 0, "rect": { "x": 0, "y": 0, "width": 200, "height": 300 }, "rotation": 0 })),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text());
    let newer = save(json!({ "label_id": label_id(&second) })).await;
    assert_eq!(newer["name"], "Winter coat");
    let live: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM returns.templates WHERE space_id = $1 AND deleted_at IS NULL",
    )
    .bind(h.home)
    .fetch_all(app.db.superuser())
    .await
    .unwrap();
    assert_eq!(
        live,
        [newer["id"].as_str().unwrap().parse::<Uuid>().unwrap()]
    );
    let third = imported(app, &h.owner_token, h.home, "pos-three").await;
    assert_eq!(third["label"]["template_id"], newer["id"]);
    assert_eq!(third["label"]["crop"]["rect"]["width"], 200.0);
    // A name is one line of at most 80 characters.
    for bad in [json!("  "), json!("two\nlines"), json!("x".repeat(81))] {
        let refused = app
            .send(
                Method::POST,
                &api("/templates"),
                Some(token),
                Some(&json!({ "label_id": label_id(&third), "name": bad })),
            )
            .await;
        assert_problem(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
        assert_eq!(refused.value()["reason"], "returns.name_invalid", "{bad}");
    }
    // The shop fields are gone from the request.
    let old = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(token),
            Some(&json!({ "label_id": label_id(&third), "replace_shop_positions": true })),
        )
        .await;
    assert_eq!(
        old.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        old.text()
    );
}

/// A picture has no words: its position matches no other label, so saving
/// it replaces nothing, and its label never has a saved position.
#[tokio::test]
async fn a_picture_position_replaces_nothing() {
    let h = household().await;
    let app = &h.app;
    let pdf = imported(app, &h.editor_token, h.home, "words").await;
    let kept = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(&h.editor_token),
            Some(&json!({ "label_id": label_id(&pdf) })),
        )
        .await;
    assert_eq!(kept.status, StatusCode::CREATED, "{}", kept.text());
    let picture = import(
        app,
        &h.editor_token,
        h.home,
        &photo(812, 1218),
        Some("label.png"),
    )
    .await
    .value();
    assert_eq!(picture["label"]["has_saved_position"], false);
    for _ in 0..2 {
        let saved = app
            .send(
                Method::POST,
                &api("/templates"),
                Some(&h.editor_token),
                Some(&json!({ "label_id": label_id(&picture) })),
            )
            .await;
        assert_eq!(saved.status, StatusCode::CREATED, "{}", saved.text());
    }
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM returns.templates WHERE space_id = $1 AND deleted_at IS NULL",
    )
    .bind(h.home)
    .fetch_one(app.db.superuser())
    .await
    .unwrap();
    assert_eq!(live, 3, "the PDF's position and both of the picture's stay");
    let again = app
        .get_as(
            &api(&format!("/labels/{}", label_id(&picture))),
            &h.viewer_token,
        )
        .await
        .value();
    assert_eq!(again["has_saved_position"], false);
}

/// GET `/labels/{id}/pages/{i}/suggestion` as `token`.
async fn suggestion(
    h: &Household,
    token: &str,
    label: Uuid,
    page: u32,
) -> thuis_testkit::TestResponse {
    h.app
        .get_as(
            &api(&format!("/labels/{label}/pages/{page}/suggestion")),
            token,
        )
        .await
}

/// Fit has an answer on every page: the import looks at the first four
/// pages only, and a label stored before suggestions were kept has none;
/// the server then works it out when asked, without changing the label.
#[tokio::test]
async fn fit_finds_the_label_on_any_page() {
    let outline = thuis_render::Rect::new(297.0, 421.0, 288.0, 432.0);
    let mut pages: Vec<FakePage> = (0..5)
        .map(|i| FakePage::new(FakeRenderer::A4, format!("Page {i}")))
        .collect();
    pages.push(FakePage::new(FakeRenderer::A4, "Page 5").with_outline(outline));
    let h = household_with(FakeRenderer::new().with_pdf_pages(pages)).await;
    let detail = imported(&h.app, &h.editor_token, h.home, "six-pages").await;
    let label = &detail["label"];
    let id = label_id(&detail);
    assert!(label["pages"][3]["suggested"].is_object(), "{label}");
    assert!(label["pages"][5]["suggested"].is_null(), "{label}");
    assert_eq!(h.renderer.suggest_calls(), 4);

    // Page 6: worked out now, for anyone who may see the label.
    let found = suggestion(&h, &h.viewer_token, id, 5).await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.text());
    assert_eq!(
        found.header("cache-control"),
        Some("private, max-age=86400")
    );
    let found = found.value();
    assert_eq!(found["reason"], "label_outline");
    assert_eq!(found["rect"]["x"], 297.0);
    assert_eq!(found["rect"]["width"], 288.0);
    assert_eq!(found["rotation"], 0);
    assert_eq!(h.renderer.suggest_calls(), 5);

    // A page the import looked at answers from what it kept.
    let first = suggestion(&h, &h.viewer_token, id, 0).await.value();
    assert_eq!(first, label["pages"][0]["suggested"]);
    assert_eq!(h.renderer.suggest_calls(), 5);

    // A label from before suggestions were kept.
    sqlx::query(
        "UPDATE returns.labels SET pages = ( \
             SELECT jsonb_agg(p - 'suggested' ORDER BY i) \
             FROM jsonb_array_elements(pages) WITH ORDINALITY AS e(p, i)) \
         WHERE id = $1",
    )
    .bind(id)
    .execute(h.app.db.superuser())
    .await
    .unwrap();
    let old = h
        .app
        .get_as(&api(&format!("/labels/{id}")), &h.viewer_token)
        .await
        .value();
    assert!(old["pages"][0]["suggested"].is_null(), "{old}");
    let worked_out = suggestion(&h, &h.viewer_token, id, 0).await.value();
    assert_eq!(worked_out, first);
    assert_eq!(h.renderer.suggest_calls(), 6);
    // Asking changes nothing about the label (its version is the If-Match
    // of the frame the person is placing).
    let after = h
        .app
        .get_as(&api(&format!("/labels/{id}")), &h.viewer_token)
        .await
        .value();
    assert_eq!(after["version"], old["version"]);
    assert!(after["pages"][0]["suggested"].is_null());

    let missing = suggestion(&h, &h.viewer_token, id, 6).await;
    assert_problem(&missing, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(missing.value()["reason"], "returns.no_such_page");
    let plain = suggestion(&h, &h.plain_token, id, 0).await;
    assert_problem(&plain, StatusCode::FORBIDDEN, "forbidden");
}

/// The page that holds the label wins over an instructions page in front
/// of it when nothing is drawn around the label: a label that is only a
/// picture (no text) after an A4 page of instructions, and a label-sized
/// page (A6) after A4 instructions, whether or not the instructions quote
/// the tracking number.
#[tokio::test]
async fn the_label_page_wins_without_a_drawn_outline() {
    let instructions = "How to return your order\n1. Print the label on the next page.\n\
                        2. Stick it on the parcel.\n3. Take it to a drop-off point.";
    let wordy = thuis_render::Rect::new(30.0, 30.0, 500.0, 750.0);
    let picture = thuis_render::Rect::new(40.0, 40.0, 288.0, 432.0);
    let h = household_with(FakeRenderer::new().with_pdf_pages(vec![
        FakePage::new(FakeRenderer::A4, instructions).with_content(wordy),
        FakePage::new(FakeRenderer::A4, "").with_content(picture),
    ]))
    .await;
    let label = imported(&h.app, &h.editor_token, h.home, "picture").await["label"].clone();
    assert_eq!(label["crop"]["page_index"], 1, "{label}");
    assert_eq!(label["crop"]["suggestion_reason"], "content_bounds");
    assert_eq!(label["crop"]["rect"]["x"], 40.0);

    let quoted = format!("{instructions}\nYour tracking number: 3S ABCD 1234567 (PostNL)");
    for first_page in [instructions.to_owned(), quoted] {
        let h = household_with(FakeRenderer::new().with_pdf_pages(vec![
            FakePage::new(FakeRenderer::A4, first_page.as_str()).with_content(wordy),
            FakePage::new(Size::new(298.0, 420.0), LABEL_TEXT),
        ]))
        .await;
        let label = imported(&h.app, &h.editor_token, h.home, "a6").await["label"].clone();
        assert_eq!(label["crop"]["page_index"], 1, "{first_page}: {label}");
        assert_eq!(label["crop"]["suggestion_reason"], "whole_page");
    }
}

/// A page the renderer cannot say anything about (too heavy, damaged)
/// does not stop the import: the label is on another page. Fit on such a
/// page says why it can't.
#[tokio::test]
async fn a_page_that_cannot_be_looked_at_does_not_stop_the_import() {
    let outline = thuis_render::Rect::new(20.0, 20.0, 288.0, 432.0);
    let h = household_with(FakeRenderer::new().with_pdf_pages(vec![
        FakePage::new(FakeRenderer::A4, LABEL_TEXT).with_outline(outline),
        FakePage::new(FakeRenderer::A4, "Our new collection")
            .with_suggest_error(RenderError::Internal("the worker ran out of memory".into())),
        FakePage::new(FakeRenderer::A4, "Terms")
            .with_suggest_error(RenderError::PageTooLarge("a huge photo".into())),
    ]))
    .await;
    let detail = imported(&h.app, &h.editor_token, h.home, "heavy").await;
    let label = &detail["label"];
    assert_eq!(label["crop"]["page_index"], 0, "{label}");
    assert_eq!(label["crop"]["suggestion_reason"], "label_outline");
    assert_eq!(label["pages"][1]["suggested"], serde_json::Value::Null);
    assert_eq!(label["pages"][2]["suggested"], serde_json::Value::Null);
    assert_eq!(h.renderer.suggest_calls(), 3);
    let fit = suggestion(&h, &h.editor_token, label_id(&detail), 2).await;
    assert_problem(&fit, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(fit.value()["reason"], "returns.page_too_large");
}

/// A page that takes too long stops the asking (the person is waiting
/// for the upload), and a busy renderer stops the import as the label
/// render would.
#[tokio::test]
async fn a_slow_page_stops_the_asking_and_a_busy_renderer_the_import() {
    let slow = RenderError::Timeout { seconds: 20 };
    let h = household_with(FakeRenderer::new().with_pdf_pages(vec![
        FakePage::new(FakeRenderer::A4, LABEL_TEXT),
        FakePage::new(FakeRenderer::A4, "Slow").with_suggest_error(slow),
        FakePage::new(FakeRenderer::A4, "Not asked"),
    ]))
    .await;
    let detail = imported(&h.app, &h.editor_token, h.home, "slow").await;
    assert_eq!(detail["label"]["crop"]["page_index"], 0);
    assert_eq!(h.renderer.suggest_calls(), 2);

    let h = household_with(FakeRenderer::new().with_pdf_pages(vec![
        FakePage::new(FakeRenderer::A4, LABEL_TEXT),
        FakePage::new(FakeRenderer::A4, "Busy").with_suggest_error(RenderError::Busy),
    ]))
    .await;
    let refused = import(&h.app, &h.editor_token, h.home, &samples::pdf("busy"), None).await;
    assert_problem(&refused, StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    assert_eq!(refused.value()["reason"], "returns.render_busy");
    let list = h
        .app
        .get_as(&api("/cases?filter=all"), &h.editor_token)
        .await;
    assert!(list.value()["items"].as_array().unwrap().is_empty());
}
