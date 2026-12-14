//! Moving within a space and between spaces: ids, tags, photos, QR tokens
//! kept; departures written; short code clashes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use http::Method;
use serde_json::{Value, json};
use thuis_kernel::SpaceRole;
use thuis_testkit::areas::platform::samples;
use uuid::Uuid;

async fn mv(
    app: &thuis_testkit::TestApp,
    who: &Who,
    path: &str,
    v: i64,
    body: Value,
) -> thuis_testkit::TestResponse {
    call(
        app,
        Method::POST,
        path,
        Some(&who.token),
        Some(v),
        Some(body),
    )
    .await
}

async fn departures(app: &thuis_testkit::TestApp, space: Uuid) -> Vec<(String, Uuid, i32)> {
    sqlx::query_as::<_, (String, Uuid, i32)>(
        "SELECT entity, entity_id, entity_version FROM inventory.departures WHERE space_id = $1 ORDER BY entity, entity_id",
    )
    .bind(space)
    .fetch_all(app.db.superuser())
    .await
    .unwrap()
}

#[tokio::test]
async fn an_item_moves_within_a_space_and_to_another_space() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    let (_, c, i) = tree(&app, &ann, ann.personal).await;
    let p2 = place(&app, &ann, ann.personal, "Zolder").await;
    let c2 = container(&app, &ann, id(&p2), "Doos").await;

    // Within: one row changes.
    let r = mv(
        &app,
        &ann,
        &format!("/items/{}/move", id(&i)),
        1,
        json!({"container_id": c2["id"]}),
    )
    .await;
    let moved = expect(&r, 200);
    assert_eq!(moved["container_id"], c2["id"]);
    assert_eq!(version(&moved), 2);
    assert!(departures(&app, ann.personal).await.is_empty());

    // With a photo, to Home.
    let r = upload(
        &app,
        Method::POST,
        &format!("/items/{}/photos", id(&i)),
        &ann.token,
        samples::png(30, 20),
        "image/png",
    )
    .await;
    let photo = expect(&r, 201);
    let hp = place(&app, &ann, home, "Keuken").await;
    let hc = container(&app, &ann, id(&hp), "Lade").await;
    let r = mv(
        &app,
        &ann,
        &format!("/items/{}/move", id(&i)),
        2,
        json!({"container_id": hc["id"]}),
    )
    .await;
    let moved = expect(&r, 200);
    assert_eq!(moved["id"], i["id"], "same id");
    assert_eq!(moved["space_id"], json!(home));
    assert_eq!(moved["tags"][0]["name"], "werk");
    let tag_space: Uuid = sqlx::query_scalar("SELECT space_id FROM inventory.tags WHERE id = $1")
        .bind(
            moved["tags"][0]["id"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap(),
        )
        .fetch_one(app.db.superuser())
        .await
        .unwrap();
    assert_eq!(tag_space, home, "the tag is the target space's");
    let ph = &moved["photos"][0];
    assert_eq!(ph["id"], photo["id"]);
    assert_eq!(ph["space_id"], json!(home));
    assert_ne!(
        ph["file_id"], photo["file_id"],
        "a new file row in the target space"
    );
    assert_eq!(ph["sha256"], photo["sha256"]);
    let r = app
        .get_as(
            &format!("/api/v1/files/{}/content", ph["file_id"].as_str().unwrap()),
            &ann.token,
        )
        .await;
    assert_eq!(r.status, 200);
    let gone = app
        .get_as(
            &format!("/api/v1/files/{}", photo["file_id"].as_str().unwrap()),
            &ann.token,
        )
        .await;
    assert_eq!(gone.status, 404, "the old file row is deleted");

    let left = departures(&app, ann.personal).await;
    assert!(
        left.iter().any(|(e, id, v)| e == "item"
            && *id == common::id(&i)
            && i64::from(*v) == version(&moved)),
        "{left:?}"
    );
    assert!(left.iter().any(|(e, _, _)| e == "photo"), "{left:?}");
    assert!(left.iter().any(|(e, _, _)| e == "item_tag"), "{left:?}");
    let _ = c;
}

#[tokio::test]
async fn a_container_moves_with_its_items_label_and_a_new_code_when_taken() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    let (_, c, i) = tree(&app, &ann, ann.personal).await;
    let r = call(
        &app,
        Method::POST,
        &format!("/containers/{}/qr", id(&c)),
        Some(&ann.token),
        None,
        None,
    )
    .await;
    let qr = expect(&r, 201);
    let hp = place(&app, &ann, home, "Kelder").await;
    // Take the container's short code in Home.
    let code = c["short_code"].as_str().unwrap();
    let clash = container(&app, &ann, id(&hp), "Other").await;
    sqlx::query("UPDATE inventory.containers SET short_code = $2 WHERE id = $1")
        .bind(id(&clash))
        .bind(code)
        .execute(app.db.superuser())
        .await
        .unwrap();

    let current = expect(
        &get(&app, &format!("/containers/{}", id(&c)), &ann).await,
        200,
    );
    let r = mv(
        &app,
        &ann,
        &format!("/containers/{}/move", id(&c)),
        version(&current),
        json!({"place_id": hp["id"]}),
    )
    .await;
    let result = expect(&r, 200);
    assert_eq!(result["moved"]["containers"], 1);
    assert_eq!(result["moved"]["items"], 1);
    assert_eq!(result["moved"]["qr_bindings"], 1);
    let change = &result["short_codes_changed"][0];
    assert_eq!(change["old"], code);
    assert_ne!(change["new"], code);

    let item = expect(&get(&app, &format!("/items/{}", id(&i)), &ann).await, 200);
    assert_eq!(item["space_id"], json!(home));
    let scan = expect(
        &post(&app, "/qr/resolve", &ann, json!({"payload": qr["payload"]})).await,
        200,
    );
    assert_eq!(scan["outcome"], "bound");
    assert_eq!(scan["container"]["id"], c["id"], "the label keeps working");
    let left = departures(&app, ann.personal).await;
    for kind in ["container", "item", "qr_binding", "item_tag"] {
        assert!(left.iter().any(|(e, _, _)| e == kind), "{kind}: {left:?}");
    }
}

