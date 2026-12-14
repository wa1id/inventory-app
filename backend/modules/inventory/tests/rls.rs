//! Row-level security as `thuis_app`: the database refuses what the
//! handlers would refuse, whatever SQL runs.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use thuis_kernel::SpaceRole;
use uuid::Uuid;

const TABLES: [&str; 8] = [
    "places",
    "containers",
    "items",
    "tags",
    "item_tags",
    "item_photos",
    "qr_bindings",
    "departures",
];

async fn visible(app: &thuis_testkit::TestApp, user: Uuid, table: &str) -> i64 {
    let db = app.db.scoped(user, false);
    let mut tx = db.begin().await.unwrap();
    let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM inventory.{table}"
    )))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    n
}

#[tokio::test]
async fn people_see_and_change_only_their_spaces() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let bob = person(&app, "Bob", "Partner").await;
    let home = shared(
        &app,
        "Home",
        &[(&ann, SpaceRole::Owner), (&bob, SpaceRole::Viewer)],
    )
    .await;
    let (p, c, _) = tree(&app, &ann, ann.personal).await;
    let (hp, _, _) = tree(&app, &ann, home).await;
    let r = http::Method::POST;
    call(
        &app,
        r,
        &format!("/containers/{}/qr", id(&c)),
        Some(&ann.token),
        None,
        None,
    )
    .await;

    // Bob: Home only, read only.
    assert_eq!(visible(&app, bob.id, "places").await, 1);
    assert_eq!(visible(&app, bob.id, "items").await, 1);
    assert_eq!(visible(&app, bob.id, "qr_bindings").await, 0);
    assert_eq!(visible(&app, ann.id, "places").await, 2);
    for table in TABLES {
        let mine = visible(&app, ann.id, table).await;
        let his = visible(&app, bob.id, table).await;
        assert!(his <= mine, "{table}: {his} > {mine}");
    }

    let db = app.db.scoped(bob.id, false);
    let mut tx = db.begin().await.unwrap();
    // Update of a row he can read: no row matches the write policy.
    let changed = sqlx::query("UPDATE inventory.places SET name = 'x' WHERE id = $1")
        .bind(id(&hp))
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 0);
    // Update of Ann's personal row: invisible.
    let changed = sqlx::query("UPDATE inventory.places SET name = 'x' WHERE id = $1")
        .bind(id(&p))
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(changed, 0);
    tx.rollback().await.unwrap();

    // Insert into a space he can only read: refused by the policy.
    let mut tx = db.begin().await.unwrap();
    let err = sqlx::query(
        "INSERT INTO inventory.places (space_id, name, search_doc) VALUES ($1, 'x', 'x')",
    )
    .bind(home)
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(err.to_string().contains("row-level security"), "{err}");
    tx.rollback().await.unwrap();

    // Moving a row into a space he cannot write: refused too.
    let db = app.db.scoped(ann.id, false);
    let mut tx = db.begin().await.unwrap();
    let err = sqlx::query("UPDATE inventory.places SET space_id = $2 WHERE id = $1")
        .bind(id(&p))
        .bind(bob.personal)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("row-level security") || err.to_string().contains("foreign key"),
        "{err}"
    );
    tx.rollback().await.unwrap();

    // The admin sees everything.
    let boss = app.db.admin("Boss").await;
    let db = app.db.scoped(boss.id, true);
    let mut tx = db.begin().await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM inventory.places")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 2);
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn an_expired_membership_sees_nothing() {
    let app = app().await;
    let ann = person(&app, "Ann", "Partner").await;
    let sitter = person(&app, "Sitter", "House-sitter").await;
    let home = shared(&app, "Home", &[(&ann, SpaceRole::Owner)]).await;
    tree(&app, &ann, home).await;
    app.db
        .add_member(
            home,
            sitter.id,
            SpaceRole::Viewer,
            Some(chrono::Utc::now() + chrono::Duration::days(1)),
        )
        .await;
    assert_eq!(visible(&app, sitter.id, "items").await, 1);
    expect(&get(&app, "/items", &sitter).await, 200);
    app.db
        .add_member(
            home,
            sitter.id,
            SpaceRole::Viewer,
            Some(chrono::Utc::now() - chrono::Duration::days(1)),
        )
        .await;
    assert_eq!(visible(&app, sitter.id, "items").await, 0);
    let list = expect(&get(&app, "/items", &sitter).await, 200);
    assert!(list["items"].as_array().unwrap().is_empty());
}
