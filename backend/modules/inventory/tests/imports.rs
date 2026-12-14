//! The imports: the household SQLite, the app's bundle and phone backups
//! (mirror and a mock Worker).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get as route_get;
use clap::Parser;
use common::*;
use http::Method;
use serde_json::{Value, json};
use thuis_inventory::InventoryCommand;
use thuis_inventory::import::recovery;
use thuis_kernel::SpaceRole;
use thuis_kernel::acting::SYSTEM_USER_ID;
use thuis_testkit::TestApp;
use uuid::Uuid;

#[derive(Debug, Parser)]
struct Cli {
    #[command(subcommand)]
    command: InventoryCommand,
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn scratch(app: &TestApp, name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{}-{name}", app.db.name()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs `thuis admin inventory <args>` as the binary does.
async fn admin(app: &TestApp, args: &[&str]) -> thuis_kernel::Result<String> {
    let mut argv = vec!["inventory"];
    argv.extend_from_slice(args);
    let cli = Cli::try_parse_from(argv).unwrap();
    let db = app.db.scoped(SYSTEM_USER_ID, true);
    thuis_inventory::cli::run(cli.command, &db, &app.file_store()).await
}

async fn admin_json(app: &TestApp, args: &[&str]) -> Value {
    let mut all = args.to_vec();
    all.push("--json");
    let out = admin(app, &all).await.unwrap();
    serde_json::from_str(&out).unwrap()
}

/// Photo ids and item names of a fixture, read from the file.
fn fixture_photos(path: &Path) -> Vec<(String, String, bool)> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut stmt = conn
        .prepare("SELECT p.id, i.name, p.remote_synced_at IS NOT NULL FROM item_photos p JOIN items i ON i.id = p.item_id ORDER BY i.name")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn tally(report: &Value, entity: &str) -> (u64, u64, u64, u64, u64) {
    let t = &report["counts"][entity];
    let n = |k: &str| t[k].as_u64().unwrap();
    (
        n("created"),
        n("updated"),
        n("unchanged"),
        n("restored"),
        n("skipped"),
    )
}

#[tokio::test]
async fn the_household_sqlite_imports_and_a_rerun_changes_nothing() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    let boss = app.db.admin("Boss").await;
    let db = fixture("household-v7.db");
    let photos = fixture_photos(&db);
    let (drill_photo, _, _) = photos
        .iter()
        .find(|p| p.1 == "Boormachine")
        .unwrap()
        .clone();
    let (snap_photo, _, _) = photos.iter().find(|p| p.1.is_empty()).unwrap().clone();
    let dir = scratch(&app, "household-photos");
    std::fs::write(
        dir.join(format!("{drill_photo}.webp")),
        real_png(64, 48, 10),
    )
    .unwrap();
    std::fs::write(
        dir.join(format!("{drill_photo}-thumb.webp")),
        real_png(32, 24, 20),
    )
    .unwrap();
    let before = std::fs::read(&db).unwrap();

    let out = admin_json(
        &app,
        &[
            "import-household",
            "--sqlite",
            db.to_str().unwrap(),
            "--space",
            "home",
            "--photos-dir",
            dir.to_str().unwrap(),
        ],
    )
    .await;
    assert_eq!(
        std::fs::read(&db).unwrap(),
        before,
        "the SQLite file is not changed"
    );
    let report = &out["report"];
    assert_eq!(report["space_id"], json!(home));
    assert_eq!(tally(report, "places"), (2, 0, 1, 0, 0), "{report}");
    assert_eq!(tally(report, "containers"), (3, 0, 1, 0, 0));
    assert_eq!(tally(report, "items").0, 5);
    assert_eq!(tally(report, "tags").0, 4);
    assert_eq!(tally(report, "item_tags").0, 5);
    assert_eq!(tally(report, "qr_bindings").0, 2);
    assert_eq!(tally(report, "photos").0, 2);
    assert!(report["drop_zone"]["container_id"].is_string());
    assert_eq!(out["photos"]["stored"], 1);
    assert_eq!(out["photos"]["thumbnails"], 1);
    assert_eq!(report["photos_awaiting_content"], json!([snap_photo]));

    // What Ann sees.
    let r = expect(&get(&app, "/search?q=boormachine", &ann).await, 200);
    let hit = &r["items"][0];
    assert_eq!(hit["place_name"], "Garage");
    let drill = expect(
        &get(
            &app,
            &format!("/items/{}", hit["id"].as_str().unwrap()),
            &ann,
        )
        .await,
        200,
    );
    assert_eq!(
        drill["created_by"],
        json!(boss.id),
        "the oldest active admin"
    );
    assert_eq!(drill["notes"], "Met de blauwe koffer");
    assert_eq!(hit["cover"]["has_content"], true);
    assert!(hit["cover"]["thumb_file_id"].is_string());
    let counts = expect(
        &get(&app, &format!("/items/counts?space_id={home}"), &ann).await,
        200,
    );
    assert_eq!(counts, json!({"total": 5, "unsorted": 1}));
    let snap = expect(
        &get(&app, &format!("/items?space_id={home}&unsorted=true"), &ann).await,
        200,
    );
    assert_eq!(snap["items"][0]["name"], "");
    let tags = expect(
        &get(&app, &format!("/tags?space_id={home}"), &ann).await,
        200,
    );
    assert_eq!(tags["items"].as_array().unwrap().len(), 4);

    // The audit row and the event.
    let audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM core.audit_log WHERE action = 'inventory.imported' AND space_id = $1",
    )
    .bind(home)
    .fetch_one(app.db.superuser())
    .await
    .unwrap();
    assert_eq!(audit, 1);