#[tokio::test]
async fn a_place_moves_whole_and_needs_write_in_both_spaces() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let bob = person(&app, "Bob", "Partner").await;
    let home = shared(
        &app,
        "Home",
        &[(&ann, SpaceRole::Editor), (&bob, SpaceRole::Viewer)],
    )
    .await;
    let (p, c, i) = tree(&app, &ann, ann.personal).await;
    // A deleted item moves too.
    let extra = item(&app, &ann, id(&c), "Oud", &[]).await;
    expect(
        &delete(&app, &format!("/items/{}", id(&extra)), &ann, 1).await,
        204,
    );

    let r = mv(
        &app,
        &ann,
        &format!("/places/{}/move", id(&p)),
        1,
        json!({"space_id": ann.personal}),
    )
    .await;
    expect(&r, 422);
    let r = mv(
        &app,
        &ann,
        &format!("/places/{}/move", id(&p)),
        1,
        json!({"space_id": bob.personal}),
    )
    .await;
    assert!(r.status == 403 || r.status == 404, "{}", r.text());
    let r = mv(
        &app,
        &ann,
        &format!("/places/{}/move", id(&p)),
        1,
        json!({"space_id": home}),
    )
    .await;
    let result = expect(&r, 200);
    assert_eq!(result["moved"]["places"], 1);
    assert_eq!(result["moved"]["containers"], 1);
    assert_eq!(result["moved"]["items"], 2);
    let space: Uuid = sqlx::query_scalar("SELECT space_id FROM inventory.items WHERE id = $1")
        .bind(id(&extra))
        .fetch_one(app.db.superuser())
        .await
        .unwrap();
    assert_eq!(space, home);
    let item = expect(&get(&app, &format!("/items/{}", id(&i)), &bob).await, 200);
    assert_eq!(item["place"]["id"], p["id"]);

    // A viewer cannot move it back out.
    let place_now = expect(&get(&app, &format!("/places/{}", id(&p)), &bob).await, 200);
    let r = mv(
        &app,
        &bob,
        &format!("/places/{}/move", id(&p)),
        version(&place_now),
        json!({"space_id": bob.personal}),
    )
    .await;
    expect(&r, 403);
}

#[tokio::test]
async fn drop_zones_do_not_move_but_their_items_do() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    let snap = expect(
        &post(
            &app,
            "/items",
            &ann,
            json!({"space_id": ann.personal, "name": "Snap"}),
        )
        .await,
        201,
    );
    let zone_p = expect(
        &get(
            &app,
            &format!("/places/{}", snap["place"]["id"].as_str().unwrap()),
            &ann,
        )
        .await,
        200,
    );
    let zone_c = expect(
        &get(
            &app,
            &format!("/containers/{}", snap["container"]["id"].as_str().unwrap()),
            &ann,
        )
        .await,
        200,
    );
    let r = mv(
        &app,
        &ann,
        &format!("/places/{}/move", id(&zone_p)),
        version(&zone_p),
        json!({"space_id": home}),
    )
    .await;
    expect(&r, 409);
    let hp = place(&app, &ann, home, "Hal").await;
    let r = mv(
        &app,
        &ann,
        &format!("/containers/{}/move", id(&zone_c)),
        version(&zone_c),
        json!({"place_id": hp["id"]}),
    )
    .await;
    expect(&r, 409);
    // Into the other space's drop zone.
    let other = expect(
        &post(&app, "/items", &ann, json!({"space_id": home, "name": "x"})).await,
        201,
    );
    let r = mv(
        &app,
        &ann,
        &format!("/items/{}/move", id(&snap)),
        1,
        json!({"container_id": other["container"]["id"]}),
    )
    .await;
    let moved = expect(&r, 200);
    assert_eq!(moved["space_id"], json!(home));
}

#[tokio::test]
async fn writes_emit_events_and_moves_reach_both_spaces() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    let (_, _, i) = tree(&app, &ann, ann.personal).await;
    let hp = place(&app, &ann, home, "Keuken").await;
    let hc = container(&app, &ann, id(&hp), "Lade").await;
    let r = mv(
        &app,
        &ann,
        &format!("/items/{}/move", id(&i)),
        1,
        json!({"container_id": hc["id"]}),
    )
    .await;
    expect(&r, 200);
    let events: Vec<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT type, space_id FROM core.events WHERE entity_id = $1 ORDER BY at, id",
    )
    .bind(id(&i))
    .fetch_all(app.db.superuser())
    .await
    .unwrap();
    assert!(
        events.contains(&("inventory.item.created".into(), Some(ann.personal))),
        "{events:?}"
    );
    assert!(
        events.contains(&("inventory.item.moved".into(), Some(ann.personal))),
        "{events:?}"
    );
    assert!(
        events.contains(&("inventory.item.moved".into(), Some(home))),
        "{events:?}"
    );
    let audit: Vec<(String,)> =
        sqlx::query_as("SELECT action FROM core.audit_log WHERE entity_id = $1 ORDER BY at")
            .bind(id(&i))
            .fetch_all(app.db.superuser())
            .await
            .unwrap();
    assert!(
        audit.iter().any(|(a,)| a == "inventory.item.moved"),
        "{audit:?}"
    );
}
