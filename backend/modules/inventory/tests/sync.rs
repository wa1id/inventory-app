//! The read-cache sync: paging, increments, concurrency, tombstones,
//! gaining and losing spaces, departures and resets.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Duration, Utc};
use common::*;
use http::Method;
use serde_json::{Value, json};
use thuis_inventory::sync::{Cursor, decode_cursor, encode_cursor};
use thuis_kernel::SpaceRole;
use thuis_testkit::TestApp;
use uuid::Uuid;

const TABLES: [&str; 8] = [
    "places",
    "containers",
    "tags",
    "items",
    "item_tags",
    "photos",
    "qr_bindings",
    "departures",
];

/// One whole sync: every page. Returns the pages and the final cursor.
async fn pull(app: &TestApp, who: &Who, cursor: Option<&str>, limit: u32) -> (Vec<Value>, String) {
    let mut path = format!("/sync?limit={limit}");
    if let Some(c) = cursor {
        path.push_str(&format!("&cursor={c}"));
    }
    let mut pages = Vec::new();
    loop {
        let page = expect(&get(app, &path, who).await, 200);
        let next = page["next_page"].as_str().map(str::to_owned);
        let cursor = page["cursor"].as_str().map(str::to_owned);
        pages.push(page);
        match (next, cursor) {
            (Some(next), None) => path = format!("/sync?page={next}"),
            (None, Some(cursor)) => return (pages, cursor),
            other => panic!("a page has next_page or cursor: {other:?}"),
        }
    }
}

/// Rows per table: id (or item/tag pair) -> how often sent.
fn rows(pages: &[Value]) -> BTreeMap<&'static str, BTreeMap<String, usize>> {
    let mut out: BTreeMap<&'static str, BTreeMap<String, usize>> = BTreeMap::new();
    for page in pages {
        for table in TABLES {
            for row in page[table].as_array().unwrap() {
                let key = match row["id"].as_str() {
                    Some(id) => id.to_owned(),
                    None => format!("{}/{}", row["item_id"], row["tag_id"]),
                };
                *out.entry(table).or_default().entry(key).or_default() += 1;
            }
        }
    }
    out
}