    // Again: nothing changes; only the photo without bytes is still listed.
    let out = admin_json(
        &app,
        &[
            "import-household",
            "--sqlite",
            db.to_str().unwrap(),
            "--space",
            "home",
            "--photos-dir",
            dir.to_str().unwrap(),
        ],
    )
    .await;
    let report = &out["report"];
    for entity in [
        "places",
        "containers",
        "items",
        "tags",
        "qr_bindings",
        "photos",
    ] {
        let (created, updated, _, restored, skipped) = tally(report, entity);
        assert_eq!(
            (created, updated, restored, skipped),
            (0, 0, 0, 0),
            "{entity}: {report}"
        );
    }
    assert_eq!(report["photos_awaiting_content"], json!([snap_photo]));
    assert!(report["short_codes_changed"].as_array().unwrap().is_empty());

    // Into another space the same ids are elsewhere; tags get new ids.
    let out = admin_json(
        &app,
        &[
            "import-household",
            "--sqlite",
            db.to_str().unwrap(),
            "--space",
            &ann.personal.to_string(),
        ],
    )
    .await;
    let report = &out["report"];
    assert_eq!(tally(report, "places").4, 2);
    assert_eq!(report["skipped"][0]["reason"], "elsewhere");
    assert_eq!(tally(report, "tags").0, 4);
}

#[tokio::test]
async fn an_old_schema_and_a_dry_run() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let db = fixture("household-v2.db");
    let space = format!("personal:{}", ann.id);
    let out = admin_json(
        &app,
        &[
            "import-household",
            "--sqlite",
            db.to_str().unwrap(),
            "--space",
            &space,
            "--dry-run",
        ],
    )
    .await;
    assert_eq!(out["dry_run"], true);
    assert_eq!(tally(&out["report"], "items").0, 1);
    let list = expect(&get(&app, "/items", &ann).await, 200);
    assert!(list["items"].as_array().unwrap().is_empty(), "rolled back");

    let text = admin(
        &app,
        &[
            "import-household",
            "--sqlite",
            db.to_str().unwrap(),
            "--space",
            "personal:Ann",
        ],
    )
    .await
    .unwrap();
    assert!(text.contains("Imported into space"), "{text}");
    let item = expect(
        &get(&app, "/items/0f4b9a52-9a0e-4c55-8d0e-2d1f6f3b7a03", &ann).await,
        200,
    );
    assert_eq!(item["name"], "Rode wijn");
    assert_eq!(item["quantity"], 6);
    assert_eq!(
        item["created_by"],
        json!(ann.id),
        "the personal space's owner"
    );
    assert_eq!(item["container"]["short_code"], "CAB-W1JN");
    assert_eq!(item["created_at"], "2025-01-01T00:00:00Z");

    let err = admin(
        &app,
        &[
            "import-household",
            "--sqlite",
            db.to_str().unwrap(),
            "--space",
            "home",
        ],
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("Home"), "{err}");
}

