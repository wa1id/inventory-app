//! The outbox against a real database: who may write which events, the
//! dispatcher's fan-out to subscriptions, and the live stream's filter
//! agreeing with the read policy.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use thuis_kernel::acting::SYSTEM_USER_ID;
use thuis_kernel::events::{
    self, Access, DELIVER_JOB, Event, NewEvent, Subscription, Subscriptions, dispatch_pending,
};
use thuis_kernel::jobs::JobContext;
use thuis_kernel::module::{ModuleInfo, RegistryInfo};
use thuis_kernel::{Error, SpaceRole};
use thuis_testkit::TestDb;
use uuid::Uuid;

async fn emit_as(
    db: &TestDb,
    user: Uuid,
    admin: bool,
    event: &NewEvent<'_>,
) -> Result<Uuid, Error> {
    let mut tx = db.scoped(user, admin).begin().await.unwrap();
    let id = events::emit(&mut tx, event).await?;
    tx.commit().await.unwrap();
    Ok(id)
}

#[tokio::test]
async fn people_emit_only_into_spaces_they_write_and_to_themselves() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let walid = db.admin("Walid").await;
    let kitchen = db.shared_space("Kitchen").await;
    db.add_member(kitchen, alice.id, SpaceRole::Editor, None)
        .await;
    db.add_member(kitchen, bob.id, SpaceRole::Viewer, None)
        .await;
    let created = |space| {
        NewEvent::new("demo.note.created")
            .in_space(space)
            .about("demo.note", Uuid::now_v7())
            .payload(serde_json::json!({ "title": "Milk" }))
    };

    let id = emit_as(&db, alice.id, false, &created(kitchen))
        .await
        .unwrap();
    let actor: Option<Uuid> =
        sqlx::query_scalar!("SELECT actor_id FROM core.events WHERE id = $1", id)
            .fetch_one(db.superuser())
            .await
            .unwrap();
    assert_eq!(actor, Some(alice.id));
    // A viewer, or someone outside the space, cannot.
    for (who, space) in [(bob.id, kitchen), (bob.id, alice.personal_space)] {
        let err = emit_as(&db, who, false, &created(space)).await.unwrap_err();
        assert!(matches!(err, Error::Forbidden(_)), "{err:?}");
    }
    // Nobody but the admin addresses someone else, or writes without a space.
    let to_bob = NewEvent::new("demo.note.shared")
        .in_space(kitchen)
        .for_person(bob.id);
    assert!(emit_as(&db, alice.id, false, &to_bob).await.is_err());
    assert!(emit_as(&db, walid.id, true, &to_bob).await.is_ok());
    let household = NewEvent::new("demo.household.changed");
    assert!(emit_as(&db, alice.id, false, &household).await.is_err());
    assert!(emit_as(&db, walid.id, true, &household).await.is_ok());
    // To yourself is fine without a space (another screen of yours).
    let to_self = NewEvent::new("demo.prefs.changed").for_person(alice.id);
    assert!(emit_as(&db, alice.id, false, &to_self).await.is_ok());
    // A malformed type is a bug.
    assert!(matches!(
        emit_as(
            &db,
            alice.id,
            false,
            &NewEvent::new("Created").in_space(kitchen)
        )
        .await,
        Err(Error::Internal(_))
    ));
    // Payloads stay small.
    let big = NewEvent::new("demo.note.created")
        .in_space(kitchen)
        .payload(serde_json::json!({ "text": "x".repeat(9000) }));
    assert!(emit_as(&db, alice.id, false, &big).await.is_err());
}