fn ids(pages: &[Value], table: &str) -> BTreeSet<String> {
    pages
        .iter()
        .flat_map(|p| p[table].as_array().unwrap().clone())
        .filter_map(|r| r["id"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_full_sync_paged_by_three_sends_every_row_once() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    for space in [ann.personal, home] {
        let (_, c, _) = tree(&app, &ann, space).await;
        item(&app, &ann, id(&c), "Hamer", &["werk", "zwaar"]).await;
        call(
            &app,
            Method::POST,
            &format!("/containers/{}/qr", id(&c)),
            Some(&ann.token),
            None,
            None,
        )
        .await;
    }
    let (pages, cursor) = pull(&app, &ann, None, 3).await;
    assert!(pages.len() > 4, "paged: {}", pages.len());
    for page in &pages {
        let n: usize = TABLES
            .iter()
            .map(|t| page[*t].as_array().unwrap().len())
            .sum();
        assert!(n <= 3, "a page holds at most limit rows: {n}");
    }
    assert!(!pages[0]["reset"].as_bool().unwrap());
    let seen = rows(&pages);
    for (table, counts) in &seen {
        assert!(
            counts.values().all(|n| *n == 1),
            "{table} sent twice: {counts:?}"
        );
    }
    // 2 places + nothing else in places (no drop zone yet), 2 containers,
    // 4 items, 2 tags x 2 spaces, 6 links, 2 labels.
    assert_eq!(seen["places"].len(), 2);
    assert_eq!(seen["containers"].len(), 2);
    assert_eq!(seen["items"].len(), 4);
    assert_eq!(seen["tags"].len(), 4);
    assert_eq!(seen["item_tags"].len(), 6);
    assert_eq!(seen["qr_bindings"].len(), 2);
    let c = decode_cursor(&cursor).unwrap();
    assert_eq!(c.s.len(), 2);

    // Nothing changed: nothing new, same spaces, and soon an empty sync.
    // The cursor is the cluster-wide snapshot xmin, so while another
    // transaction (another test's, in another database) was running when
    // the first page started, rows already sent may come once more:
    // duplicates, allowed by design. Never a row the first sync missed.
    let mut cursor = cursor;
    let mut empty = false;
    for _ in 0..20 {
        let (pages, next) = pull(&app, &ann, Some(&cursor), 3).await;
        for (table, again) in rows(&pages) {
            for id in again.keys() {
                assert!(
                    seen.get(table).is_some_and(|s| s.contains_key(id)),
                    "{table} {id} is new"
                );
            }
        }
        assert_eq!(decode_cursor(&next).unwrap().s.len(), 2);
        if pages.len() == 1 && rows(&pages).values().all(BTreeMap::is_empty) {
            empty = true;
            break;
        }
        cursor = next;
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(empty, "an unchanged inventory syncs empty");
}

#[tokio::test]
async fn an_incremental_sync_sends_changes_and_tombstones() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (p, _, i) = tree(&app, &ann, ann.personal).await;
    let (_, cursor) = pull(&app, &ann, None, 500).await;

    let r = patch(
        &app,
        &format!("/items/{}", id(&i)),
        &ann,
        1,
        json!({"name": "Klopboor"}),
    )
    .await;
    expect(&r, 200);
    let other = place(&app, &ann, ann.personal, "Zolder").await;
    expect(
        &delete(&app, &format!("/places/{}", id(&p)), &ann, 1).await,
        204,
    );

    let (pages, _) = pull(&app, &ann, Some(&cursor), 500).await;
    let items = ids(&pages, "items");
    assert!(items.contains(i["id"].as_str().unwrap()));
    let places = ids(&pages, "places");
    assert!(places.contains(other["id"].as_str().unwrap()));
    assert!(places.contains(p["id"].as_str().unwrap()), "the tombstone");
    let tomb = pages[0]["places"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == p["id"])
        .unwrap();
    assert!(tomb["deleted_at"].is_string());
}

/// A transaction that started before the first page and commits after the
/// last is delivered by the next sync.
#[tokio::test]
async fn a_slow_transaction_is_not_lost() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, c, _) = tree(&app, &ann, ann.personal).await;

    // Connection 1: writes, does not commit yet.
    let scoped = app.db.scoped(ann.id, false);
    let mut slow = scoped.begin().await.unwrap();
    let late: Uuid = sqlx::query_scalar(
        "INSERT INTO inventory.items (space_id, container_id, name, search_doc) \
         VALUES ($1, $2, 'Laat', 'laat') RETURNING id",
    )
    .bind(ann.personal)
    .bind(id(&c))
    .fetch_one(&mut *slow)
    .await
    .unwrap();

    // Connection 2 (the API): a whole sync, paged.
    let (pages, cursor) = pull(&app, &ann, None, 2).await;
    assert!(!ids(&pages, "items").contains(&late.to_string()));
    slow.commit().await.unwrap();

    let (pages, _) = pull(&app, &ann, Some(&cursor), 2).await;
    assert!(
        ids(&pages, "items").contains(&late.to_string()),
        "{pages:?}"
    );
}