fn bundle(space: Uuid) -> Value {
    let t = "2025-06-01T10:00:00Z";
    json!({
        "space_id": space,
        "format": 1,
        "places": [
            {"id": "drop-zone-space", "name": "Drop zone", "icon": "📥", "color": "#0F9BB0", "kind": "system", "created_at": t, "updated_at": t},
            {"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a01", "name": "Garage", "icon": "🔧", "color": "#E5484D", "kind": "normal", "created_at": t, "updated_at": t}
        ],
        "containers": [
            {"id": "drop-zone", "place_id": "drop-zone-space", "name": "Drop zone", "visual_type": "other", "short_code": "DROP-ZONE", "kind": "system", "created_at": t, "updated_at": t},
            {"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a02", "place_id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a01", "name": null, "visual_type": "drawer", "short_code": "DRW-AB12", "kind": "normal", "created_at": t, "updated_at": t},
            {"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a09", "place_id": "missing", "name": "Wees", "visual_type": "box", "short_code": "BOX-ZZZZ", "kind": "normal", "created_at": t, "updated_at": t}
        ],
        "items": [
            {"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03", "container_id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a02", "name": "Schroeven", "category": "Klein", "quantity": 120000, "notes": null, "created_at": t, "updated_at": t},
            {"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a04", "container_id": "drop-zone", "name": "", "category": null, "quantity": 1, "notes": null, "created_at": t, "updated_at": t},
            {"id": "not-a-uuid", "container_id": "drop-zone", "name": "x", "category": null, "quantity": 1, "notes": null, "created_at": t, "updated_at": t}
        ],
        "tags": [{"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a05", "name": "IJzer", "normalized_name": "ijzer", "created_at": t}],
        "item_tags": [{"item_id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03", "tag_id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a05"}],
        "qr_bindings": [
            {"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a06", "token": "ABCDEF0123456789ABCDEF0123456789", "container_id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a02", "created_at": t, "updated_at": t},
            {"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a07", "token": "short", "container_id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a02", "created_at": t, "updated_at": t}
        ],
        "photos": [{"id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a08", "item_id": "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03", "width": 0, "height": 300, "byte_size": 1000, "created_at": t}]
    })
}