#[tokio::test]
async fn the_stream_filter_lets_through_exactly_what_the_read_policy_does() {
    let db = TestDb::new().await;
    let walid = db.admin("Walid").await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let carol = db.user("Carol").await;
    let kitchen = db.shared_space("Kitchen").await;
    let attic = db.shared_space("Attic").await;
    let gone = db.shared_space("Gone").await;
    let soon = chrono::Utc::now() + chrono::Duration::hours(1);
    let past = chrono::Utc::now() - chrono::Duration::hours(1);
    db.add_member(kitchen, alice.id, SpaceRole::Editor, None)
        .await;
    db.add_member(kitchen, bob.id, SpaceRole::Viewer, Some(soon))
        .await;
    db.add_member(attic, bob.id, SpaceRole::Editor, Some(past))
        .await;
    db.add_member(gone, carol.id, SpaceRole::Owner, None).await;
    sqlx::query!(
        "UPDATE core.spaces SET deleted_at = now() WHERE id = $1",
        gone
    )
    .execute(db.superuser())
    .await
    .unwrap();

    let people = [walid, alice, bob, carol];
    let spaces: Vec<Option<Uuid>> = [kitchen, attic, gone]
        .into_iter()
        .chain(people.iter().map(|p| p.personal_space))
        .map(Some)
        .chain([None])
        .collect();
    let recipients: Vec<Option<Uuid>> = people.iter().map(|p| Some(p.id)).chain([None]).collect();
    for space in &spaces {
        for recipient in &recipients {
            sqlx::query!(
                "INSERT INTO core.events (type, space_id, recipient_id) VALUES ('demo.x.y', $1, $2)",
                *space,
                *recipient,
            )
            .execute(db.superuser())
            .await
            .unwrap();
        }
    }
    let all: Vec<Event> = sqlx::query_as!(
        Event,
        r#"SELECT id, type AS event_type, space_id, entity, entity_id, actor_id, recipient_id, at, payload
           FROM core.events ORDER BY id"#
    )
    .fetch_all(db.superuser())
    .await
    .unwrap();
    assert_eq!(all.len(), spaces.len() * recipients.len());

    for person in people {
        let is_admin = person.id == walid.id;
        let mut tx = db.scoped(person.id, is_admin).begin().await.unwrap();
        let by_policy: BTreeSet<Uuid> = sqlx::query_scalar!("SELECT id FROM core.events")
            .fetch_all(&mut *tx)
            .await
            .unwrap()
            .into_iter()
            .collect();
        drop(tx);
        let access = Access::load(db.database(), person.id, None)
            .await
            .unwrap()
            .unwrap();
        let by_filter: BTreeSet<Uuid> = all
            .iter()
            .filter(|e| access.allows(e))
            .map(|e| e.id)
            .collect();
        assert_eq!(by_filter, by_policy, "for person {}", person.id);
        assert!(!by_filter.is_empty());
    }

    // Disabled people and revoked sessions get nothing at all.
    let token = db.session(alice.id).await;
    let _ = token;
    let session: Uuid =
        sqlx::query_scalar!("SELECT id FROM core.sessions WHERE user_id = $1", alice.id)
            .fetch_one(db.superuser())
            .await
            .unwrap();
    assert!(
        Access::load(db.database(), alice.id, Some(session))
            .await
            .unwrap()
            .is_some()
    );
    db.revoke_sessions(alice.id).await;
    assert!(
        Access::load(db.database(), alice.id, Some(session))
            .await
            .unwrap()
            .is_none()
    );
    sqlx::query!(
        "UPDATE core.users SET status = 'disabled' WHERE id = $1",
        bob.id
    )
    .execute(db.superuser())
    .await
    .unwrap();
    assert!(
        Access::load(db.database(), bob.id, None)
            .await
            .unwrap()
            .is_none()
    );
}

fn subscriptions() -> Subscriptions {
    let ok = |_cx: JobContext, _event: Event| async { Ok(()) };
    Subscriptions::from_registry(&RegistryInfo {
        modules: vec![ModuleInfo {
            key: "returns",
            permissions: &[],
            jobs: Vec::new(),
            subscriptions: vec![
                Subscription::new("inventory.item.*", ok),
                Subscription::new("inventory.item.deleted", ok)
                    .named("unlink")
                    .max_attempts(3),
            ],
        }],
    })
    .unwrap()
}