#[tokio::test]
async fn a_row_changed_between_pages_is_delivered() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let p = place(&app, &ann, ann.personal, "Garage").await;
    let c = container(&app, &ann, id(&p), "Doos").await;
    let mut made = Vec::new();
    for n in 0..6 {
        made.push(item(&app, &ann, id(&c), &format!("Ding {n}"), &[]).await);
    }
    // First page: places and containers and a few items.
    let first = expect(&get(&app, "/sync?limit=3", &ann).await, 200);
    let next = first["next_page"].as_str().unwrap().to_owned();
    // Change the item with the largest id (still ahead) and the smallest.
    made.sort_by_key(|i| i["id"].as_str().unwrap().to_owned());
    for target in [&made[0], &made[5]] {
        let r = patch(
            &app,
            &format!("/items/{}", id(target)),
            &ann,
            1,
            json!({"name": "Veranderd"}),
        )
        .await;
        expect(&r, 200);
    }
    let mut pages = vec![first];
    let mut path = format!("/sync?page={next}");
    let cursor = loop {
        let page = expect(&get(&app, &path, &ann).await, 200);
        let n = page["next_page"].as_str().map(str::to_owned);
        let c = page["cursor"].as_str().map(str::to_owned);
        pages.push(page);
        match (n, c) {
            (Some(n), _) => path = format!("/sync?page={n}"),
            (None, Some(c)) => break c,
            _ => panic!("no next page and no cursor"),
        }
    };
    let all: Vec<Value> = pages
        .iter()
        .flat_map(|p| p["items"].as_array().unwrap().clone())
        .collect();
    assert_eq!(ids(&pages, "items").len(), 6, "every item once at least");
    let last = all.iter().rev().find(|r| r["id"] == made[5]["id"]).unwrap();
    assert_eq!(
        last["name"], "Veranderd",
        "the row still ahead came in its new version"
    );
    let (pages, _) = pull(&app, &ann, Some(&cursor), 500).await;
    let again = pages[0]["items"].as_array().unwrap();
    assert!(
        again
            .iter()
            .any(|r| r["id"] == made[0]["id"] && r["name"] == "Veranderd"),
        "the row already sent comes next sync"
    );
}

#[tokio::test]
async fn gaining_and_losing_a_space() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let bob = person(&app, "Bob", "Partner").await;
    let home = shared(&app, "Home", &[(&bob, SpaceRole::Owner)]).await;
    let (hp, _, _) = tree(&app, &bob, home).await;
    let (_, cursor) = pull(&app, &ann, None, 500).await;

    // Gained: its old rows come.
    app.db
        .add_member(home, ann.id, SpaceRole::Viewer, None)
        .await;
    let (pages, cursor) = pull(&app, &ann, Some(&cursor), 500).await;
    assert!(ids(&pages, "places").contains(hp["id"].as_str().unwrap()));
    assert!(pages[0]["dropped_space_ids"].as_array().unwrap().is_empty());

    // Lost: reported as dropped.
    sqlx::query("DELETE FROM core.space_members WHERE space_id = $1 AND user_id = $2")
        .bind(home)
        .bind(ann.id)
        .execute(app.db.superuser())
        .await
        .unwrap();
    let (pages, cursor) = pull(&app, &ann, Some(&cursor), 500).await;
    assert_eq!(pages[0]["dropped_space_ids"], json!([home]));
    assert!(ids(&pages, "places").is_empty());
    let c = decode_cursor(&cursor).unwrap();
    assert!(!c.s.contains(&home));
}

/// A space lost and regained while a sync is paging: the rows skipped
/// while it was out of reach must still arrive. The page that notices the
/// loss drops the space, the final cursor leaves it out, and the next sync
/// sends it whole.
#[tokio::test]
async fn a_space_lost_and_regained_mid_sync_is_sent_whole_next_time() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let bob = person(&app, "Bob", "Partner").await;
    let home = shared(&app, "Home", &[(&bob, SpaceRole::Owner)]).await;
    let (hp, hc, hi) = tree(&app, &bob, home).await;
    app.db
        .add_member(home, ann.id, SpaceRole::Viewer, None)
        .await;
    let remove = || async {
        sqlx::query("DELETE FROM core.space_members WHERE space_id = $1 AND user_id = $2")
            .bind(home)
            .bind(ann.id)
            .execute(app.db.superuser())
            .await
            .unwrap();
    };

    // Page 1 (one row: the place), then Home goes away and comes back
    // while the next pages are fetched.
    let first = expect(&get(&app, "/sync?limit=1", &ann).await, 200);
    assert_eq!(
        ids(std::slice::from_ref(&first), "places"),
        BTreeSet::from([id(&hp).to_string()])
    );
    let mut next = first["next_page"].as_str().unwrap().to_owned();
    remove().await;
    let during = expect(&get(&app, &format!("/sync?page={next}"), &ann).await, 200);
    assert_eq!(during["dropped_space_ids"], json!([home]));
    app.db
        .add_member(home, ann.id, SpaceRole::Viewer, None)
        .await;
    let mut page = during;
    let cursor = loop {
        if let Some(cursor) = page["cursor"].as_str() {
            break cursor.to_owned();
        }
        next = page["next_page"].as_str().unwrap().to_owned();
        page = expect(&get(&app, &format!("/sync?page={next}"), &ann).await, 200);
    };
    let c = decode_cursor(&cursor).unwrap();
    assert!(!c.s.contains(&home), "the cursor does not claim Home");

    // The next sync sends Home whole, the rows skipped above included.
    let (pages, cursor) = pull(&app, &ann, Some(&cursor), 500).await;
    assert!(ids(&pages, "places").contains(&id(&hp).to_string()));
    assert!(ids(&pages, "containers").contains(&id(&hc).to_string()));
    assert!(ids(&pages, "items").contains(&id(&hi).to_string()));
    assert!(decode_cursor(&cursor).unwrap().s.contains(&home));
}

