//! `Idempotency-Key` on item and photo creates: the same request again
//! answers as the first time and makes nothing; anything else under the key
//! is refused (docs/contracts/inventory.md, "Idempotency-Key").

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use axum::body::Body;
use common::*;
use http::{HeaderValue, Method, Request, StatusCode, header};
use serde_json::{Value, json};
use thuis_inventory::request_keys;
use thuis_kernel::SpaceRole;
use thuis_kernel::acting::SYSTEM_USER_ID;
use thuis_testkit::areas::platform::samples;
use thuis_testkit::{TestApp, TestResponse};
use uuid::Uuid;

/// `POST /items` with an optional key.
async fn create_item(app: &TestApp, who: &Who, key: Option<&str>, body: Value) -> TestResponse {
    let mut request = Request::post(format!("{API}/items"))
        .header(header::AUTHORIZATION, format!("Bearer {}", who.token))
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(key) = key {
        // Any bytes, so a bad key reaches the server.
        request = request.header(
            "Idempotency-Key",
            HeaderValue::from_bytes(key.as_bytes()).unwrap(),
        );
    }
    app.request(
        request
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap(),
    )
    .await
}

/// `POST /items/{item}/photos` with an optional key and file name.
async fn add_photo(
    app: &TestApp,
    who: &Who,
    item: Uuid,
    key: Option<&str>,
    name: Option<&str>,
    body: Body,
) -> TestResponse {
    let mut request = Request::post(format!("{API}/items/{item}/photos"))
        .header(header::AUTHORIZATION, format!("Bearer {}", who.token))
        .header(header::CONTENT_TYPE, "image/png");
    if let Some(key) = key {
        request = request.header("Idempotency-Key", key);
    }
    if let Some(name) = name {
        request = request.header("X-File-Name", name);
    }
    app.request(request.body(body).unwrap()).await
}

fn png(width: u32) -> Body {
    Body::from(samples::png(width, 30))
}

/// The body exactly as sent, and the headers a replay must repeat.
fn answer(r: &TestResponse) -> (StatusCode, Vec<u8>, Option<String>, Option<String>) {
    let header = |name: &str| r.headers.get(name).map(|v| v.to_str().unwrap().to_owned());
    (
        r.status,
        r.body.to_vec(),
        header("etag"),
        header("content-type"),
    )
}

fn replayed(r: &TestResponse) -> bool {
    r.headers
        .get("idempotent-replayed")
        .is_some_and(|v| v == "true")
}

#[track_caller]
fn refused(r: &TestResponse, status: u16, reason: &str) -> Value {
    let problem = expect(r, status);
    assert_eq!(problem["reason"], reason, "{problem}");
    problem
}

async fn count(app: &TestApp, sql: &str, id: Uuid) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .bind(id)
        .fetch_one(app.db.superuser())
        .await
        .unwrap()
}

async fn items_named(app: &TestApp, name: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM inventory.items WHERE name = $1")
        .bind(name)
        .fetch_one(app.db.superuser())
        .await
        .unwrap()
}

async fn keys(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM inventory.request_keys")
        .fetch_one(app.db.superuser())
        .await
        .unwrap()
}