#[tokio::test]
async fn the_app_bundle_with_newer_older_and_deleted_rows() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let viewer = person(&app, "Viewer", "Partner").await;
    let home = shared(
        &app,
        "Home",
        &[(&ann, SpaceRole::Editor), (&viewer, SpaceRole::Viewer)],
    )
    .await;
    let body = bundle(home);
    expect(&post(&app, "/imports", &viewer, body.clone()).await, 403);
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    assert_eq!(tally(&report, "items"), (2, 0, 0, 0, 1), "{report}");
    assert_eq!(tally(&report, "containers"), (1, 0, 1, 0, 1));
    assert_eq!(tally(&report, "qr_bindings"), (1, 0, 0, 0, 1));
    let reasons: Vec<&str> = report["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["reason"].as_str().unwrap())
        .collect();
    assert!(
        reasons.contains(&"parent_missing") && reasons.contains(&"invalid"),
        "{reasons:?}"
    );
    let photo = "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a08";
    assert_eq!(report["photos_awaiting_content"], json!([photo]));

    let item = expect(
        &get(&app, "/items/6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03", &ann).await,
        200,
    );
    assert_eq!(item["quantity"], 9999, "clamped");
    assert_eq!(item["tags"][0]["name"], "IJzer");
    assert!(item["container"]["name"].is_null());
    let p = expect(&get(&app, &format!("/photos/{photo}"), &ann).await, 200);
    assert_eq!(p["has_content"], false);
    assert!(p["width"].is_null());
    let scan = expect(
        &post(
            &app,
            "/qr/resolve",
            &ann,
            json!({"payload": "inventory://c/abcdef0123456789abcdef0123456789"}),
        )
        .await,
        200,
    );
    assert_eq!(scan["outcome"], "bound");

    // Photo bytes: once, then idempotent, then refused when different.
    let png = real_png(30, 30, 1);
    expect(
        &upload(
            &app,
            Method::PUT,
            &format!("/photos/{photo}/content"),
            &ann.token,
            png.clone(),
            "image/png",
        )
        .await,
        200,
    );
    let again = expect(
        &upload(
            &app,
            Method::PUT,
            &format!("/photos/{photo}/content"),
            &ann.token,
            png,
            "image/png",
        )
        .await,
        200,
    );
    assert_eq!(again["has_content"], true);
    assert_eq!(again["width"], 30);
    expect(
        &upload(
            &app,
            Method::PUT,
            &format!("/photos/{photo}/content"),
            &ann.token,
            real_png(31, 30, 1),
            "image/png",
        )
        .await,
        409,
    );
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    assert!(
        report["photos_awaiting_content"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(tally(&report, "items"), (0, 0, 2, 0, 1));

    // A change made here is newer than the bundle: kept.
    let r = patch(
        &app,
        "/items/6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03",
        &ann,
        version(&item),
        json!({"name": "Bouten"}),
    )
    .await;
    let changed = expect(&r, 200);
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    assert_eq!(tally(&report, "items").2, 2);
    let now = expect(
        &get(&app, "/items/6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03", &ann).await,
        200,
    );
    assert_eq!(now["name"], "Bouten");

    // A newer bundle row wins (newer, not from the future: see
    // `a_bundle_from_the_future_does_not_win_every_rerun`).
    let mut newer = body.clone();
    newer["items"][0]["updated_at"] = json!(chrono::Utc::now().to_rfc3339());
    newer["items"][0]["name"] = json!("Moeren");
    let report = expect(&post(&app, "/imports", &ann, newer.clone()).await, 200);
    assert_eq!(tally(&report, "items").1, 1);
    let now = expect(
        &get(&app, "/items/6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03", &ann).await,
        200,
    );
    assert_eq!(now["name"], "Moeren");
    assert_eq!(now["tags"][0]["name"], "IJzer");

    // Deleted here: an older bundle row stays deleted, a newer one restores.
    expect(
        &delete(&app, "/items/6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a04", &ann, 1).await,
        204,
    );
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    assert!(
        report["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["reason"] == "deleted"),
        "{report}"
    );
    let mut revived = body.clone();
    revived["items"][1]["updated_at"] = json!(chrono::Utc::now().to_rfc3339());
    let report = expect(&post(&app, "/imports", &ann, revived).await, 200);
    assert_eq!(tally(&report, "items").3, 1);
    let back = expect(
        &get(&app, "/items/6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a04", &ann).await,
        200,
    );
    assert!(back["deleted_at"].is_null());
    let _ = changed;

    // Not this format.
    let mut wrong = body;
    wrong["format"] = json!(2);
    expect(&post(&app, "/imports", &ann, wrong).await, 422);
}

/// A recovery code for tests (never a real one).
fn test_code() -> String {
    recovery::encode(&[7u8; recovery::SECRET_BYTES])
}

/// A device whose clock ran a year ahead: its rows come in with now as
/// their time, and running the same bundle again neither updates them nor
/// overwrites an edit made on the server since.
#[tokio::test]
async fn a_bundle_from_the_future_does_not_win_every_rerun() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    let ahead = (chrono::Utc::now() + chrono::Duration::days(365)).to_rfc3339();
    let item_id = "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03";
    let mut body = bundle(home);
    for table in ["places", "containers", "items", "qr_bindings"] {
        for row in body[table].as_array_mut().unwrap() {
            row["updated_at"] = json!(ahead);
            row["created_at"] = json!(ahead);
        }
    }
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    assert_eq!(tally(&report, "items"), (2, 0, 0, 0, 1), "{report}");
    let item = expect(&get(&app, &format!("/items/{item_id}"), &ann).await, 200);
    let stored: chrono::DateTime<chrono::Utc> =
        item["updated_at"].as_str().unwrap().parse().unwrap();
    assert!(
        stored <= chrono::Utc::now() + chrono::Duration::minutes(6),
        "stored at most five minutes ahead, not a year: {stored}"
    );

    // Edited here, then the same bundle again.
    let edited = call(
        &app,
        Method::PATCH,
        &format!("/items/{item_id}"),
        Some(&ann.token),
        Some(item["version"].as_i64().unwrap()),
        Some(json!({"name": "Bouten"})),
    )
    .await;
    expect(&edited, 200);
    let report = expect(&post(&app, "/imports", &ann, body).await, 200);
    let (_, updated, unchanged, _, _) = tally(&report, "items");
    assert_eq!(updated, 0, "{report}");
    assert_eq!(unchanged, 2, "{report}");
    let item = expect(&get(&app, &format!("/items/{item_id}"), &ann).await, 200);
    assert_eq!(item["name"], "Bouten", "the newer edit here stays");
}

/// A phone whose clock runs a few minutes ahead (within the five minutes
/// believed): its times are stored as they are, so a re-run of the same
/// bundle changes nothing, and does not undo an edit or a delete made here
/// in between. A later bundle from it still updates, once.
#[tokio::test]
async fn a_bundle_a_few_minutes_ahead_is_applied_once() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Editor)]).await;
    let ahead = |minutes| {
        (chrono::Utc::now() + chrono::Duration::minutes(minutes))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    };
    let screws = "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a03";
    let loose = "6f1c1a0e-1111-4c55-8d0e-2d1f6f3b7a04";
    let mut body = bundle(home);
    let three = ahead(3);
    for table in [
        "places",
        "containers",
        "items",
        "qr_bindings",
        "tags",
        "photos",
    ] {
        for row in body[table].as_array_mut().unwrap() {
            row["created_at"] = json!(three);
            if row.get("updated_at").is_some() {
                row["updated_at"] = json!(three);
            }
        }
    }
    let tables = [
        "places",
        "containers",
        "items",
        "tags",
        "qr_bindings",
        "photos",
    ];
    let unchanged = |report: &Value| {
        for table in tables {
            let (_, updated, _, restored, _) = tally(report, table);
            assert_eq!((table, updated, restored), (table, 0, 0), "{report}");
        }
    };
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    assert_eq!(tally(&report, "items").0, 2, "{report}");
    let item = expect(&get(&app, &format!("/items/{screws}"), &ann).await, 200);
    let stored: chrono::DateTime<chrono::Utc> =
        item["updated_at"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        stored,
        three.parse::<chrono::DateTime<chrono::Utc>>().unwrap()
    );

    // The same bundle again: nothing to do.
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    unchanged(&report);

    // Renamed here, then the same bundle: the rename stays.
    let renamed = patch(
        &app,
        &format!("/items/{screws}"),
        &ann,
        item["version"].as_i64().unwrap(),
        json!({"name": "Bouten"}),
    )
    .await;
    expect(&renamed, 200);
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    unchanged(&report);
    let item = expect(&get(&app, &format!("/items/{screws}"), &ann).await, 200);
    assert_eq!(item["name"], "Bouten", "the newer edit here stays");

    // Deleted here, then the same bundle: it stays deleted.
    let other = expect(&get(&app, &format!("/items/{loose}"), &ann).await, 200);
    let deleted = delete(
        &app,
        &format!("/items/{loose}"),
        &ann,
        other["version"].as_i64().unwrap(),
    )
    .await;
    assert!(deleted.status.is_success(), "{}", deleted.text());
    let report = expect(&post(&app, "/imports", &ann, body.clone()).await, 200);
    unchanged(&report);
    let gone = expect(&get(&app, &format!("/items/{loose}"), &ann).await, 200);
    assert!(gone["deleted_at"].is_string(), "{gone}");

    // A later edit from the phone (still ahead) is applied, once.
    let mut later = body;
    later["items"][0]["name"] = json!("Schroeven M4");
    later["items"][0]["updated_at"] = json!(ahead(4));
    let report = expect(&post(&app, "/imports", &ann, later.clone()).await, 200);
    assert_eq!(tally(&report, "items").1, 1, "{report}");
    let item = expect(&get(&app, &format!("/items/{screws}"), &ann).await, 200);
    assert_eq!(item["name"], "Schroeven M4");
    let report = expect(&post(&app, "/imports", &ann, later).await, 200);
    unchanged(&report);
}

