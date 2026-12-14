//! The events area over HTTP: the live stream (isolation, losing access,
//! resuming, the per-person cap), notifications, the admin's job screens,
//! and a module's subscription running end to end.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use futures_util::FutureExt;
use http::{Method, Request, StatusCode, header};
use serde_json::Value;
use thuis_api::AppState;
use thuis_kernel::events::{self, Event, NewEvent, Subscription};
use thuis_kernel::jobs::{self, Enqueued, JobContext, NewJob};
use thuis_kernel::notifications::{self, NewNotification};
use thuis_kernel::{ClientEntry, ManifestContext, Module, ModuleRegistry, Permission, SpaceRole};
use thuis_testkit::TestApp;
use thuis_testkit::areas::events::{BACKGROUND, SseReader, eventually};
use utoipa_axum::router::OpenApiRouter;
use uuid::Uuid;

const SHORT: Duration = Duration::from_secs(2);

fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[tokio::test]
async fn people_receive_events_of_their_spaces_and_nothing_else() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let kitchen = app.db.shared_space("Kitchen").await;
    app.db
        .add_member(kitchen, alice.id, SpaceRole::Viewer, None)
        .await;
    let alice_token = app.db.session(alice.id).await;
    let bob_token = app.db.session(bob.id).await;
    let mut alices = SseReader::open(&app, &alice_token, None).await;
    let mut bobs = SseReader::open(&app, &bob_token, None).await;

    let hello = alices.next_frame(SHORT).await.expect("a first frame");
    assert_eq!(hello.comments, ["connected"]);
    assert_eq!(hello.retry, Some(3000));

    let in_kitchen = app
        .db
        .insert_event("demo.note.created", Some(kitchen))
        .await;
    let for_bob = app
        .db
        .insert_event("demo.note.created", Some(bob.personal_space))
        .await;
    let frame = alices
        .next_event(BACKGROUND)
        .await
        .expect("the kitchen event");
    assert_eq!(frame.id, Some(in_kitchen.to_string()));
    assert_eq!(frame.event.as_deref(), Some("demo.note.created"));
    let data = frame.json();
    assert_eq!(data["type"], "demo.note.created");
    assert_eq!(data["space_id"], kitchen.to_string());
    // Bob's first event is his own: the kitchen's was never sent to him.
    let frame = bobs.next_event(BACKGROUND).await.expect("Bob's event");
    assert_eq!(frame.id, Some(for_bob.to_string()));
    assert!(
        alices
            .events_within(Duration::from_millis(500))
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn losing_access_mid_stream_stops_delivery() {
    let app = TestApp::with_modules_and_env(
        ModuleRegistry::new(),
        env(&[("THUIS_SSE_REFRESH_SECONDS", "1")]),
    )
    .await;
    let alice = app.db.user("Alice").await;
    let kitchen = app.db.shared_space("Kitchen").await;
    app.db
        .add_member(kitchen, alice.id, SpaceRole::Editor, None)
        .await;
    let token = app.db.session(alice.id).await;
    let mut stream = SseReader::open(&app, &token, None).await;

    let first = app
        .db
        .insert_event("demo.note.created", Some(kitchen))
        .await;
    let frame = stream.next_event(BACKGROUND).await.expect("while a member");
    assert_eq!(frame.id, Some(first.to_string()));

    // Removed from the kitchen (no event about it): within a refresh, the
    // kitchen's events stop.
    sqlx::query("DELETE FROM core.space_members WHERE space_id = $1 AND user_id = $2")
        .bind(kitchen)
        .bind(alice.id)
        .execute(app.db.superuser())
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    app.db
        .insert_event("demo.note.created", Some(kitchen))
        .await;
    let own = app
        .db
        .insert_event("demo.note.created", Some(alice.personal_space))
        .await;
    let frame = stream.next_event(BACKGROUND).await.expect("her own event");
    assert_eq!(frame.id, Some(own.to_string()));

    // Signed out everywhere: the stream says so and ends.
    app.db.revoke_sessions(alice.id).await;
    let closed = stream
        .next_event(Duration::from_secs(5))
        .await
        .expect("closed");
    assert_eq!(closed.event.as_deref(), Some("closed"));
    assert_eq!(closed.json()["reason"], "access_lost");
    assert!(stream.next_frame(SHORT).await.is_none(), "the stream ended");
    // And cannot be opened again with that session.
    let again = app.get_as("/api/v1/events", &token).await;
    assert_eq!(again.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn revoking_or_deactivating_ends_open_streams_at_once() {
    // The default refresh (30 s): only the access events can end these
    // streams within the few seconds this waits.
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let bob = app.db.user("Bob").await;
    let carol = app.db.user("Carol").await;
    let home = app.db.shared_space("Home").await;
    for person in [bob.id, carol.id] {
        app.db
            .add_member(home, person, SpaceRole::Editor, None)
            .await;
    }
    let admin_token = app.db.session(walid.id).await;
    let bob_phone = app.db.session(bob.id).await;
    let bob_laptop = app.db.session(bob.id).await;
    let carol_token = app.db.session(carol.id).await;
    let mut phone = SseReader::open(&app, &bob_phone, None).await;
    let mut laptop = SseReader::open(&app, &bob_laptop, None).await;
    let mut carols = SseReader::open(&app, &carol_token, None).await;
    let first = app.db.insert_event("demo.note.created", Some(home)).await;
    for stream in [&mut phone, &mut laptop, &mut carols] {
        let frame = stream
            .next_event(BACKGROUND)
            .await
            .expect("while signed in");
        assert_eq!(frame.id, Some(first.to_string()));
    }

    // "Sign out this device": the phone's stream ends now, not within 30 s.
    let phone_session = app.db.session_id_of(&bob_phone).await;
    let revoked = app
        .send(
            Method::DELETE,
            &format!("/api/v1/sessions/{phone_session}"),
            Some(&admin_token),
            None::<&()>,
        )
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT, "{}", revoked.text());
    let closed = phone
        .next_event(Duration::from_secs(5))
        .await
        .expect("closed");
    assert_eq!(closed.event.as_deref(), Some("closed"));
    assert_eq!(closed.json()["reason"], "access_lost");
    // The laptop stays signed in; it hears that a device was signed out.
    let told = laptop.next_event(BACKGROUND).await.expect("the revoke");
    assert_eq!(told.event.as_deref(), Some("identity.session_revoked"));
    let later = app.db.insert_event("demo.note.created", Some(home)).await;
    let frame = laptop.next_event(BACKGROUND).await.expect("still live");
    assert_eq!(frame.id, Some(later.to_string()));
    assert!(phone.next_frame(SHORT).await.is_none(), "the phone's ended");

    // Deactivating Carol ends her stream at once as well.
    let carol_off = app
        .send(
            Method::POST,
            &format!("/api/v1/people/{}/deactivate", carol.id),
            Some(&admin_token),
            None::<&()>,
        )
        .await;
    assert_eq!(carol_off.status, StatusCode::OK, "{}", carol_off.text());
    let mut ended = None;
    for _ in 0..3 {
        match carols.next_event(Duration::from_secs(5)).await {
            Some(frame) if frame.event.as_deref() == Some("closed") => {
                ended = Some(frame);
                break;
            }
            // The note sent before the deactivation.
            Some(_) => {}
            None => break,
        }
    }
    let ended = ended.expect("Carol's stream closed");
    assert_eq!(ended.json()["reason"], "access_lost");
}

#[tokio::test]
async fn reconnecting_with_last_event_id_replays_what_was_missed() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let token = app.db.session(alice.id).await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        ids.push(
            app.db
                .insert_event("demo.note.created", Some(alice.personal_space))
                .await,
        );
    }
    // Someone else's event in between is not replayed.
    let bob = app.db.user("Bob").await;
    app.db
        .insert_event("demo.note.created", Some(bob.personal_space))
        .await;
    let last = ids[2];
    eventually("dispatch", BACKGROUND, || app.db.is_dispatched(last)).await;

    let mut stream = SseReader::open(&app, &token, Some(&ids[0].to_string())).await;
    let replayed: Vec<String> = stream
        .events_within(Duration::from_secs(1))
        .await
        .into_iter()
        .filter_map(|f| f.id)
        .collect();
    assert_eq!(replayed, [ids[1].to_string(), ids[2].to_string()]);

    // The query parameter works the same, for clients without the header.
    let response = app
        .request_stream(
            Request::get(format!("/api/v1/events?last_event_id={}", ids[1]))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut by_query = SseReader::new(response);
    let frame = by_query.next_event(SHORT).await.unwrap();
    assert_eq!(frame.id, Some(ids[2].to_string()));

    let bad = app
        .request(
            Request::get("/api/v1/events")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header("last-event-id", "yesterday")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(
        bad.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        bad.text()
    );
}

#[tokio::test]
async fn a_person_has_a_few_streams_at_most_and_the_oldest_makes_way() {
    let app = TestApp::with_modules_and_env(
        ModuleRegistry::new(),
        env(&[("THUIS_SSE_MAX_STREAMS_PER_PERSON", "2")]),
    )
    .await;
    let alice = app.db.user("Alice").await;
    let phone = app.db.session(alice.id).await;
    let laptop = app.db.session(alice.id).await;
    let mut first = SseReader::open(&app, &phone, None).await;
    let mut second = SseReader::open(&app, &laptop, None).await;
    let mut third = SseReader::open(&app, &phone, None).await;
    let closed = first.next_event(SHORT).await.expect("the oldest closes");
    assert_eq!(closed.event.as_deref(), Some("closed"));
    assert_eq!(closed.json()["reason"], "replaced");

    let id = app
        .db
        .insert_event("demo.note.created", Some(alice.personal_space))
        .await;
    for stream in [&mut second, &mut third] {
        let frame = stream.next_event(BACKGROUND).await.expect("still open");
        assert_eq!(frame.id, Some(id.to_string()));
    }
}

#[tokio::test]
async fn agents_have_no_stream_and_no_notifications() {
    let app = TestApp::new().await;
    let printer = app.db.user("Printer").await;
    let token = app.db.agent_session(printer.id, &["printing.agent"]).await;
    for path in [
        "/api/v1/events",
        "/api/v1/notifications",
        "/api/v1/notifications/unread-count",
    ] {
        let response = app.get_as(path, &token).await;
        assert_eq!(response.status, StatusCode::FORBIDDEN, "{path}");
    }
    assert_eq!(
        app.get("/api/v1/events").await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn notifications_are_listed_counted_marked_read_and_announced() {
    let app = TestApp::new().await;
    let alice = app.db.user("Alice").await;
    let bob = app.db.user("Bob").await;
    let alice_token = app.db.session(alice.id).await;
    let bob_token = app.db.session(bob.id).await;
    let mut alices = SseReader::open(&app, &alice_token, None).await;
    let mut bobs = SseReader::open(&app, &bob_token, None).await;

    let mut tx = app.db.system().begin().await.unwrap();
    let id = notifications::notify(
        &mut tx,
        alice.id,
        &NewNotification::new("returns.drop_off_due", "Parcel to drop off")
            .body("The parcel for Zalando goes back today.")
            .loc_args(["Zalando"]),
    )
    .await
    .unwrap()
    .unwrap();
    tx.commit().await.unwrap();

    // Her screens hear about it at once; Bob's do not.
    let frame = alices.next_event(BACKGROUND).await.expect("announced");
    assert_eq!(frame.event.as_deref(), Some("notification.created"));
    assert_eq!(frame.json()["payload"]["id"], id.to_string());
    assert_eq!(frame.json()["recipient_id"], alice.id.to_string());

    let list = app.get_as("/api/v1/notifications", &alice_token).await;
    assert_eq!(list.status, StatusCode::OK);
    let body = list.value();
    assert_eq!(body["items"][0]["id"], id.to_string());
    assert_eq!(body["items"][0]["kind"], "returns.drop_off_due");
    assert_eq!(body["items"][0]["loc_args"], serde_json::json!(["Zalando"]));
    assert_eq!(body["items"][0]["read_at"], Value::Null);
    let count = app
        .get_as("/api/v1/notifications/unread-count", &alice_token)
        .await;
    assert_eq!(count.value()["unread"], 1);
    assert_eq!(
        app.get_as("/api/v1/notifications", &bob_token)
            .await
            .value()["items"],
        serde_json::json!([])
    );

    let path = format!("/api/v1/notifications/{id}/read");
    let by_bob = app
        .send::<()>(Method::POST, &path, Some(&bob_token), None)
        .await;
    assert_eq!(by_bob.status, StatusCode::NOT_FOUND);
    let read = app
        .send::<()>(Method::POST, &path, Some(&alice_token), None)
        .await;
    assert_eq!(read.status, StatusCode::NO_CONTENT, "{}", read.text());
    let frame = alices.next_event(BACKGROUND).await.expect("read elsewhere");
    assert_eq!(frame.event.as_deref(), Some("notification.read"));
    let unread = app
        .get_as("/api/v1/notifications?unread=true", &alice_token)
        .await;
    assert_eq!(unread.value()["items"], serde_json::json!([]));
    let all = app
        .send::<()>(
            Method::POST,
            "/api/v1/notifications/read-all",
            Some(&alice_token),
            None,
        )
        .await;
    assert_eq!(all.value()["marked"], 0);
    assert!(
        bobs.events_within(Duration::from_millis(500))
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn only_the_admin_sees_retries_and_cancels_jobs() {
    let app = TestApp::new().await;
    let walid = app.db.admin("Walid").await;
    let alice = app.db.user("Alice").await;
    let admin = app.db.session(walid.id).await;
    let member = app.db.session(alice.id).await;
    let mut tx = app.db.system().begin().await.unwrap();
    let Enqueued::Queued(id) = jobs::enqueue(
        &mut tx,
        &NewJob::new("demo.later").run_at(chrono::Utc::now() + chrono::Duration::days(1)),
    )
    .await
    .unwrap() else {
        panic!("not queued")
    };
    tx.commit().await.unwrap();

    for (method, path) in [
        (Method::GET, "/api/v1/jobs".to_owned()),
        (Method::GET, format!("/api/v1/jobs/{id}")),
        (Method::POST, format!("/api/v1/jobs/{id}/retry")),
        (Method::POST, format!("/api/v1/jobs/{id}/cancel")),
    ] {
        let response = app.send::<()>(method, &path, Some(&member), None).await;
        assert_eq!(response.status, StatusCode::FORBIDDEN, "{path}");
    }

    let list = app
        .get_as("/api/v1/jobs?status=queued&kind=demo.later", &admin)
        .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.text());
    assert_eq!(list.value()["items"][0]["id"], id.to_string());
    let one = app.get_as(&format!("/api/v1/jobs/{id}"), &admin).await;
    assert_eq!(one.value()["status"], "queued");
    assert_eq!(
        app.get_as(&format!("/api/v1/jobs/{}", Uuid::now_v7()), &admin)
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let retry = app
        .send::<()>(
            Method::POST,
            &format!("/api/v1/jobs/{id}/retry"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(retry.status, StatusCode::CONFLICT);
    let cancel = app
        .send::<()>(
            Method::POST,
            &format!("/api/v1/jobs/{id}/cancel"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(cancel.status, StatusCode::OK, "{}", cancel.text());
    assert_eq!(cancel.value()["status"], "cancelled");
    let again = app
        .send::<()>(
            Method::POST,
            &format!("/api/v1/jobs/{id}/cancel"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    let retried = app
        .send::<()>(
            Method::POST,
            &format!("/api/v1/jobs/{id}/retry"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(retried.status, StatusCode::OK);
    assert_eq!(retried.value()["status"], "queued");
    let bad = app.get_as("/api/v1/jobs?status=sleeping", &admin).await;
    assert_eq!(
        bad.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{}",
        bad.text()
    );
}

/// A module that reacts to `demo.note.created` and runs a daily job.
struct Probe {
    seen: Arc<Mutex<Vec<(Uuid, Uuid)>>>,
}

impl Module<AppState> for Probe {
    fn key(&self) -> &'static str {
        "probe"
    }

    fn permissions(&self) -> &'static [Permission] {
        &[]
    }

    fn routes(&self) -> OpenApiRouter<AppState> {
        OpenApiRouter::new()
    }

    fn jobs(&self) -> Vec<jobs::JobSpec> {
        vec![
            jobs::JobSpec::new("probe.daily", |_cx: JobContext| async { Ok(()) })
                .schedule("0 6 * * *"),
        ]
    }

    fn subscriptions(&self) -> Vec<Subscription> {
        let seen = self.seen.clone();
        vec![Subscription::new(
            "demo.note.*",
            move |cx: JobContext, event: Event| {
                let seen = seen.clone();
                async move {
                    seen.lock().unwrap().push((event.id, cx.acting_as()));
                    Ok(())
                }
            },
        )]
    }

    fn manifest(&self, _cx: &ManifestContext<'_>) -> ClientEntry {
        ClientEntry {
            key: String::new(),
            title: "Probe".into(),
            icon: "eye".into(),
            order: 1,
            home_card: false,
        }
    }
}

#[tokio::test]
async fn a_modules_subscription_runs_as_the_person_who_caused_the_event() {
    let seen: Arc<Mutex<Vec<(Uuid, Uuid)>>> = Arc::default();
    let modules = ModuleRegistry::new()
        .register(Probe { seen: seen.clone() })
        .unwrap();
    let app = TestApp::with_modules(modules).await;
    let alice = app.db.user("Alice").await;
    let mut tx = app.db.scoped(alice.id, false).begin().await.unwrap();
    let id = events::emit(
        &mut tx,
        &NewEvent::new("demo.note.created").in_space(alice.personal_space),
    )
    .await
    .unwrap();
    events::emit(
        &mut tx,
        &NewEvent::new("demo.list.created").in_space(alice.personal_space),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    eventually("the subscription ran", BACKGROUND, || {
        let seen = seen.clone();
        async move { !seen.lock().unwrap().is_empty() }
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(*seen.lock().unwrap(), vec![(id, alice.id)]);
    // The delivery job succeeded; the schedule is materialised.
    let jobs: Vec<(String, String)> =
        sqlx::query_as("SELECT kind, status FROM core.jobs ORDER BY kind")
            .fetch_all(app.db.superuser())
            .await
            .unwrap();
    assert!(
        jobs.contains(&("events.deliver".into(), "succeeded".into())),
        "{jobs:?}"
    );
    assert!(
        jobs.contains(&("probe.daily".into(), "queued".into())),
        "{jobs:?}"
    );
}

#[tokio::test]
async fn a_module_job_kind_must_carry_its_key() {
    struct Sloppy;
    impl Module<AppState> for Sloppy {
        fn key(&self) -> &'static str {
            "sloppy"
        }
        fn permissions(&self) -> &'static [Permission] {
            &[]
        }
        fn routes(&self) -> OpenApiRouter<AppState> {
            OpenApiRouter::new()
        }
        fn jobs(&self) -> Vec<jobs::JobSpec> {
            vec![jobs::JobSpec::new("cleanup", |_cx: JobContext| async {
                Ok(())
            })]
        }
        fn manifest(&self, _cx: &ManifestContext<'_>) -> ClientEntry {
            ClientEntry {
                key: String::new(),
                title: "Sloppy".into(),
                icon: "xmark".into(),
                order: 1,
                home_card: false,
            }
        }
    }
    let modules = ModuleRegistry::new().register(Sloppy).unwrap();
    let started = AssertUnwindSafe(TestApp::with_modules(modules))
        .catch_unwind()
        .await;
    assert!(started.is_err(), "start-up refuses it");
}
