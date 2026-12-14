//! Notifications against a real database: who can be notified, who sees
//! what (as `thuis_app`, through row-level security), and push delivery with
//! a fake Apple.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use thuis_kernel::notifications::{
    self, ApnsEnvironment, FakePushSender, NewNotification, NotificationFilter, PushOutcome,
    deliver_pending,
};
use thuis_kernel::{Error, PageQuery, SpaceRole};
use thuis_testkit::TestDb;
use uuid::Uuid;

fn token(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

async fn notify(db: &TestDb, user: Uuid, n: &NewNotification<'_>) -> Option<Uuid> {
    let mut tx = db.system().begin().await.unwrap();
    let id = notifications::notify(&mut tx, user, n).await.unwrap();
    tx.commit().await.unwrap();
    id
}

struct PushState {
    result: Option<String>,
    attempts: i32,
    pushed: bool,
    error: Option<String>,
}

async fn push_state(db: &TestDb, id: Uuid) -> PushState {
    let row = sqlx::query!(
        "SELECT push_result, push_attempts, pushed_at, push_error FROM core.notifications WHERE id = $1",
        id
    )
    .fetch_one(db.superuser())
    .await
    .unwrap();
    PushState {
        result: row.push_result,
        attempts: row.push_attempts,
        pushed: row.pushed_at.is_some(),
        error: row.push_error,
    }
}

#[tokio::test]
async fn only_people_who_can_still_see_the_space_are_notified() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let gone = db.user("Gone").await;
    let walid = db.admin("Walid").await;
    let kitchen = db.shared_space("Kitchen").await;
    db.add_member(kitchen, alice.id, SpaceRole::Viewer, None)
        .await;
    db.add_member(
        kitchen,
        gone.id,
        SpaceRole::Editor,
        Some(chrono::Utc::now() - chrono::Duration::days(1)),
    )
    .await;

    let due = NewNotification::new("returns.drop_off_due", "Parcel to drop off")
        .body("The parcel for Zalando goes back today.")
        .loc_args(["Zalando"])
        .data(serde_json::json!({ "return_id": Uuid::nil() }))
        .in_space(kitchen);
    assert!(notify(&db, alice.id, &due).await.is_some());
    assert!(
        notify(&db, walid.id, &due).await.is_some(),
        "the admin sees every space"
    );
    assert!(notify(&db, bob.id, &due).await.is_none(), "not a member");
    assert!(
        notify(&db, gone.id, &due).await.is_none(),
        "membership expired"
    );
    // Not about a space: anyone active.
    let hello = NewNotification::new("system.welcome", "Welcome");
    assert!(notify(&db, bob.id, &hello).await.is_some());
    sqlx::query!(
        "UPDATE core.users SET status = 'disabled' WHERE id = $1",
        bob.id
    )
    .execute(db.superuser())
    .await
    .unwrap();
    assert!(notify(&db, bob.id, &hello).await.is_none(), "disabled");

    // A bad kind is a bug in the caller.
    let mut tx = db.system().begin().await.unwrap();
    let err = notifications::notify(&mut tx, alice.id, &NewNotification::new("Bad Kind", "x"))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Internal(_)), "{err:?}");
    drop(tx);

    // Long text is cut, not refused.
    let long = "x".repeat(5000);
    let id = notify(
        &db,
        alice.id,
        &NewNotification::new("demo.long", &long).body(&long),
    )
    .await
    .unwrap();
    let (title, body): (String, String) =
        sqlx::query_as("SELECT title, body FROM core.notifications WHERE id = $1")
            .bind(id)
            .fetch_one(db.superuser())
            .await
            .unwrap();
    assert_eq!(title.chars().count(), 200);
    assert_eq!(body.chars().count(), 2000);
    assert!(body.ends_with('…'));
}

