//! The REST endpoints: success paths and their 401, 403, 404, 412, 428.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use http::Method;
use serde_json::json;
use thuis_kernel::SpaceRole;
use thuis_testkit::areas::platform::samples;
use uuid::Uuid;

#[tokio::test]
async fn places_crud_with_versions() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;

    let p = place(&app, &ann, ann.personal, "Garage").await;
    assert_eq!(p["name"], "Garage");
    assert_eq!(p["kind"], "normal");
    assert_eq!(p["icon"], "cube");
    let pid = id(&p);

    let r = get(&app, &format!("/places/{pid}"), &ann).await;
    let got = expect(&r, 200);
    assert_eq!(r.header("etag"), Some("\"1\""));
    assert_eq!(got["container_count"], 0);

    // 428 without If-Match, 412 with an old version.
    let r = call(
        &app,
        Method::PATCH,
        &format!("/places/{pid}"),
        Some(&ann.token),
        None,
        Some(json!({"name": "Schuur"})),
    )
    .await;
    expect(&r, 428);
    let r = patch(
        &app,
        &format!("/places/{pid}"),
        &ann,
        7,
        json!({"name": "Schuur"}),
    )
    .await;
    expect(&r, 412);
    let r = patch(
        &app,
        &format!("/places/{pid}"),
        &ann,
        1,
        json!({"name": "Schuur", "color": "#112233"}),
    )
    .await;
    let updated = expect(&r, 200);
    assert_eq!(updated["name"], "Schuur");
    assert_eq!(version(&updated), 2);

    // Unknown fields and bad values are 422.
    let r = patch(
        &app,
        &format!("/places/{pid}"),
        &ann,
        2,
        json!({"nmae": "x"}),
    )
    .await;
    assert!(r.status.is_client_error(), "{}", r.text());
    let r = patch(
        &app,
        &format!("/places/{pid}"),
        &ann,
        2,
        json!({"name": "  "}),
    )
    .await;
    expect(&r, 422);

    // Listed, then deleted and restored.
    let list = expect(&get(&app, "/places", &ann).await, 200);
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == updated["id"])
    );
    let r = delete(&app, &format!("/places/{pid}"), &ann, 2).await;
    expect(&r, 204);
    let list = expect(&get(&app, "/places", &ann).await, 200);
    assert!(
        !list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == updated["id"])
    );
    let deleted = expect(&get(&app, &format!("/places/{pid}"), &ann).await, 200);
    assert!(deleted["deleted_at"].is_string());
    let r = call(
        &app,
        Method::POST,
        &format!("/places/{pid}/restore"),
        Some(&ann.token),
        Some(version(&deleted)),
        None,
    )
    .await;
    let restored = expect(&r, 200);
    assert!(restored["deleted_at"].is_null());

    // 404 for an unknown id, 401 without a session.
    let r = get(&app, &format!("/places/{}", Uuid::now_v7()), &ann).await;
    expect(&r, 404);
    let r = call(&app, Method::GET, "/places", None, None, None).await;
    expect(&r, 401);
}

#[tokio::test]
async fn deleting_a_place_cascades_and_restore_brings_it_all_back() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (p, c, i) = tree(&app, &ann, ann.personal).await;
    let (pid, cid, iid) = (id(&p), id(&c), id(&i));

    let impact = expect(
        &get(&app, &format!("/places/{pid}/deletion-impact"), &ann).await,
        200,
    );
    assert_eq!(impact, json!({"containers": 1, "items": 1, "photos": 0}));
    let impact = expect(
        &get(&app, &format!("/containers/{cid}/deletion-impact"), &ann).await,
        200,
    );
    assert_eq!(impact["items"], 1);

    expect(&delete(&app, &format!("/places/{pid}"), &ann, 1).await, 204);
    let item = expect(&get(&app, &format!("/items/{iid}"), &ann).await, 200);
    assert!(item["deleted_at"].is_string());
    // Restoring a child first is refused.
    let r = call(
        &app,
        Method::POST,
        &format!("/items/{iid}/restore"),
        Some(&ann.token),
        Some(version(&item)),
        None,
    )
    .await;
    expect(&r, 409);
    let deleted = expect(&get(&app, &format!("/places/{pid}"), &ann).await, 200);
    let r = call(
        &app,
        Method::POST,
        &format!("/places/{pid}/restore"),
        Some(&ann.token),
        Some(version(&deleted)),
        None,
    )
    .await;
    expect(&r, 200);
    let item = expect(&get(&app, &format!("/items/{iid}"), &ann).await, 200);
    assert!(item["deleted_at"].is_null());
    assert_eq!(item["tags"][0]["name"], "werk");
    let c = expect(&get(&app, &format!("/containers/{cid}"), &ann).await, 200);
    assert!(c["deleted_at"].is_null());
}

