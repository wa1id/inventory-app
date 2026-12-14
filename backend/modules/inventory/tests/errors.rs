//! Every endpoint's refusals: 401 without a session, 403 for a viewer,
//! 404 for an unknown id, 428 without If-Match, 412 with an old version.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use http::Method;
use serde_json::{Value, json};
use thuis_kernel::SpaceRole;
use thuis_testkit::areas::platform::samples;
use uuid::Uuid;

struct Ids {
    place: Uuid,
    container: Uuid,
    item: Uuid,
    photo: Uuid,
    tag: Uuid,
    space: Uuid,
}

/// (method, path, body, needs If-Match, a write)
fn endpoints(ids: &Ids) -> Vec<(Method, String, Option<Value>, bool, bool)> {
    let Ids {
        place,
        container,
        item,
        photo,
        tag,
        space,
    } = ids;
    vec![
        (Method::GET, "/places".into(), None, false, false),
        (
            Method::POST,
            "/places".into(),
            Some(json!({"space_id": space, "name": "P"})),
            false,
            true,
        ),
        (Method::GET, format!("/places/{place}"), None, false, false),
        (
            Method::PATCH,
            format!("/places/{place}"),
            Some(json!({"name": "Q"})),
            true,
            true,
        ),
        (
            Method::GET,
            format!("/places/{place}/deletion-impact"),
            None,
            false,
            false,
        ),
        (
            Method::POST,
            format!("/places/{place}/restore"),
            None,
            true,
            true,
        ),
        (
            Method::POST,
            format!("/places/{place}/move"),
            Some(json!({"space_id": Uuid::now_v7()})),
            true,
            true,
        ),
        (Method::GET, "/containers".into(), None, false, false),
        (
            Method::POST,
            "/containers".into(),
            Some(json!({"place_id": place})),
            false,
            true,
        ),
        (
            Method::GET,
            format!("/containers/{container}"),
            None,
            false,
            false,
        ),
        (
            Method::PATCH,
            format!("/containers/{container}"),
            Some(json!({"name": "C"})),
            true,
            true,
        ),
        (
            Method::GET,
            format!("/containers/{container}/deletion-impact"),
            None,
            false,
            false,
        ),
        (
            Method::POST,
            format!("/containers/{container}/restore"),
            None,
            true,
            true,
        ),
        (
            Method::POST,
            format!("/containers/{container}/move"),
            Some(json!({"place_id": place})),
            true,
            true,
        ),
        (
            Method::POST,
            format!("/containers/{container}/qr"),
            None,
            false,
            true,
        ),
        (Method::GET, "/items".into(), None, false, false),
        (Method::GET, "/items/recent".into(), None, false, false),
        (Method::GET, "/items/counts".into(), None, false, false),
        (
            Method::POST,
            "/items".into(),
            Some(json!({"container_id": container, "name": "I"})),
            false,
            true,
        ),
        (Method::GET, format!("/items/{item}"), None, false, false),
        (
            Method::PATCH,
            format!("/items/{item}"),
            Some(json!({"name": "J"})),
            true,
            true,
        ),
        (
            Method::POST,
            format!("/items/{item}/restore"),
            None,
            true,
            true,
        ),
        (
            Method::POST,
            format!("/items/{item}/move"),
            Some(json!({"container_id": container})),
            true,
            true,
        ),
        (
            Method::GET,
            format!("/items/{item}/photos"),
            None,
            false,
            false,
        ),
        (Method::GET, format!("/photos/{photo}"), None, false, false),
        (
            Method::PATCH,
            format!("/photos/{photo}"),
            Some(json!({"position": 3})),
            true,
            true,
        ),
        (Method::GET, "/tags".into(), None, false, false),
        (
            Method::POST,
            "/tags".into(),
            Some(json!({"space_id": space, "name": "t2"})),
            false,
            true,
        ),
        (
            Method::PATCH,
            format!("/tags/{tag}"),
            Some(json!({"name": "t3"})),
            true,
            true,
        ),
        (
            Method::POST,
            "/qr/resolve".into(),
            Some(json!({"payload": "0123456789abcdef0123456789abcdef"})),
            false,
            false,
        ),
        (
            Method::POST,
            "/qr/bindings".into(),
            Some(json!({"payload": "0123456789abcdef0123456789abcdef", "container_id": container})),
            false,
            true,
        ),
        (Method::GET, "/search?q=x".into(), None, false, false),
        (Method::GET, "/sync".into(), None, false, false),
        (
            Method::POST,
            "/imports".into(),
            Some(json!({"space_id": space, "format": 1})),
            false,
            true,
        ),
        (Method::DELETE, format!("/photos/{photo}"), None, true, true),
        (
            Method::DELETE,
            format!("/containers/{container}/qr"),
            None,
            false,
            true,
        ),
        (Method::DELETE, format!("/tags/{tag}"), None, true, true),
        (Method::DELETE, format!("/items/{item}"), None, true, true),
        (
            Method::DELETE,
            format!("/containers/{container}"),
            None,
            true,
            true,
        ),
        (Method::DELETE, format!("/places/{place}"), None, true, true),
    ]
}