#[tokio::test]
async fn notify_admins_reaches_every_active_admin_and_nobody_else() {
    let db = TestDb::new().await;
    let walid = db.admin("Walid").await;
    let second = db.admin("Second").await;
    let alice = db.user("Alice").await;
    sqlx::query!(
        "UPDATE core.users SET status = 'disabled' WHERE id = $1",
        second.id
    )
    .execute(db.superuser())
    .await
    .unwrap();
    let mut tx = db.system().begin().await.unwrap();
    let n = notifications::notify_admins(
        &mut tx,
        &NewNotification::new("system.backup_missing", "No backup since yesterday"),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(n, 1);
    let owners: Vec<Uuid> = sqlx::query_scalar!("SELECT user_id FROM core.notifications")
        .fetch_all(db.superuser())
        .await
        .unwrap();
    assert_eq!(owners, vec![walid.id]);
    assert_ne!(owners, vec![alice.id]);
}

#[tokio::test]
async fn people_see_and_mark_only_their_own_notifications() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let walid = db.admin("Walid").await;
    let first = notify(&db, alice.id, &NewNotification::new("demo.one", "One"))
        .await
        .unwrap();
    let second = notify(&db, alice.id, &NewNotification::new("demo.two", "Two"))
        .await
        .unwrap();
    let bobs = notify(&db, bob.id, &NewNotification::new("demo.bob", "Bob's"))
        .await
        .unwrap();
    let as_alice = db.scoped(alice.id, false);
    let as_bob = db.scoped(bob.id, false);
    let as_walid = db.scoped(walid.id, true);

    let page = notifications::list_own(
        &as_alice,
        NotificationFilter::default(),
        &PageQuery::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        page.items.iter().map(|n| n.id).collect::<Vec<_>>(),
        vec![second, first]
    );
    // The admin's own list is their own, even though they may read all rows.
    let admins = notifications::list_own(
        &as_walid,
        NotificationFilter::default(),
        &PageQuery::default(),
    )
    .await
    .unwrap();
    assert!(admins.items.is_empty());
    assert_eq!(notifications::unread_count(&as_alice).await.unwrap(), 2);

    // Bob cannot read or mark Alice's.
    assert!(matches!(
        notifications::mark_read(&as_bob, first).await,
        Err(Error::NotFound(_))
    ));
    let mut tx = as_bob.begin().await.unwrap();
    let seen: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM core.notifications WHERE user_id = $1"#,
        alice.id
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(seen, 0);
    drop(tx);

    // Alice may mark hers read, and change nothing else.
    notifications::mark_read(&as_alice, first).await.unwrap();
    notifications::mark_read(&as_alice, first).await.unwrap();
    assert_eq!(notifications::unread_count(&as_alice).await.unwrap(), 1);
    let unread = notifications::list_own(
        &as_alice,
        NotificationFilter { unread: Some(true) },
        &PageQuery::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        unread.items.iter().map(|n| n.id).collect::<Vec<_>>(),
        vec![second]
    );
    let mut tx = as_alice.begin().await.unwrap();
    let err = sqlx::query!(
        "UPDATE core.notifications SET title = 'Changed', pushed_at = NULL WHERE id = $1",
        second
    )
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(
        err.to_string()
            .contains("only mark their notifications read"),
        "{err}"
    );
    drop(tx);
    // Nor create one, for herself or Bob.
    let mut tx = as_alice.begin().await.unwrap();
    let err = notifications::notify(&mut tx, bob.id, &NewNotification::new("demo.fake", "Fake"))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Forbidden(_)), "{err:?}");
    drop(tx);

    assert_eq!(notifications::mark_all_read(&as_alice).await.unwrap(), 1);
    assert_eq!(notifications::mark_all_read(&as_alice).await.unwrap(), 0);
    assert_eq!(notifications::unread_count(&as_bob).await.unwrap(), 1);
    let _ = bobs;

    // Every new notification and each read is announced to its person only.
    let announced: Vec<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT type, recipient_id FROM core.events ORDER BY id")
            .fetch_all(db.superuser())
            .await
            .unwrap();
    assert_eq!(
        announced,
        vec![
            ("notification.created".into(), Some(alice.id)),
            ("notification.created".into(), Some(alice.id)),
            ("notification.created".into(), Some(bob.id)),
            ("notification.read".into(), Some(alice.id)),
            ("notification.read".into(), Some(alice.id)),
        ]
    );
}