#[tokio::test]
async fn containers_have_short_codes_and_qr_labels() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let p = place(&app, &ann, ann.personal, "Garage").await;
    let c = container(&app, &ann, id(&p), "Tools").await;
    let code = c["short_code"].as_str().unwrap();
    assert!(code.starts_with("BOX-"), "{code}");
    assert_eq!(code.len(), 8);
    let cid = id(&c);

    // Patch: clear the name, change the type.
    let r = patch(
        &app,
        &format!("/containers/{cid}"),
        &ann,
        1,
        json!({"visual_type": "shelf", "clear": ["name"]}),
    )
    .await;
    let c2 = expect(&r, 200);
    assert!(c2["name"].is_null());
    assert_eq!(c2["visual_type"], "shelf");
    assert_eq!(c2["short_code"], code, "the code stays");

    // A label: create, resolve, delete.
    let r = call(
        &app,
        Method::POST,
        &format!("/containers/{cid}/qr"),
        Some(&ann.token),
        None,
        None,
    )
    .await;
    let qr = expect(&r, 201);
    let payload = qr["payload"].as_str().unwrap().to_owned();
    assert!(payload.starts_with("inventory://c/"));
    let scan = expect(
        &post(&app, "/qr/resolve", &ann, json!({"payload": payload})).await,
        200,
    );
    assert_eq!(scan["outcome"], "bound");
    assert_eq!(scan["container"]["id"], c2["id"]);
    // A second label replaces the first.
    let r = call(
        &app,
        Method::POST,
        &format!("/containers/{cid}/qr"),
        Some(&ann.token),
        None,
        None,
    )
    .await;
    let qr2 = expect(&r, 201);
    assert_ne!(qr2["token"], qr["token"]);
    let scan = expect(
        &post(&app, "/qr/resolve", &ann, json!({"payload": payload})).await,
        200,
    );
    assert_eq!(scan["outcome"], "unknown");
    // Binding a scanned label.
    let token = "0123456789abcdef0123456789abcdef";
    let r = post(
        &app,
        "/qr/bindings",
        &ann,
        json!({"payload": format!("inventory://c/{token}"), "container_id": cid}),
    )
    .await;
    expect(&r, 201);
    let scan = expect(
        &post(&app, "/qr/resolve", &ann, json!({"payload": token})).await,
        200,
    );
    assert_eq!(scan["outcome"], "bound");
    let scan = expect(
        &post(
            &app,
            "/qr/resolve",
            &ann,
            json!({"payload": "https://example.com"}),
        )
        .await,
        200,
    );
    assert_eq!(scan["outcome"], "invalid");
    let r = call(
        &app,
        Method::DELETE,
        &format!("/containers/{cid}/qr"),
        Some(&ann.token),
        None,
        None,
    )
    .await;
    expect(&r, 204);
    let r = call(
        &app,
        Method::DELETE,
        &format!("/containers/{cid}/qr"),
        Some(&ann.token),
        None,
        None,
    )
    .await;
    expect(&r, 404);
}