/// (subscription, event, space, created by, max attempts) of a delivery job.
type Delivery = (String, Uuid, Option<Uuid>, Option<Uuid>, i32);

#[tokio::test]
async fn the_dispatcher_queues_one_delivery_per_matching_subscription_once() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let subs = subscriptions();
    let deleted = emit_as(
        &db,
        alice.id,
        false,
        &NewEvent::new("inventory.item.deleted")
            .in_space(alice.personal_space)
            .about("inventory.item", Uuid::now_v7()),
    )
    .await
    .unwrap();
    let mut tx = db.system().begin().await.unwrap();
    let by_kernel = events::emit(&mut tx, &NewEvent::new("inventory.item.created"))
        .await
        .unwrap();
    events::emit(&mut tx, &NewEvent::new("inventory.items.reindexed"))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(dispatch_pending(db.database(), &subs).await.unwrap(), 3);
    assert_eq!(dispatch_pending(db.database(), &subs).await.unwrap(), 0);
    let jobs = sqlx::query!(
        r#"SELECT kind, unique_key AS "key!", space_id, created_by, max_attempts,
                  payload ->> 'subscription' AS "subscription!",
                  (payload -> 'event' ->> 'id')::uuid AS "event!"
           FROM core.jobs ORDER BY unique_key"#
    )
    .fetch_all(db.superuser())
    .await
    .unwrap();
    let mut got: Vec<Delivery> = jobs
        .iter()
        .map(|j| {
            assert_eq!(j.kind, DELIVER_JOB);
            assert_eq!(j.key, format!("{}/{}", j.event, j.subscription));
            (
                j.subscription.clone(),
                j.event,
                j.space_id,
                j.created_by,
                j.max_attempts,
            )
        })
        .collect();
    got.sort();
    let mut want = vec![
        (
            "returns/inventory.item.*".to_owned(),
            deleted,
            Some(alice.personal_space),
            Some(alice.id),
            10,
        ),
        (
            "returns/unlink".to_owned(),
            deleted,
            Some(alice.personal_space),
            Some(alice.id),
            3,
        ),
        (
            "returns/inventory.item.*".to_owned(),
            by_kernel,
            None,
            Some(SYSTEM_USER_ID),
            10,
        ),
    ];
    want.sort();
    assert_eq!(got, want);

    // Dispatched again (a crash between commit and ack cannot happen, but an
    // operator may reset it): no second delivery while one waits.
    let mut tx = db.system().begin().await.unwrap();
    sqlx::query!(
        "UPDATE core.events SET dispatched_at = NULL WHERE id = $1",
        deleted
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(dispatch_pending(db.database(), &subs).await.unwrap(), 1);
    let count: i64 = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.jobs"#)
        .fetch_one(db.superuser())
        .await
        .unwrap();
    assert_eq!(count, 3);
}

#[test]
fn subscriptions_are_checked_when_modules_register() {
    let ok = |_cx: JobContext, _event: Event| async { Ok(()) };
    let module = |subscriptions| RegistryInfo {
        modules: vec![ModuleInfo {
            key: "returns",
            permissions: &[],
            jobs: Vec::new(),
            subscriptions,
        }],
    };
    assert!(
        Subscriptions::from_registry(&module(vec![Subscription::new("inventory", ok)])).is_err()
    );
    assert!(
        Subscriptions::from_registry(&module(vec![Subscription::new("inventory.*.x", ok)]))
            .is_err()
    );
    assert!(
        Subscriptions::from_registry(&module(vec![
            Subscription::new("inventory.item.deleted", ok),
            Subscription::new("inventory.item.deleted", ok),
        ]))
        .is_err(),
        "the same name twice"
    );
    assert!(
        Subscriptions::from_registry(&module(vec![
            Subscription::new("inventory.item.deleted", ok).max_attempts(0)
        ]))
        .is_err()
    );
}