#[tokio::test]
async fn pushes_go_to_every_device_with_localisable_text_and_the_badge() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let kitchen = db.shared_space("Kitchen").await;
    db.add_member(kitchen, alice.id, SpaceRole::Editor, None)
        .await;
    db.device(alice.id, &token(1)).await;
    db.device(alice.id, &token(2)).await;
    // A signed-out device is not pushed to.
    let old = db.device(alice.id, &token(3)).await;
    sqlx::query!(
        "UPDATE core.sessions SET revoked_at = now() WHERE id = $1",
        old
    )
    .execute(db.superuser())
    .await
    .unwrap();
    notify(
        &db,
        alice.id,
        &NewNotification::new("demo.earlier", "Earlier"),
    )
    .await
    .unwrap();
    let id = notify(
        &db,
        alice.id,
        &NewNotification::new("returns.drop_off_due", "Parcel to drop off")
            .body("The parcel for Zalando goes back today.")
            .loc_args(["Zalando"])
            .data(serde_json::json!({ "return_id": "r1" }))
            .in_space(kitchen),
    )
    .await
    .unwrap();

    let apple = FakePushSender::new();
    let report = deliver_pending(db.database(), Some(&apple)).await.unwrap();
    assert_eq!((report.sent, report.no_device, report.failed), (2, 0, 0));
    let pushes: Vec<_> = apple
        .sent()
        .into_iter()
        .filter(|p| p.collapse_id == id.to_string())
        .collect();
    assert_eq!(
        pushes
            .iter()
            .map(|p| p.device_token.clone())
            .collect::<Vec<_>>(),
        vec![token(1), token(2)]
    );
    assert!(
        pushes
            .iter()
            .all(|p| p.environment == ApnsEnvironment::Production)
    );
    let payload = &pushes[0].payload;
    assert_eq!(payload["aps"]["alert"]["title"], "Parcel to drop off");
    assert_eq!(
        payload["aps"]["alert"]["title-loc-key"],
        "returns.drop_off_due.title"
    );
    assert_eq!(
        payload["aps"]["alert"]["loc-key"],
        "returns.drop_off_due.body"
    );
    assert_eq!(
        payload["aps"]["alert"]["loc-args"],
        serde_json::json!(["Zalando"])
    );
    assert_eq!(payload["aps"]["badge"], 2);
    assert_eq!(payload["thuis"]["id"], id.to_string());
    assert_eq!(payload["thuis"]["space_id"], kitchen.to_string());
    assert_eq!(payload["thuis"]["data"]["return_id"], "r1");
    let state = push_state(&db, id).await;
    assert_eq!(
        (state.result.as_deref(), state.pushed, state.attempts),
        (Some("sent"), true, 1)
    );

    // Pushed once only.
    let again = deliver_pending(db.database(), Some(&apple)).await.unwrap();
    assert_eq!(again, Default::default());
}