/// A page token with a bigger page or a date in the future is not
/// believed.
#[tokio::test]
async fn a_forged_page_token_is_refused() {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let (_, _, _) = tree(&app, &ann, ann.personal).await;
    let first = expect(&get(&app, "/sync?limit=1", &ann).await, 200);
    let next = first["next_page"].as_str().unwrap();
    let mut token: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(next).unwrap()).unwrap();
    token["t"] = json!((Utc::now() + Duration::days(365)).to_rfc3339());
    let forged = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&token).unwrap());
    let refused = get(&app, &format!("/sync?page={forged}"), &ann).await;
    assert_eq!(refused.status, 422, "{}", refused.text());
    assert_eq!(refused.value()["reason"], "inventory.sync_restart");
}

#[tokio::test]
async fn moved_rows_leave_departures() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    let (_, _, i) = tree(&app, &ann, ann.personal).await;
    let hp = place(&app, &ann, home, "Keuken").await;
    let hc = container(&app, &ann, id(&hp), "Lade").await;
    let (_, cursor) = pull(&app, &ann, None, 500).await;
    let r = call(
        &app,
        Method::POST,
        &format!("/items/{}/move", id(&i)),
        Some(&ann.token),
        Some(1),
        Some(json!({"container_id": hc["id"]})),
    )
    .await;
    expect(&r, 200);
    let (pages, _) = pull(&app, &ann, Some(&cursor), 500).await;
    let deps: Vec<Value> = pages
        .iter()
        .flat_map(|p| p["departures"].as_array().unwrap().clone())
        .collect();
    let dep = deps.iter().find(|d| d["entity"] == "item").unwrap();
    assert_eq!(dep["entity_id"], i["id"]);
    assert_eq!(dep["space_id"], json!(ann.personal));
    assert_eq!(dep["entity_version"], 2);
    let moved = pages
        .iter()
        .flat_map(|p| p["items"].as_array().unwrap().clone())
        .find(|r| r["id"] == i["id"])
        .unwrap();
    assert_eq!(moved["space_id"], json!(home));
    assert_eq!(moved["version"], 2);
}

#[tokio::test]
async fn old_garbled_or_foreign_cursors_reset() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    tree(&app, &ann, ann.personal).await;
    let (_, cursor) = pull(&app, &ann, None, 500).await;
    let good = decode_cursor(&cursor).unwrap();

    let old = encode_cursor(&Cursor {
        t: Utc::now() - Duration::days(30),
        ..good.clone()
    })
    .unwrap();
    let foreign = encode_cursor(&Cursor {
        d: good.d + 1,
        ..good.clone()
    })
    .unwrap();
    let future = encode_cursor(&Cursor {
        x: "999999999999".into(),
        ..good.clone()
    })
    .unwrap();
    for bad in [
        old.as_str(),
        "not-a-cursor",
        foreign.as_str(),
        future.as_str(),
    ] {
        let (pages, _) = pull(&app, &ann, Some(bad), 500).await;
        assert!(pages[0]["reset"].as_bool().unwrap(), "{bad}");
        assert_eq!(ids(&pages, "places").len(), 1, "a full sync");
    }
    // A garbled page token is refused.
    let r = get(&app, "/sync?page=garbage", &ann).await;
    expect(&r, 422);
    // Without inventory.read: 403.
    let bare = person(&app, "Bare", "").await;
    expect(&get(&app, "/sync", &bare).await, 403);
}