#[tokio::test]
async fn the_same_item_create_again_answers_as_the_first_time() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let bob = person(&app, "Bob", "Partner").await;
    let (_, c, _) = tree(&app, &ann, ann.personal).await;
    let request = json!({
        "container_id": id(&c),
        "name": "  Hamer ",
        "quantity": 2,
        "tags": ["werk", "Werk", "gereedschap"],
    });

    let first = create_item(&app, &ann, Some("draft-1"), request.clone()).await;
    let made = expect(&first, 201);
    assert!(!replayed(&first));
    assert_eq!(made["name"], "Hamer");
    assert_eq!(
        first.headers.get("etag").unwrap(),
        &format!("\"{}\"", version(&made))
    );

    // Lost answer, sent again: the first answer, byte for byte, and nothing new.
    let again = create_item(&app, &ann, Some("draft-1"), request.clone()).await;
    assert!(replayed(&again));
    assert_eq!(answer(&again), answer(&first));
    assert_eq!(items_named(&app, "Hamer").await, 1);
    let item = id(&made);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM core.audit_log WHERE entity_id = $1",
            item
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM core.events WHERE entity_id = $1",
            item
        )
        .await,
        1
    );
    // The same request once checked is the same: other spacing in the
    // name, a tag twice in another case.
    let same = create_item(
        &app,
        &ann,
        Some("draft-1"),
        json!({"container_id": id(&c), "name": "Hamer", "quantity": 2,
               "tags": ["werk", "gereedschap"]}),
    )
    .await;
    assert!(replayed(&same));
    assert_eq!(answer(&same), answer(&first));

    // Another request under the key: refused, nothing made.
    let other = create_item(
        &app,
        &ann,
        Some("draft-1"),
        json!({"container_id": id(&c), "name": "Hamer", "quantity": 3}),
    )
    .await;
    let problem = refused(&other, 422, "inventory.key_reused");
    assert_eq!(problem["params"]["field"], "Idempotency-Key");
    assert_eq!(items_named(&app, "Hamer").await, 1);

    // Keys are per person: Bob's draft-1 is his own.
    let (_, bc, _) = tree(&app, &bob, bob.personal).await;
    let his = create_item(
        &app,
        &bob,
        Some("draft-1"),
        json!({"container_id": id(&bc), "name": "Hamer", "quantity": 2,
               "tags": ["werk", "gereedschap"]}),
    )
    .await;
    assert!(!replayed(&his));
    assert_ne!(id(&expect(&his, 201)), item);
    assert_eq!(items_named(&app, "Hamer").await, 2);

    // Without a key, as before: a new item each time, no key kept.
    let before = keys(&app).await;
    for _ in 0..2 {
        let r = create_item(&app, &ann, None, request.clone()).await;
        expect(&r, 201);
        assert!(!replayed(&r));
    }
    assert_eq!(items_named(&app, "Hamer").await, 4);
    assert_eq!(keys(&app).await, before);

    // A refused request leaves the key free.
    let bad = create_item(
        &app,
        &ann,
        Some("draft-2"),
        json!({"container_id": id(&c), "name": "Zaag", "quantity": -1}),
    )
    .await;
    expect(&bad, 422);
    let good = create_item(
        &app,
        &ann,
        Some("draft-2"),
        json!({"container_id": id(&c), "name": "Zaag"}),
    )
    .await;
    expect(&good, 201);
    assert!(!replayed(&good));
}

#[tokio::test]
async fn a_key_is_checked_before_anything_else() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let bare = person(&app, "Bare", "").await;
    let (_, c, _) = tree(&app, &ann, ann.personal).await;
    let body = json!({"container_id": id(&c), "name": "Hamer"});

    for key in ["", "   ", "with space", "é", &"x".repeat(201)] {
        let r = create_item(&app, &ann, Some(key), body.clone()).await;
        let problem = refused(&r, 422, "inventory.key_invalid");
        assert_eq!(problem["params"]["field"], "Idempotency-Key");
    }
    // 200 visible ASCII characters is fine.
    let long = "~".repeat(200);
    expect(
        &create_item(&app, &ann, Some(&long), body.clone()).await,
        201,
    );
    // Without inventory.write the key does not help.
    let r = create_item(&app, &bare, Some("k"), body.clone()).await;
    expect(&r, 403);
    assert_eq!(items_named(&app, "Hamer").await, 1);
}