#[tokio::test]
async fn items_tags_counts_and_recent() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, c, i) = tree(&app, &ann, ann.personal).await;
    let iid = id(&i);
    assert_eq!(i["quantity"], 1);
    assert_eq!(i["tags"].as_array().unwrap().len(), 1);

    let r = patch(
        &app,
        &format!("/items/{iid}"),
        &ann,
        1,
        json!({"quantity": 0, "tags": ["Werk", "Elektrisch"], "notes": "blauwe koffer"}),
    )
    .await;
    let i2 = expect(&r, 200);
    assert_eq!(i2["quantity"], 0);
    let names: Vec<&str> = i2["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"werk") && names.contains(&"Elektrisch"),
        "{names:?}"
    );
    let r = patch(
        &app,
        &format!("/items/{iid}"),
        &ann,
        2,
        json!({"quantity": 10000}),
    )
    .await;
    expect(&r, 422);
    let r = patch(
        &app,
        &format!("/items/{iid}"),
        &ann,
        2,
        json!({"clear": ["notes"]}),
    )
    .await;
    assert!(expect(&r, 200)["notes"].is_null());

    // A quick snap: no container, no name: the space's drop zone.
    let r = post(&app, "/items", &ann, json!({"space_id": ann.personal})).await;
    let snap = expect(&r, 201);
    assert_eq!(snap["name"], "");
    assert_eq!(snap["container"]["kind"], "drop_zone");
    let r = post(
        &app,
        "/items",
        &ann,
        json!({"space_id": ann.personal, "name": ""}),
    )
    .await;
    expect(&r, 422);

    let counts = expect(&get(&app, "/items/counts", &ann).await, 200);
    assert_eq!(counts, json!({"total": 2, "unsorted": 1}));
    let unsorted = expect(&get(&app, "/items?unsorted=true", &ann).await, 200);
    assert_eq!(unsorted["items"].as_array().unwrap().len(), 1);
    let in_c = expect(
        &get(&app, &format!("/items?container_id={}", id(&c)), &ann).await,
        200,
    );
    assert_eq!(in_c["items"][0]["id"], i["id"]);
    let recent = expect(&get(&app, "/items/recent?limit=1", &ann).await, 200);
    assert_eq!(recent["items"][0]["id"], snap["id"]);

    // Tags: list, rename (items follow), delete (links go).
    let tags = expect(
        &get(&app, &format!("/tags?space_id={}", ann.personal), &ann).await,
        200,
    );
    let werk = tags["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "werk")
        .unwrap()
        .clone();
    let r = post(
        &app,
        "/tags",
        &ann,
        json!({"space_id": ann.personal, "name": "WERK"}),
    )
    .await;
    assert_eq!(expect(&r, 200)["id"], werk["id"]);
    let r = patch(
        &app,
        &format!("/tags/{}", id(&werk)),
        &ann,
        version(&werk),
        json!({"name": "Elektrisch"}),
    )
    .await;
    expect(&r, 409);
    let r = patch(
        &app,
        &format!("/tags/{}", id(&werk)),
        &ann,
        version(&werk),
        json!({"name": "Klussen"}),
    )
    .await;
    let renamed = expect(&r, 200);
    let found = expect(&get(&app, "/search?q=klussen", &ann).await, 200);
    assert_eq!(found["items"][0]["id"], i["id"]);
    expect(
        &delete(
            &app,
            &format!("/tags/{}", id(&werk)),
            &ann,
            version(&renamed),
        )
        .await,
        204,
    );
    let i3 = expect(&get(&app, &format!("/items/{iid}"), &ann).await, 200);
    assert_eq!(i3["tags"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn drop_zone_rules() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let r = post(
        &app,
        "/items",
        &ann,
        json!({"space_id": ann.personal, "name": "Sleutels"}),
    )
    .await;
    let snap = expect(&r, 201);
    let zone_c = expect(
        &get(
            &app,
            &format!("/containers/{}", snap["container"]["id"].as_str().unwrap()),
            &ann,
        )
        .await,
        200,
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
    assert_eq!(zone_p["kind"], "drop_zone");
    assert_eq!(zone_c["short_code"], "DROP-ZONE");

    let r = patch(
        &app,
        &format!("/places/{}", id(&zone_p)),
        &ann,
        version(&zone_p),
        json!({"name": "x"}),
    )
    .await;
    expect(&r, 409);
    let r = delete(
        &app,
        &format!("/places/{}", id(&zone_p)),
        &ann,
        version(&zone_p),
    )
    .await;
    expect(&r, 409);
    let r = delete(
        &app,
        &format!("/containers/{}", id(&zone_c)),
        &ann,
        version(&zone_c),
    )
    .await;
    expect(&r, 409);
    let r = post(
        &app,
        "/containers",
        &ann,
        json!({"place_id": zone_p["id"], "name": "x"}),
    )
    .await;
    expect(&r, 409);
    let r = call(
        &app,
        Method::POST,
        &format!("/containers/{}/qr", id(&zone_c)),
        Some(&ann.token),
        None,
        None,
    )
    .await;
    expect(&r, 409);

    // Filing the item moves it out of the drop zone.
    let p = place(&app, &ann, ann.personal, "Hal").await;
    let c = container(&app, &ann, id(&p), "Kast").await;
    let r = post(
        &app,
        &format!("/items/{}/move", id(&snap)),
        &ann,
        json!({"container_id": c["id"]}),
    )
    .await;
    assert_eq!(r.status, 428);
    let r = call(
        &app,
        Method::POST,
        &format!("/items/{}/move", id(&snap)),
        Some(&ann.token),
        Some(version(&snap)),
        Some(json!({"container_id": c["id"]})),
    )
    .await;
    let moved = expect(&r, 200);
    assert_eq!(moved["container_id"], c["id"]);
    let counts = expect(&get(&app, "/items/counts", &ann).await, 200);
    assert_eq!(counts["unsorted"], 0);
}

#[tokio::test]
async fn photos_through_the_file_store() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, _, i) = tree(&app, &ann, ann.personal).await;
    let iid = id(&i);

    let r = upload(
        &app,
        Method::POST,
        &format!("/items/{iid}/photos"),
        &ann.token,
        samples::png(40, 30),
        "image/png",
    )
    .await;
    let photo = expect(&r, 201);
    assert_eq!(photo["has_content"], true);
    assert_eq!(photo["width"], 40);
    assert_eq!(photo["position"], 0);
    let pid = id(&photo);
    let r = upload(
        &app,
        Method::POST,
        &format!("/items/{iid}/photos"),
        &ann.token,
        samples::zip(),
        "application/zip",
    )
    .await;
    assert!(r.status == 415 || r.status == 422, "{}", r.text());

    let r = upload(
        &app,
        Method::POST,
        &format!("/items/{iid}/photos"),
        &ann.token,
        samples::png(20, 10),
        "image/png",
    )
    .await;
    let second = expect(&r, 201);
    assert_eq!(second["position"], 1);
    let list = expect(&get(&app, &format!("/items/{iid}/photos"), &ann).await, 200);
    assert_eq!(list["photos"][0]["id"], photo["id"], "cover first");

    // Thumbnail, then reorder, then the content PUT rules.
    let r = upload(
        &app,
        Method::PUT,
        &format!("/photos/{pid}/thumbnail"),
        &ann.token,
        samples::png(8, 6),
        "image/png",
    )
    .await;
    let with_thumb = expect(&r, 200);
    assert!(with_thumb["thumb_file_id"].is_string());
    let r = patch(
        &app,
        &format!("/photos/{}", id(&second)),
        &ann,
        version(&second),
        json!({"position": -1}),
    )
    .await;
    expect(&r, 200);
    let list = expect(&get(&app, &format!("/items/{iid}/photos"), &ann).await, 200);
    assert_eq!(list["photos"][0]["id"], second["id"]);
    let r = upload(
        &app,
        Method::PUT,
        &format!("/photos/{pid}/content"),
        &ann.token,
        samples::png(40, 30),
        "image/png",
    )
    .await;
    expect(&r, 200);
    let r = upload(
        &app,
        Method::PUT,
        &format!("/photos/{pid}/content"),
        &ann.token,
        samples::png(41, 30),
        "image/png",
    )
    .await;
    expect(&r, 409);

    // The bytes are served by the files area.
    let file = photo["file_id"].as_str().unwrap();
    let r = app
        .get_as(&format!("/api/v1/files/{file}/content"), &ann.token)
        .await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.body.as_ref(), samples::png(40, 30).as_slice());

    let current = expect(&get(&app, &format!("/photos/{pid}"), &ann).await, 200);
    expect(
        &delete(&app, &format!("/photos/{pid}"), &ann, version(&current)).await,
        204,
    );
    let list = expect(&get(&app, &format!("/items/{iid}/photos"), &ann).await, 200);
    assert_eq!(list["photos"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn search_finds_names_tags_codes_and_suggests() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let p = place(&app, &ann, ann.personal, "Zolder").await;
    let c = container(&app, &ann, id(&p), "Winterkleren").await;
    item(&app, &ann, id(&c), "Wollen sjaal", &["Café"]).await;
    item(&app, &ann, id(&c), "USB-C kabel", &[]).await;

    let r = expect(&get(&app, "/search?q=sjaal", &ann).await, 200);
    assert_eq!(r["items"].as_array().unwrap().len(), 1);
    assert_eq!(r["items"][0]["match_kind"], "direct");
    let r = expect(&get(&app, "/search?q=cafe", &ann).await, 200);
    assert_eq!(r["items"][0]["name"], "Wollen sjaal", "accents fold");
    let r = expect(&get(&app, "/search?q=usbc", &ann).await, 200);
    assert_eq!(r["items"][0]["name"], "USB-C kabel");
    let r = expect(&get(&app, "/search?q=zolder", &ann).await, 200);
    assert!(
        r["locations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["kind"] == "place")
    );
    let code = c["short_code"].as_str().unwrap();
    let r = expect(
        &get(&app, &format!("/search?q={}", code.to_lowercase()), &ann).await,
        200,
    );
    assert!(
        r["locations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["id"] == c["id"])
    );
    // Everything in a container matches through its name.
    let r = expect(&get(&app, "/search?q=winterkleren", &ann).await, 200);
    assert_eq!(r["items"].as_array().unwrap().len(), 2);
    let r = expect(&get(&app, "/search?q=sjaak", &ann).await, 200);
    assert!(r["items"].as_array().unwrap().is_empty());
    assert_eq!(r["did_you_mean"], "sjaal");
    let r = expect(&get(&app, "/search?q=", &ann).await, 200);
    assert!(r["items"].as_array().unwrap().is_empty());
}

/// Who may do what: admin, owner, editor, viewer, non-member, a person
/// without inventory permissions, and an agent token.
#[tokio::test]
async fn permission_matrix() {
    let app = app().await;
    let boss = admin(&app, "Boss").await;
    let owner = person(&app, "Owner", "Partner").await;
    let editor = person(&app, "Editor", "Kid").await;
    let viewer = person(&app, "Viewer", "Partner").await;
    let sitter = person(&app, "Sitter", "House-sitter").await;
    let outsider = person(&app, "Outsider", "Partner").await;
    let bare = person(&app, "Bare", "").await;
    let space = shared(
        &app,
        "Home",
        &[
            (&owner, SpaceRole::Owner),
            (&editor, SpaceRole::Editor),
            (&viewer, SpaceRole::Viewer),
            (&sitter, SpaceRole::Editor),
            (&bare, SpaceRole::Editor),
        ],
    )
    .await;
    let agent_token = app.db.agent_session(owner.id, &["printing.agent"]).await;
    let agent = Who {
        id: owner.id,
        personal: owner.personal,
        token: agent_token,
    };

    let (p, _, i) = tree(&app, &owner, space).await;
    let iid = id(&i);
    let read = |who: &Who| {
        let path = format!("/items/{iid}");
        let who = who.clone();
        let app = &app;
        async move { get(app, &path, &who).await.status.as_u16() }
    };
    let write = |who: &Who| {
        let who = who.clone();
        let app = &app;
        let place = p["id"].clone();
        async move {
            post(
                app,
                "/containers",
                &who,
                json!({"place_id": place, "name": "x"}),
            )
            .await
            .status
            .as_u16()
        }
    };
    for (who, can_read, can_write, label) in [
        (&boss, 200, 201, "admin"),
        (&owner, 200, 201, "owner"),
        (&editor, 200, 201, "editor (Kid)"),
        (&viewer, 200, 403, "viewer"),
        (&sitter, 200, 403, "House-sitter editor"),
        (&outsider, 404, 404, "non-member"),
        (&bare, 403, 403, "no inventory permission"),
        (&agent, 403, 403, "agent token"),
    ] {
        assert_eq!(read(who).await, can_read, "{label} read");
        assert_eq!(write(who).await, can_write, "{label} write");
    }
    // A personal space is invisible to others, even through search and lists.
    let mine = place(&app, &owner, owner.personal, "Privé").await;
    let r = get(&app, &format!("/places/{}", id(&mine)), &editor).await;
    expect(&r, 404);
    let r = expect(&get(&app, "/search?q=prive", &editor).await, 200);
    assert!(r["locations"].as_array().unwrap().is_empty());
    let r = post(
        &app,
        "/places",
        &editor,
        json!({"space_id": owner.personal, "name": "x"}),
    )
    .await;
    assert!(r.status == 403 || r.status == 404, "{}", r.text());
}

#[tokio::test]
async fn the_manifest_lists_the_module() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let r = app.get_as("/api/v1/me", &ann.token).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let text = r.text();
    assert!(text.contains("\"inventory\""), "{text}");
}

#[tokio::test]
async fn every_route_has_an_operation_id() {
    let app = app().await;
    let r = app.get("/api/openapi.json").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let doc = r.value();
    let mut count = 0;
    for (path, item) in doc["paths"].as_object().unwrap() {
        if !path.starts_with("/api/v1/inventory") {
            continue;
        }
        for (method, op) in item.as_object().unwrap() {
            let op_id = op["operationId"].as_str().unwrap_or_default();
            assert!(
                op_id.starts_with("inventory_"),
                "{method} {path}: {op_id:?}"
            );
            count += 1;
        }
    }
    assert_eq!(count, 43);
}

/// Photo files stored before migration 1401 named no owner kind; migration
/// 3001 gives them `inventory.item` (picture and thumbnail), so the `/files`
/// checks cover them too.
#[tokio::test]
async fn photo_files_from_before_the_owner_kind_get_it() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, _, i) = tree(&app, &ann, ann.personal).await;
    let r = upload(
        &app,
        Method::POST,
        &format!("/items/{}/photos", id(&i)),
        &ann.token,
        samples::png(40, 30),
        "image/png",
    )
    .await;
    let photo = expect(&r, 201);
    let mut superuser = app.db.superuser_connection().await;
    for sql in [
        "ALTER TABLE core.files DISABLE TRIGGER files_keep_owner",
        "UPDATE core.files SET owner_kind = NULL",
        "ALTER TABLE core.files ENABLE TRIGGER files_keep_owner",
    ] {
        sqlx::raw_sql(sql).execute(&mut superuser).await.unwrap();
    }
    let mut owner = app.db.owner_connection().await;
    sqlx::raw_sql(include_str!("../migrations/3001_inventory_photo_owner.sql"))
        .execute(&mut owner)
        .await
        .unwrap();
    let kinds: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT f.owner_kind FROM inventory.item_photos p \
           JOIN core.files f ON f.id IN (p.file_id, p.thumb_file_id) \
          WHERE p.id = $1",
    )
    .bind(Uuid::parse_str(photo["id"].as_str().unwrap()).unwrap())
    .fetch_all(app.db.superuser())
    .await
    .unwrap();
    assert!(!kinds.is_empty());
    assert!(
        kinds.iter().all(|k| k.as_deref() == Some("inventory.item")),
        "{kinds:?}"
    );
    let left: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_policies WHERE policyname LIKE '%backfill%'")
            .fetch_one(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(left, 0);
}