#[tokio::test]
async fn a_phone_backup_from_a_mirror() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let db = fixture("household-v7.db");
    let photos = fixture_photos(&db);
    let (drill_photo, _, synced) = photos
        .iter()
        .find(|p| p.1 == "Boormachine")
        .unwrap()
        .clone();
    assert!(synced);
    let (snap_photo, _, _) = photos.iter().find(|p| p.1.is_empty()).unwrap().clone();

    let code = test_code();
    let account = recovery::account_id(&recovery::secret(&code).unwrap());
    let mirror = scratch(&app, "mirror");
    std::fs::create_dir_all(mirror.join("backups").join(&account)).unwrap();
    std::fs::create_dir_all(mirror.join("photos").join(&account)).unwrap();
    std::fs::copy(
        &db,
        mirror
            .join("backups")
            .join(&account)
            .join("1700000000000.db"),
    )
    .unwrap();
    std::fs::copy(
        fixture("household-v2.db"),
        mirror
            .join("backups")
            .join(&account)
            .join("1600000000000.db"),
    )
    .unwrap();
    std::fs::write(
        mirror
            .join("photos")
            .join(&account)
            .join(format!("{drill_photo}.jpg")),
        real_png(800, 400, 30),
    )
    .unwrap();
    let code_file = scratch(&app, "code").join("code.txt");
    let mut f = std::fs::File::create(&code_file).unwrap();
    writeln!(f, "  {}  ", code.to_lowercase()).unwrap();

    let space = ann.personal.to_string();
    let out = admin_json(
        &app,
        &[
            "import-r2-backup",
            "--space",
            &space,
            "--mirror",
            mirror.to_str().unwrap(),
            "--code-file",
            code_file.to_str().unwrap(),
        ],
    )
    .await;
    assert_eq!(tally(&out["report"], "items").0, 5, "the latest backup");
    assert_eq!(out["photos"]["stored"], 1);
    assert_eq!(out["photos"]["thumbnails"], 1, "made from the JPEG/PNG");
    let missing = &out["photos"]["missing"][0];
    assert_eq!(missing["id"], json!(snap_photo));
    assert_eq!(missing["reason"], "no_remote_copy");
    let p = expect(
        &get(&app, &format!("/photos/{drill_photo}"), &ann).await,
        200,
    );
    assert_eq!(p["has_content"], true);
    let thumb = p["thumb_file_id"].as_str().unwrap();
    let r = app
        .get_as(&format!("/api/v1/files/{thumb}"), &ann.token)
        .await;
    let file = r.value();
    assert_eq!(file["width"], 320);
    assert_eq!(file["mime"], "image/jpeg");

    // A wrong code finds nothing and does not echo the code.
    let wrong = recovery::encode(&[9u8; recovery::SECRET_BYTES]);
    std::fs::write(&code_file, &wrong).unwrap();
    let err = admin(
        &app,
        &[
            "import-r2-backup",
            "--space",
            &space,
            "--mirror",
            mirror.to_str().unwrap(),
            "--code-file",
            code_file.to_str().unwrap(),
        ],
    )
    .await
    .unwrap_err();
    assert!(!err.to_string().contains(&wrong), "{err}");
    std::fs::write(&code_file, "not a code").unwrap();
    let err = admin(
        &app,
        &[
            "import-r2-backup",
            "--space",
            &space,
            "--mirror",
            mirror.to_str().unwrap(),
            "--code-file",
            code_file.to_str().unwrap(),
        ],
    )
    .await
    .unwrap_err();
    assert!(!err.to_string().contains("not a code"), "{err}");
}