#[tokio::test]
async fn a_replay_after_the_item_changed_or_went_says_what_was_made() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let bob = person(&app, "Bob", "Partner").await;
    let home = shared(
        &app,
        "Home",
        &[(&ann, SpaceRole::Editor), (&bob, SpaceRole::Editor)],
    )
    .await;
    let (_, c, _) = tree(&app, &ann, home).await;
    let request = json!({"container_id": id(&c), "name": "Ladder"});
    let first = create_item(&app, &ann, Some("ladder"), request.clone()).await;
    let made = expect(&first, 201);

    // Renamed since: the replay is the first answer; GET says what it is now.
    let renamed = patch(
        &app,
        &format!("/items/{}", id(&made)),
        &ann,
        1,
        json!({"name": "Trap"}),
    )
    .await;
    let renamed = expect(&renamed, 200);
    let again = create_item(&app, &ann, Some("ladder"), request.clone()).await;
    assert!(replayed(&again));
    assert_eq!(answer(&again), answer(&first));

    // Deleted since: still the first answer, and no new item.
    expect(
        &delete(
            &app,
            &format!("/items/{}", id(&made)),
            &ann,
            version(&renamed),
        )
        .await,
        204,
    );
    let again = create_item(&app, &ann, Some("ladder"), request.clone()).await;
    assert!(replayed(&again));
    assert_eq!(answer(&again), answer(&first));
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM inventory.items WHERE container_id = $1",
            id(&c)
        )
        .await,
        2,
        "the tree's drill and the ladder"
    );

    // Moved to a space Ann cannot see: 409, the key cannot tell her more.
    let second = expect(
        &create_item(
            &app,
            &ann,
            Some("box"),
            json!({"container_id": id(&c), "name": "Box"}),
        )
        .await,
        201,
    );
    let (_, bc, _) = tree(&app, &bob, bob.personal).await;
    let moved = call(
        &app,
        Method::POST,
        &format!("/items/{}/move", id(&second)),
        Some(&bob.token),
        Some(1),
        Some(json!({"container_id": id(&bc)})),
    )
    .await;
    expect(&moved, 200);
    let r = create_item(
        &app,
        &ann,
        Some("box"),
        json!({"container_id": id(&c), "name": "Box"}),
    )
    .await;
    refused(&r, 409, "inventory.key_reused");
    // A different request under that key is still 422.
    let r = create_item(
        &app,
        &ann,
        Some("box"),
        json!({"container_id": id(&c), "name": "Bak"}),
    )
    .await;
    refused(&r, 422, "inventory.key_reused");

    // Ann leaves Home: the key's row is out of sight, so the request is
    // checked as new (and refused there); another under the key is 409.
    app.db
        .add_member(
            home,
            ann.id,
            SpaceRole::Editor,
            Some(chrono::Utc::now() - chrono::Duration::days(1)),
        )
        .await;
    let r = create_item(&app, &ann, Some("ladder"), request.clone()).await;
    expect(&r, 404);
    let (_, mine, _) = tree(&app, &ann, ann.personal).await;
    let r = create_item(
        &app,
        &ann,
        Some("ladder"),
        json!({"container_id": id(&mine), "name": "Ladder"}),
    )
    .await;
    refused(&r, 409, "inventory.key_reused");
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM inventory.items WHERE container_id = $1",
            id(&mine)
        )
        .await,
        1,
        "only the tree's drill"
    );
}

#[tokio::test]
async fn the_same_key_at_once_makes_one_item() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, c, _) = tree(&app, &ann, ann.personal).await;
    let request = json!({"container_id": id(&c), "name": "Tang", "tags": ["werk"]});
    let (a, b, d) = tokio::join!(
        create_item(&app, &ann, Some("burst"), request.clone()),
        create_item(&app, &ann, Some("burst"), request.clone()),
        create_item(&app, &ann, Some("burst"), request.clone()),
    );
    let answers = [&a, &b, &d];
    for r in answers {
        expect(r, 201);
    }
    assert_eq!(answers.iter().filter(|r| !replayed(r)).count(), 1);
    assert!(answers.iter().all(|r| answer(r) == answer(&a)));
    assert_eq!(items_named(&app, "Tang").await, 1);

    // At once with another request under one key: one is made, the other
    // refused.
    let (x, y) = tokio::join!(
        create_item(
            &app,
            &ann,
            Some("race"),
            json!({"container_id": id(&c), "name": "Vijl"})
        ),
        create_item(
            &app,
            &ann,
            Some("race"),
            json!({"container_id": id(&c), "name": "Rasp"})
        ),
    );
    let mut statuses = [x.status.as_u16(), y.status.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 422], "{} / {}", x.text(), y.text());
    assert_eq!(
        items_named(&app, "Vijl").await + items_named(&app, "Rasp").await,
        1
    );
}