#[tokio::test]
async fn gone_devices_are_forgotten_and_trouble_is_retried_then_given_up() {
    let db = TestDb::new().await;
    let carol = db.user("Carol").await;
    let dave = db.user("Dave").await;
    let erin = db.user("Erin").await;
    let frank = db.user("Frank").await;
    let carols_phone = db.device(carol.id, &token(4)).await;
    db.device(dave.id, &token(5)).await;
    db.device(erin.id, &token(6)).await;
    let apple = FakePushSender::new();
    apple.answer(&token(4), PushOutcome::Unregistered);
    apple.answer(&token(5), PushOutcome::Retry("TooManyRequests".into()));
    apple.answer(&token(6), PushOutcome::Rejected("BadTopic".into()));
    let hello = NewNotification::new("demo.hello", "Hello");
    let to_carol = notify(&db, carol.id, &hello).await.unwrap();
    let to_dave = notify(&db, dave.id, &hello).await.unwrap();
    let to_erin = notify(&db, erin.id, &hello).await.unwrap();
    let to_frank = notify(&db, frank.id, &hello).await.unwrap();

    let report = deliver_pending(db.database(), Some(&apple)).await.unwrap();
    assert_eq!(report.tokens_cleared, 1);
    assert_eq!(
        (report.no_device, report.retrying, report.failed),
        (2, 1, 1)
    );

    let carols_token: Option<String> = sqlx::query_scalar!(
        "SELECT apns_token FROM core.sessions WHERE id = $1",
        carols_phone
    )
    .fetch_one(db.superuser())
    .await
    .unwrap();
    assert_eq!(carols_token, None);
    assert_eq!(
        push_state(&db, to_carol).await.result.as_deref(),
        Some("no_device")
    );
    assert_eq!(
        push_state(&db, to_frank).await.result.as_deref(),
        Some("no_device")
    );
    let erins = push_state(&db, to_erin).await;
    assert_eq!(
        (erins.result.as_deref(), erins.error.as_deref()),
        (Some("failed"), Some("BadTopic"))
    );
    let daves = push_state(&db, to_dave).await;
    assert_eq!((daves.pushed, daves.attempts), (false, 1));
    assert_eq!(daves.error.as_deref(), Some("TooManyRequests"));

    // Not due yet.
    assert_eq!(
        deliver_pending(db.database(), Some(&apple))
            .await
            .unwrap()
            .retrying,
        0
    );
    // Due, but out of attempts: given up.
    let mut tx = db.system().begin().await.unwrap();
    sqlx::query!(
        "UPDATE core.notifications SET push_retry_at = now(), push_attempts = 4 WHERE id = $1",
        to_dave
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let report = deliver_pending(db.database(), Some(&apple)).await.unwrap();
    assert_eq!(report.failed, 1);
    let daves = push_state(&db, to_dave).await;
    assert_eq!(
        (daves.result.as_deref(), daves.attempts),
        (Some("failed"), 5)
    );
}

#[tokio::test]
async fn a_retry_goes_only_to_the_devices_that_did_not_get_the_push() {
    let db = TestDb::new().await;
    let gina = db.user("Gina").await;
    let phone = db.device(gina.id, &token(7)).await;
    let tablet = db.device(gina.id, &token(8)).await;
    let apple = FakePushSender::new();
    apple.answer(&token(8), PushOutcome::Retry("ServiceUnavailable".into()));
    let id = notify(&db, gina.id, &NewNotification::new("demo.hello", "Hello"))
        .await
        .unwrap();

    // The phone got it, the tablet must be tried again: not done yet.
    let report = deliver_pending(db.database(), Some(&apple)).await.unwrap();
    assert_eq!((report.sent, report.retrying), (0, 1));
    let state = push_state(&db, id).await;
    assert!(!state.pushed);
    let sent_to: Vec<Uuid> = sqlx::query_scalar!(
        "SELECT push_sent_sessions FROM core.notifications WHERE id = $1",
        id
    )
    .fetch_one(db.superuser())
    .await
    .unwrap();
    assert_eq!(sent_to, [phone]);

    // Apple is back: only the tablet gets it now, and it counts as sent.
    apple.answer(&token(8), PushOutcome::Sent);
    let mut tx = db.system().begin().await.unwrap();
    sqlx::query!(
        "UPDATE core.notifications SET push_retry_at = now() WHERE id = $1",
        id
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let report = deliver_pending(db.database(), Some(&apple)).await.unwrap();
    assert_eq!(report.sent, 1);
    let to = |t: String| apple.sent().iter().filter(|p| p.device_token == t).count();
    assert_eq!((to(token(7)), to(token(8))), (1, 2));
    let state = push_state(&db, id).await;
    assert_eq!((state.result.as_deref(), state.attempts), (Some("sent"), 2));
    let sent_to: Vec<Uuid> = sqlx::query_scalar!(
        "SELECT push_sent_sessions FROM core.notifications WHERE id = $1",
        id
    )
    .fetch_one(db.superuser())
    .await
    .unwrap();
    assert_eq!(sent_to, [phone, tablet]);
}

#[tokio::test]
async fn without_push_configured_notifications_are_marked_skipped() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    db.device(alice.id, &token(7)).await;
    let id = notify(&db, alice.id, &NewNotification::new("demo.hello", "Hello"))
        .await
        .unwrap();
    let report = deliver_pending(db.database(), None).await.unwrap();
    assert_eq!(report.skipped, 1);
    let state = push_state(&db, id).await;
    assert_eq!(
        (state.result.as_deref(), state.pushed),
        (Some("skipped"), true)
    );
}