#[derive(Clone)]
struct Worker {
    code: String,
    key: String,
    backup: Arc<Vec<u8>>,
    photo_id: String,
    photo: Arc<Vec<u8>>,
    seen: Arc<Mutex<Vec<String>>>,
}

fn authorized(w: &Worker, headers: &HeaderMap) -> bool {
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok())
        == Some(format!("Bearer {}", w.code).as_str());
    let key = headers.get("x-inventory-key").and_then(|v| v.to_str().ok()) == Some(w.key.as_str());
    bearer && key
}

async fn worker_backup(
    State(w): State<Worker>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    w.seen.lock().unwrap().push(format!("backup {id}"));
    if !authorized(&w, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            "{\"error\":\"Invalid credentials.\"}",
        )
            .into_response();
    }
    (
        [
            ("content-type", "application/vnd.sqlite3"),
            ("x-snapshot-schema-version", "7"),
            ("x-snapshot-captured-at", "1700000000000"),
        ],
        w.backup.as_ref().clone(),
    )
        .into_response()
}

async fn worker_photo(
    State(w): State<Worker>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    w.seen.lock().unwrap().push(format!("photo {id}"));
    if !authorized(&w, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if id != w.photo_id {
        return StatusCode::NOT_FOUND.into_response();
    }
    ([("content-type", "image/jpeg")], w.photo.as_ref().clone()).into_response()
}

/// Captures log lines of the current thread.
#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_phone_backup_from_a_mock_worker_never_shows_the_code() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let db = fixture("household-v7.db");
    let photos = fixture_photos(&db);
    let (drill_photo, _, _) = photos
        .iter()
        .find(|p| p.1 == "Boormachine")
        .unwrap()
        .clone();
    let code = test_code();
    let worker = Worker {
        code: code.clone(),
        key: "app-key-for-tests".into(),
        backup: Arc::new(std::fs::read(&db).unwrap()),
        photo_id: drill_photo.clone(),
        photo: Arc::new(real_png(400, 300, 99)),
        seen: Arc::default(),
    };
    let router = Router::new()
        .route("/v1/backups/{id}", route_get(worker_backup))
        .route("/v1/photos/{id}", route_get(worker_photo))
        .with_state(worker.clone());
    let mut listener = None;
    for port in 18100..=18199 {
        if let Ok(l) = tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
            listener = Some(l);
            break;
        }
    }
    let listener = listener.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, router).await.ok() });

    let dir = scratch(&app, "worker");
    let code_file = dir.join("code");
    std::fs::write(&code_file, format!("{code}\n")).unwrap();
    let key_file = dir.join("key");
    std::fs::write(&key_file, "app-key-for-tests\n").unwrap();

    let logs = Logs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let space = ann.personal.to_string();
    let args = [
        "import-r2-backup",
        "--space",
        &space,
        "--worker",
        &origin,
        "--code-file",
        code_file.to_str().unwrap(),
        "--app-key-file",
        key_file.to_str().unwrap(),
        "--json",
    ];
    let out = admin(&app, &args).await.unwrap();
    drop(guard);
    server.abort();

    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(tally(&report["report"], "items").0, 5);
    assert_eq!(report["photos"]["stored"], 1);
    let seen = worker.seen.lock().unwrap().clone();
    assert!(seen.contains(&"backup latest".to_owned()), "{seen:?}");
    assert!(seen.contains(&format!("photo {drill_photo}")), "{seen:?}");
    let logged = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(!logged.is_empty(), "the subscriber captured the run");
    for secret in [code.as_str(), &code.to_lowercase(), "app-key-for-tests"] {
        assert!(!out.contains(secret), "the output shows a secret");
        assert!(!logged.contains(secret), "the logs show a secret");
    }
}