#[tokio::test]
async fn the_same_photo_again_answers_as_the_first_time() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, c, i) = tree(&app, &ann, ann.personal).await;
    let item = id(&i);

    let first = add_photo(&app, &ann, item, Some("p1"), Some("voor.png"), png(40)).await;
    let photo = expect(&first, 201);
    assert!(!replayed(&first));
    let again = add_photo(&app, &ann, item, Some("p1"), Some("voor.png"), png(40)).await;
    assert!(replayed(&again));
    assert_eq!(answer(&again), answer(&first));
    let photos = expect(
        &get(&app, &format!("/items/{item}/photos"), &ann).await,
        200,
    );
    assert_eq!(photos["photos"].as_array().unwrap().len(), 1);
    assert_eq!(
        count(
            &app,
            "SELECT count(*) FROM core.audit_log WHERE entity_id = $1",
            id(&photo)
        )
        .await,
        1
    );

    // Other bytes, another name, another item, or the key of an item
    // create: refused, nothing added.
    let r = add_photo(&app, &ann, item, Some("p1"), Some("voor.png"), png(41)).await;
    refused(&r, 422, "inventory.key_reused");
    let r = add_photo(&app, &ann, item, Some("p1"), Some("achter.png"), png(40)).await;
    refused(&r, 422, "inventory.key_reused");
    let r = add_photo(&app, &ann, item, Some("p1"), None, png(40)).await;
    refused(&r, 422, "inventory.key_reused");
    let other = item_in(&app, &ann, id(&c), "Schroevendraaier").await;
    let r = add_photo(&app, &ann, other, Some("p1"), Some("voor.png"), png(40)).await;
    refused(&r, 422, "inventory.key_reused");
    let made = expect(
        &create_item(
            &app,
            &ann,
            Some("item-key"),
            json!({"container_id": id(&c), "name": "Nijptang"}),
        )
        .await,
        201,
    );
    let r = add_photo(&app, &ann, item, Some("item-key"), None, png(40)).await;
    refused(&r, 422, "inventory.key_reused");
    let r = create_item(
        &app,
        &ann,
        Some("p1"),
        json!({"container_id": id(&c), "name": "x"}),
    )
    .await;
    refused(&r, 422, "inventory.key_reused");
    let photos = expect(
        &get(&app, &format!("/items/{item}/photos"), &ann).await,
        200,
    );
    assert_eq!(photos["photos"].as_array().unwrap().len(), 1);
    assert!(id(&made) != item);

    // Without a key, as before.
    let r = add_photo(&app, &ann, item, None, Some("voor.png"), png(40)).await;
    expect(&r, 201);
    assert!(!replayed(&r));

    // The photo deleted since, and then its item: still the first answer.
    let current = expect(
        &get(&app, &format!("/photos/{}", id(&photo)), &ann).await,
        200,
    );
    expect(
        &delete(
            &app,
            &format!("/photos/{}", id(&photo)),
            &ann,
            version(&current),
        )
        .await,
        204,
    );
    let current = expect(&get(&app, &format!("/items/{item}"), &ann).await, 200);
    expect(
        &delete(&app, &format!("/items/{item}"), &ann, version(&current)).await,
        204,
    );
    let again = add_photo(&app, &ann, item, Some("p1"), Some("voor.png"), png(40)).await;
    assert!(replayed(&again), "{}", again.text());
    assert_eq!(answer(&again), answer(&first));
    // A new key on the deleted item: as without one, 404.
    let r = add_photo(&app, &ann, item, Some("p2"), None, png(40)).await;
    expect(&r, 404);
}