async fn setup() -> (thuis_testkit::TestApp, Who, Who, Ids) {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let viewer = person(&app, "Viewer", "Partner").await;
    let space = shared(
        &app,
        "Home",
        &[(&ann, SpaceRole::Editor), (&viewer, SpaceRole::Viewer)],
    )
    .await;
    let (p, c, i) = tree(&app, &ann, space).await;
    let photo = expect(
        &upload(
            &app,
            Method::POST,
            &format!("/items/{}/photos", id(&i)),
            &ann.token,
            samples::png(10, 10),
            "image/png",
        )
        .await,
        201,
    );
    let tags = expect(
        &get(&app, &format!("/tags?space_id={space}"), &ann).await,
        200,
    );
    let ids = Ids {
        place: id(&p),
        container: id(&c),
        item: id(&i),
        photo: id(&photo),
        tag: id(&tags["items"][0]),
        space,
    };
    (app, ann, viewer, ids)
}

#[tokio::test]
async fn without_a_session_401_and_for_a_viewer_403() {
    let (app, _ann, viewer, ids) = setup().await;
    for (method, path, body, if_match, write) in endpoints(&ids) {
        let r = call(
            &app,
            method.clone(),
            &path,
            None,
            if_match.then_some(1),
            body.clone(),
        )
        .await;
        assert_eq!(r.status, 401, "{method} {path}: {}", r.text());
        // Restore finds deleted rows only (below).
        if write && !path.ends_with("/restore") {
            let r = call(
                &app,
                method.clone(),
                &path,
                Some(&viewer.token),
                if_match.then_some(1),
                body,
            )
            .await;
            assert_eq!(r.status, 403, "{method} {path}: {}", r.text());
        }
    }
    let ann = person(&app, "Ann2", "Partner").await;
    app.db
        .add_member(ids.space, ann.id, SpaceRole::Editor, None)
        .await;
    let extra = item(&app, &ann, ids.container, "Weg", &[]).await;
    expect(
        &delete(&app, &format!("/items/{}", id(&extra)), &ann, 1).await,
        204,
    );
    let gone = expect(
        &get(&app, &format!("/items/{}", id(&extra)), &viewer).await,
        200,
    );
    let r = call(
        &app,
        Method::POST,
        &format!("/items/{}/restore", id(&extra)),
        Some(&viewer.token),
        Some(version(&gone)),
        None,
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.text());
    // Photo uploads check access before reading the body.
    let r = upload(
        &app,
        Method::POST,
        &format!("/items/{}/photos", ids.item),
        &viewer.token,
        samples::png(5, 5),
        "image/png",
    )
    .await;
    assert_eq!(r.status, 403);
    for path in [
        format!("/photos/{}/content", ids.photo),
        format!("/photos/{}/thumbnail", ids.photo),
    ] {
        let r = upload(
            &app,
            Method::PUT,
            &path,
            &viewer.token,
            samples::png(5, 5),
            "image/png",
        )
        .await;
        assert_eq!(r.status, 403, "{path}");
    }
}

#[tokio::test]
async fn unknown_ids_404_missing_if_match_428_old_versions_412() {
    let (app, ann, _viewer, ids) = setup().await;
    let unknown = Ids {
        place: Uuid::now_v7(),
        container: Uuid::now_v7(),
        item: Uuid::now_v7(),
        photo: Uuid::now_v7(),
        tag: Uuid::now_v7(),
        space: Uuid::now_v7(),
    };
    for ((method, path, body, if_match, _), (_, real_path, _, _, _)) in
        endpoints(&unknown).into_iter().zip(endpoints(&ids))
    {
        if path == real_path || path.ends_with("/restore") {
            continue; // no id in the path; restore is 404 for live rows anyway
        }
        let r = call(
            &app,
            method.clone(),
            &path,
            Some(&ann.token),
            if_match.then_some(1),
            body,
        )
        .await;
        assert_eq!(r.status, 404, "{method} {path}: {}", r.text());
    }
    for (method, path, body, if_match, _) in endpoints(&ids) {
        if !if_match {
            continue;
        }
        let r = call(
            &app,
            method.clone(),
            &path,
            Some(&ann.token),
            None,
            body.clone(),
        )
        .await;
        assert_eq!(r.status, 428, "{method} {path}: {}", r.text());
        let r = call(
            &app,
            method.clone(),
            &path,
            Some(&ann.token),
            Some(99),
            body,
        )
        .await;
        if path.ends_with("/restore") {
            // Restoring a live row: there is no deleted row to restore.
            assert_eq!(r.status, 404, "{method} {path}: {}", r.text());
        } else {
            assert_eq!(r.status, 412, "{method} {path}: {}", r.text());
        }
    }
}
