//! Label import, the frame, previews, templates on the next import, and
//! renderer errors in plain words.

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
async fn a_pdf_label_becomes_a_case_with_fields_and_a_suggested_frame() {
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
    assert_eq!(case["status"], "imported");
    assert_eq!(case["shop"]["name"], "Zalando");
    assert_eq!(case["title"], "Zalando");
    assert_eq!(case["order_ref"], "10203040506");
    assert_eq!(case["tracking_number"], "3SABCD1234567");
    assert_eq!(case["carrier"], "postnl");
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
    assert_eq!(label["fields"]["shop"]["value"], "Zalando");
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

    let id = case_id(&detail);
    let timeline = app
        .get_as(&api(&format!("/cases/{id}/timeline")), &h.viewer_token)
        .await
        .value();
    assert_eq!(timeline["items"][0]["kind"], "imported");
    assert_eq!(timeline["items"][0]["actor_id"], h.editor.id.to_string());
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
    assert!(detail["case"]["shop"].is_null());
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
            .get_as(&api("/cases?status=all"), &h.editor_token)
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

    let id = case_id(&detail);
    let timeline = app
        .get_as(&api(&format!("/cases/{id}/timeline")), &h.viewer_token)
        .await
        .value();
    assert_eq!(timeline["items"][1]["kind"], "crop_changed");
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
    assert_eq!(template["shop"]["name"], "Zalando");
    assert_eq!(template["page_width"], 288.0);
    assert_eq!(template["rect"]["width"], 200.0);
    assert_eq!(template["use_count"], 0);

    let next = imported(app, &h.owner_token, h.home, "second").await;
    let crop = &next["label"]["crop"];
    assert_eq!(crop["source"], "template");
    assert_eq!(crop["rect"]["width"], 200.0);
    assert_eq!(next["label"]["template_id"], template["id"]);
    assert_eq!(next["case"]["shop"]["name"], "Zalando");
    let list = app
        .get_as(&api("/templates"), &h.viewer_token)
        .await
        .value();
    assert_eq!(list["items"][0]["use_count"], 1);
    assert_eq!(list["items"][0]["last_used_at"], "2026-12-13T09:00:00Z");

    // Another space does not see it.
    let elsewhere = imported(app, &h.editor_token, h.editor.personal_space, "third").await;
    assert_eq!(elsewhere["label"]["crop"]["source"], "suggested");
}

#[tokio::test]
async fn a_new_label_for_a_case_becomes_its_label() {
    let h = household().await;
    let app = &h.app;
    let made = created(app, &h.editor_token, h.home, json!({})).await;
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
    let timeline = app
        .get_as(&api(&format!("/cases/{id}/timeline")), &h.viewer_token)
        .await
        .value();
    let kinds: Vec<&str> = timeline["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["created", "label_added", "label_added"]);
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

/// Saving the frame it already has changes nothing: same version, no
/// timeline entry, the template it came from stays credited.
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
    let timeline = app
        .get_as(
            &api(&format!("/cases/{}/timeline", case_id(&detail))),
            &h.editor_token,
        )
        .await
        .value();
    assert!(
        timeline["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["kind"] != "crop_changed")
    );
}

/// "Remember for Zalando" from the app: one request replaces the shop's
/// older position for the same page size, the name defaults to the shop,
/// and the label says the shop has a position (the switch's default).
#[tokio::test]
async fn saving_a_shop_position_replaces_the_older_one() {
    let h = household().await;
    let app = &h.app;
    let first = imported(app, &h.editor_token, h.home, "pos-one").await;
    assert_eq!(first["label"]["shop_has_position"], false);
    let token = h.editor_token.as_str();
    let save = |label: Uuid, replace: bool| async move {
        let response = app
            .send(
                Method::POST,
                &api("/templates"),
                Some(token),
                Some(&json!({ "label_id": label, "replace_shop_positions": replace })),
            )
            .await;
        assert_eq!(response.status, StatusCode::CREATED, "{}", response.text());
        response.value()
    };
    let older = save(label_id(&first), false).await;
    assert_eq!(older["name"], "Zalando");
    // An older position with uses: a fresh save still wins the next import.
    sqlx::query(
        "UPDATE returns.templates SET use_count = 5, last_used_at = now() - interval '1 day' \
         WHERE id = $1",
    )
    .bind(older["id"].as_str().unwrap().parse::<Uuid>().unwrap())
    .execute(app.db.superuser())
    .await
    .unwrap();
    let second = imported(app, &h.editor_token, h.home, "pos-two").await;
    assert_eq!(second["label"]["shop_has_position"], true);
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
    let newer = save(label_id(&second), true).await;
    let list = app
        .get_as(&api("/templates?scope=all"), &h.editor_token)
        .await
        .value();
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["id"], newer["id"]);
    let third = imported(app, &h.owner_token, h.home, "pos-three").await;
    assert_eq!(third["label"]["template_id"], newer["id"]);
    assert_eq!(third["label"]["crop"]["rect"]["width"], 200.0);
    // Without a shop there is nothing to replace.
    let cleared = act(
        app,
        &h.editor_token,
        Method::PATCH,
        &format!("/cases/{}", case_id(&third)),
        version(&third),
        Some(json!({ "clear": ["shop"] })),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.text());
    let refused = app
        .send(
            Method::POST,
            &api("/templates"),
            Some(&h.editor_token),
            Some(&json!({ "label_id": label_id(&third), "replace_shop_positions": true })),
        )
        .await;
    assert_problem(&refused, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    assert_eq!(refused.value()["reason"], "returns.template_needs_shop");
    assert_eq!(refused.value()["params"]["field"], "shop_name");
}