async fn item_in(app: &TestApp, who: &Who, container: Uuid, name: &str) -> Uuid {
    id(&item(app, who, container, name, &[]).await)
}

#[tokio::test]
async fn a_photo_whose_bytes_never_arrived_leaves_the_key_free() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, _, i) = tree(&app, &ann, ann.personal).await;
    let item = id(&i);
    let bytes = samples::png(40, 30);

    // The connection drops halfway: nothing stored, the key not taken.
    let (half, _) = bytes.split_at(bytes.len() / 2);
    let cut = Body::from_stream(futures_util::stream::iter(vec![
        Ok::<_, std::io::Error>(half.to_vec()),
        Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "gone",
        )),
    ]));
    let r = add_photo(&app, &ann, item, Some("p1"), None, cut).await;
    expect(&r, 422);
    assert_eq!(keys(&app).await, 0);
    // An empty body and a refused file: the same.
    let r = add_photo(&app, &ann, item, Some("p1"), None, Body::empty()).await;
    expect(&r, 422);
    let r = add_photo(
        &app,
        &ann,
        item,
        Some("p1"),
        None,
        Body::from(samples::zip()),
    )
    .await;
    assert!(r.status == 415 || r.status == 422, "{}", r.text());
    assert_eq!(keys(&app).await, 0);

    // Sent again whole, with the same key: added once.
    let whole = add_photo(
        &app,
        &ann,
        item,
        Some("p1"),
        None,
        Body::from(bytes.clone()),
    )
    .await;
    let photo = expect(&whole, 201);
    assert!(!replayed(&whole));
    let again = add_photo(&app, &ann, item, Some("p1"), None, Body::from(bytes)).await;
    assert!(replayed(&again));
    assert_eq!(answer(&again), answer(&whole));
    // A replay that is cut off is refused as an upload; the key stays.
    let cut = Body::from_stream(futures_util::stream::iter(vec![Err::<Vec<u8>, _>(
        std::io::Error::new(std::io::ErrorKind::ConnectionReset, "gone"),
    )]));
    let r = add_photo(&app, &ann, item, Some("p1"), None, cut).await;
    expect(&r, 422);
    assert_eq!(keys(&app).await, 1);
    let photos = expect(
        &get(&app, &format!("/items/{item}/photos"), &ann).await,
        200,
    );
    assert_eq!(photos["photos"].as_array().unwrap().len(), 1);
    assert_eq!(photos["photos"][0]["id"], photo["id"]);
}

#[tokio::test]
async fn the_same_photo_at_once_adds_one() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, _, i) = tree(&app, &ann, ann.personal).await;
    let item = id(&i);
    let (a, b) = tokio::join!(
        add_photo(&app, &ann, item, Some("burst"), None, png(40)),
        add_photo(&app, &ann, item, Some("burst"), None, png(40)),
    );
    expect(&a, 201);
    expect(&b, 201);
    assert_eq!(answer(&a), answer(&b));
    assert_eq!(usize::from(replayed(&a)) + usize::from(replayed(&b)), 1);
    let photos = expect(
        &get(&app, &format!("/items/{item}/photos"), &ann).await,
        200,
    );
    assert_eq!(photos["photos"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn keys_count_for_thirty_days_and_then_go() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, c, _) = tree(&app, &ann, ann.personal).await;
    let request = json!({"container_id": id(&c), "name": "Boor"});
    let first = expect(
        &create_item(&app, &ann, Some("old"), request.clone()).await,
        201,
    );
    expect(
        &create_item(
            &app,
            &ann,
            Some("new"),
            json!({"container_id": id(&c), "name": "Bit"}),
        )
        .await,
        201,
    );
    let age = |key: &'static str, days: i32| {
        let app = &app;
        async move {
            sqlx::query(
                "UPDATE inventory.request_keys \
                 SET created_at = now() - make_interval(days => $2) \
                 WHERE idempotency_key = $1",
            )
            .bind(key)
            .bind(days)
            .execute(app.db.superuser())
            .await
            .unwrap();
        }
    };

    // 29 days on: still the first answer.
    age("old", 29).await;
    let r = create_item(&app, &ann, Some("old"), request.clone()).await;
    assert!(replayed(&r));
    // 30 days on: the key counts no more; the same request makes a new item
    // and takes the key again.
    age("old", 30).await;
    let r = create_item(&app, &ann, Some("old"), request.clone()).await;
    let second = expect(&r, 201);
    assert!(!replayed(&r));
    assert_ne!(second["id"], first["id"]);
    assert_eq!(items_named(&app, "Boor").await, 2);
    let r = create_item(&app, &ann, Some("old"), request.clone()).await;
    assert!(replayed(&r));
    assert_eq!(id(&expect(&r, 201)), id(&second));
    // Expired, another request: no longer refused either.
    age("old", 31).await;
    let r = create_item(
        &app,
        &ann,
        Some("old"),
        json!({"container_id": id(&c), "name": "Beitel"}),
    )
    .await;
    expect(&r, 201);
    assert!(!replayed(&r));

    // The daily job deletes what no longer counts, as the system.
    age("old", 45).await;
    assert_eq!(keys(&app).await, 2);
    let removed = request_keys::prune_expired(&app.db.scoped(SYSTEM_USER_ID, true))
        .await
        .unwrap();
    assert_eq!(removed, 1);
    let left: Vec<String> =
        sqlx::query_scalar("SELECT idempotency_key FROM inventory.request_keys")
            .fetch_all(app.db.superuser())
            .await
            .unwrap();
    assert_eq!(left, ["new"]);
    assert_eq!(request_keys::PRUNE_JOB, "inventory.prune_request_keys");
}

#[tokio::test]
async fn request_keys_are_kept_by_space() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let bob = person(&app, "Bob", "Partner").await;
    let (_, c, _) = tree(&app, &ann, ann.personal).await;
    expect(
        &create_item(
            &app,
            &ann,
            Some("k"),
            json!({"container_id": id(&c), "name": "Boor"}),
        )
        .await,
        201,
    );

    let visible = |who: Uuid| {
        let db = app.db.scoped(who, false);
        async move {
            let mut tx = db.begin().await.unwrap();
            let n: i64 = sqlx::query_scalar("SELECT count(*) FROM inventory.request_keys")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
            n
        }
    };
    assert_eq!(visible(ann.id).await, 1);
    assert_eq!(visible(bob.id).await, 0);

    // Bob cannot plant a key in Ann's space, nor change or remove hers.
    let db = app.db.scoped(bob.id, false);
    let mut tx = db.begin().await.unwrap();
    let err = sqlx::query(
        "INSERT INTO inventory.request_keys (space_id, idempotency_key, operation, request_sha256) \
         VALUES ($1, 'k', 'item_create', $2)",
    )
    .bind(ann.personal)
    .bind(vec![0_u8; 32])
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(err.to_string().contains("row-level security"), "{err}");
    tx.rollback().await.unwrap();
    let mut tx = db.begin().await.unwrap();
    let changed = sqlx::query("DELETE FROM inventory.request_keys")
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 0);
    tx.rollback().await.unwrap();

    // A key is stamped with whoever sends it, whatever the SQL says.
    let mut tx = db.begin().await.unwrap();
    let by: Uuid = sqlx::query_scalar(
        "INSERT INTO inventory.request_keys \
                (space_id, idempotency_key, operation, request_sha256, created_by) \
         VALUES ($1, 'k', 'item_create', $2, $3) RETURNING created_by",
    )
    .bind(bob.personal)
    .bind(vec![0_u8; 32])
    .bind(ann.id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(by, bob.id);
    tx.rollback().await.unwrap();
}
