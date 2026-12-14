//! The job queue against a real database: retries with backoff, failures,
//! unique keys, leases and crash recovery, concurrent workers, cancellation,
//! schedules and the admin's retry.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use thuis_kernel::acting::SYSTEM_USER_ID;
use thuis_kernel::jobs::{
    self, Cancelled, Enqueued, JobContext, JobRegistry, JobSpec, JobStatus, NewJob, Worker,
};
use thuis_kernel::{Error, SharedClock, SystemClock};
use thuis_testkit::TestDb;
use uuid::Uuid;

fn clock() -> SharedClock {
    Arc::new(SystemClock)
}

fn worker(db: &TestDb, registry: &JobRegistry, name: &str) -> Worker {
    Worker::new(db.database().clone(), registry.clone(), clock(), name)
}

struct Row {
    status: String,
    attempts: i32,
    last_error: Option<String>,
    delay: f64,
}

async fn row(db: &TestDb, id: Uuid) -> Row {
    let r = sqlx::query!(
        r#"SELECT status, attempts, last_error,
                  EXTRACT(EPOCH FROM run_at - now())::float8 AS "delay!"
           FROM core.jobs WHERE id = $1"#,
        id
    )
    .fetch_one(db.superuser())
    .await
    .unwrap();
    Row {
        status: r.status,
        attempts: r.attempts,
        last_error: r.last_error,
        delay: r.delay,
    }
}

/// Runs `sql` (binding `id`) as the kernel: the job guard lets only the
/// system context rewrite jobs, superuser or not.
async fn as_kernel(db: &TestDb, sql: &'static str, id: Option<Uuid>) {
    let mut tx = db.system().begin().await.unwrap();
    sqlx::query(sql).bind(id).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}

async fn make_due(db: &TestDb, id: Uuid) {
    as_kernel(
        db,
        "UPDATE core.jobs SET run_at = now() WHERE id = $1",
        Some(id),
    )
    .await;
}

async fn enqueue_system(db: &TestDb, job: &NewJob<'_>) -> Uuid {
    let mut tx = db.system().begin().await.unwrap();
    let Enqueued::Queued(id) = jobs::enqueue(&mut tx, job).await.unwrap() else {
        panic!("not queued");
    };
    tx.commit().await.unwrap();
    id
}

#[tokio::test]
async fn failures_retry_with_backoff_then_fail_for_good() {
    let db = TestDb::new().await;
    let runs = Arc::new(AtomicU32::new(0));
    let counter = runs.clone();
    let registry = JobRegistry::new([JobSpec::new("demo.flaky", move |cx: JobContext| {
        let counter = counter.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            assert_eq!(cx.max_attempts(), 3);
            Err(Error::Unavailable(format!(
                "printer offline (attempt {})",
                cx.attempt()
            )))
        }
    })])
    .unwrap();
    let w = worker(&db, &registry, "w1");
    let id = enqueue_system(&db, &NewJob::new("demo.flaky").max_attempts(3)).await;

    let first = w.run_once().await.unwrap().unwrap();
    assert_eq!((first.job_id, first.attempt), (id, 1));
    assert_eq!(first.status, Some(JobStatus::Queued));
    let after_one = row(&db, id).await;
    assert_eq!(
        (after_one.status.as_str(), after_one.attempts),
        ("queued", 1)
    );
    assert_eq!(
        after_one.last_error.as_deref(),
        Some("printer offline (attempt 1)")
    );
    // 10 s with jitter: somewhere in [5, 10] s from now.
    assert!(
        (4.0..=10.5).contains(&after_one.delay),
        "{}",
        after_one.delay
    );
    // Not due yet: nothing to run.
    assert!(w.run_once().await.unwrap().is_none());

    make_due(&db, id).await;
    w.run_once().await.unwrap().unwrap();
    let after_two = row(&db, id).await;
    assert_eq!(after_two.attempts, 2);
    assert!(
        (9.0..=20.5).contains(&after_two.delay),
        "{}",
        after_two.delay
    );

    make_due(&db, id).await;
    let last = w.run_once().await.unwrap().unwrap();
    assert_eq!(last.status, Some(JobStatus::Failed));
    let failed = row(&db, id).await;
    assert_eq!((failed.status.as_str(), failed.attempts), ("failed", 3));
    assert_eq!(runs.load(Ordering::SeqCst), 3);

    // The admin sees it and runs it again with fresh attempts.
    let listed = jobs::list_jobs(
        db.database(),
        &jobs::JobFilter {
            status: Some(JobStatus::Failed),
            kind: None,
        },
        &thuis_kernel::PageQuery::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        listed.items.iter().map(|j| j.id).collect::<Vec<_>>(),
        vec![id]
    );
    let retried = jobs::retry_job(db.database(), id).await.unwrap();
    assert_eq!((retried.status, retried.attempts), (JobStatus::Queued, 0));
    assert!(matches!(
        jobs::retry_job(db.database(), id).await,
        Err(Error::Conflict(_))
    ));
}

#[tokio::test]
async fn errors_that_cannot_improve_fail_at_once() {
    let db = TestDb::new().await;
    let registry = JobRegistry::new([
        JobSpec::new("demo.bad_input", |cx: JobContext| async move {
            #[derive(serde::Deserialize)]
            struct Input {
                #[allow(dead_code)]
                case_id: Uuid,
            }
            let _input: Input = cx.payload()?;
            Ok(())
        }),
        JobSpec::new("demo.panics", |_cx: JobContext| async move {
            panic!("bug in a handler");
        }),
    ])
    .unwrap();
    let w = worker(&db, &registry, "w1");
    let bad = enqueue_system(
        &db,
        &NewJob::new("demo.bad_input").payload(serde_json::json!({ "case": 1 })),
    )
    .await;
    let outcome = w.run_once().await.unwrap().unwrap();
    assert_eq!(
        (outcome.job_id, outcome.status),
        (bad, Some(JobStatus::Failed))
    );
    assert_eq!(row(&db, bad).await.attempts, 1);

    // A panic is a bug, not bad input: retried like other failures.
    let panics = enqueue_system(&db, &NewJob::new("demo.panics")).await;
    let outcome = w.run_once().await.unwrap().unwrap();
    assert_eq!(
        (outcome.job_id, outcome.status),
        (panics, Some(JobStatus::Queued))
    );
    assert_eq!(
        row(&db, panics).await.last_error.as_deref(),
        Some("the job panicked")
    );
}

#[tokio::test]
async fn unique_keys_dedupe_per_space_while_queued_or_running() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let as_alice = db.scoped(alice.id, false);
    let as_bob = db.scoped(bob.id, false);
    let job = |space: Uuid| {
        NewJob::new("demo.remind")
            .in_space(space)
            .unique_key("remind:case-1")
    };

    let mut tx = as_alice.begin().await.unwrap();
    let first = jobs::enqueue(&mut tx, &job(alice.personal_space))
        .await
        .unwrap();
    let again = jobs::enqueue(&mut tx, &job(alice.personal_space))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(matches!(first, Enqueued::Queued(_)));
    assert_eq!(again, Enqueued::Duplicate);

    // Another space has its own keys.
    let mut tx = as_bob.begin().await.unwrap();
    assert!(matches!(
        jobs::enqueue(&mut tx, &job(bob.personal_space))
            .await
            .unwrap(),
        Enqueued::Queued(_)
    ));
    // Not into Alice's space, whatever the key.
    let err = jobs::enqueue(
        &mut tx,
        &NewJob::new("demo.remind").in_space(alice.personal_space),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, Error::Forbidden(_)), "{err:?}");
    drop(tx);

    // Once it ran, the key is free again.
    let registry = JobRegistry::new([JobSpec::new("demo.remind", |_cx| async { Ok(()) })]).unwrap();
    let w = worker(&db, &registry, "w1");
    while w.run_once().await.unwrap().is_some() {}
    let mut tx = as_alice.begin().await.unwrap();
    assert!(matches!(
        jobs::enqueue(&mut tx, &job(alice.personal_space))
            .await
            .unwrap(),
        Enqueued::Queued(_)
    ));
    tx.commit().await.unwrap();

    // Queued as Alice, run as Alice.
    let creators: Vec<Option<Uuid>> = sqlx::query_scalar!(
        "SELECT created_by FROM core.jobs WHERE space_id = $1",
        alice.personal_space
    )
    .fetch_all(db.superuser())
    .await
    .unwrap();
    assert!(creators.iter().all(|c| *c == Some(alice.id)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_workers_run_each_job_exactly_once() {
    let db = TestDb::new().await;
    let runs: Arc<Mutex<HashMap<Uuid, u32>>> = Arc::default();
    let seen = runs.clone();
    let registry = JobRegistry::new([JobSpec::new("demo.count", move |cx: JobContext| {
        let seen = seen.clone();
        async move {
            *seen.lock().unwrap().entry(cx.id()).or_default() += 1;
            tokio::time::sleep(Duration::from_millis(5)).await;
            Ok(())
        }
    })])
    .unwrap();
    let mut ids = Vec::new();
    for _ in 0..40 {
        ids.push(enqueue_system(&db, &NewJob::new("demo.count")).await);
    }
    let mut handles = Vec::new();
    for n in 0..3 {
        let w = worker(&db, &registry, &format!("w{n}"));
        handles.push(tokio::spawn(async move {
            let mut done = 0;
            while w.run_once().await.unwrap().is_some() {
                done += 1;
            }
            done
        }));
    }
    let mut total = 0;
    for h in handles {
        total += h.await.unwrap();
    }
    assert_eq!(total, 40);
    let runs = runs.lock().unwrap().clone();
    assert_eq!(runs.len(), 40);
    assert!(runs.values().all(|n| *n == 1), "{runs:?}");
    let succeeded: i64 =
        sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.jobs WHERE status = 'succeeded'"#)
            .fetch_one(db.superuser())
            .await
            .unwrap();
    assert_eq!(succeeded, 40);
}

#[tokio::test]
async fn a_crashed_workers_job_is_recovered_when_its_lease_expires() {
    let db = TestDb::new().await;
    let registry = JobRegistry::new([JobSpec::new("demo.work", |_cx| async { Ok(()) })]).unwrap();
    let crashed = enqueue_system(&db, &NewJob::new("demo.work")).await;
    let cancelled = enqueue_system(&db, &NewJob::new("demo.work")).await;
    let exhausted = enqueue_system(&db, &NewJob::new("demo.work").max_attempts(1)).await;
    // A worker claimed them and died: leases ran out a minute ago.
    as_kernel(
        &db,
        "UPDATE core.jobs SET status = 'running', attempts = 1, locked_by = 'gone', \
         locked_until = now() - interval '1 minute', started_at = now() - interval '2 minutes', \
         cancel_requested_at = CASE WHEN id = $1 THEN now() END",
        Some(cancelled),
    )
    .await;
    // Nothing is claimable while they look taken.
    let w = worker(&db, &registry, "w1");
    assert!(w.run_once().await.unwrap().is_none());

    assert_eq!(jobs::requeue_expired(db.database()).await.unwrap(), 3);
    assert_eq!(row(&db, crashed).await.status, "queued");
    assert_eq!(row(&db, cancelled).await.status, "cancelled");
    assert_eq!(row(&db, exhausted).await.status, "failed");
    let outcome = w.run_once().await.unwrap().unwrap();
    assert_eq!((outcome.job_id, outcome.attempt), (crashed, 2));
    assert_eq!(outcome.status, Some(JobStatus::Succeeded));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_heartbeat_keeps_a_long_job_and_the_lease_guards_its_outcome() {
    let db = TestDb::new().await;
    let registry = JobRegistry::new([JobSpec::new("demo.slow", |_cx| async {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        Ok(())
    })])
    .unwrap();
    let id = enqueue_system(&db, &NewJob::new("demo.slow")).await;
    let w = worker(&db, &registry, "w1").with_lease(Duration::from_millis(600));
    let run = tokio::spawn(async move { w.run_once().await });
    // Recovery keeps looking while it runs: the heartbeat renews the lease.
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(jobs::requeue_expired(db.database()).await.unwrap(), 0);
    }
    let outcome = run.await.unwrap().unwrap().unwrap();
    assert_eq!(outcome.status, Some(JobStatus::Succeeded));
    assert_eq!(row(&db, id).await.status, "succeeded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_that_lost_its_lease_records_nothing() {
    let db = TestDb::new().await;
    let registry = JobRegistry::new([JobSpec::new("demo.slow", |_cx| async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        Ok(())
    })])
    .unwrap();
    let id = enqueue_system(&db, &NewJob::new("demo.slow")).await;
    let w = worker(&db, &registry, "w1").with_lease(Duration::from_millis(900));
    let run = tokio::spawn(async move { w.run_once().await });
    // Wait until w1 holds it (a fixed sleep raced the claim on a busy
    // database), then someone else takes it over (as recovery would after a
    // long pause).
    for _ in 0..100 {
        if row(&db, id).await.status == "running" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    as_kernel(
        &db,
        "UPDATE core.jobs SET locked_by = 'w2' WHERE id = $1",
        Some(id),
    )
    .await;
    let outcome = run.await.unwrap().unwrap().unwrap();
    assert_eq!(outcome.status, None);
    let r = sqlx::query!("SELECT status, locked_by FROM core.jobs WHERE id = $1", id)
        .fetch_one(db.superuser())
        .await
        .unwrap();
    assert_eq!(
        (r.status.as_str(), r.locked_by.as_deref()),
        ("running", Some("w2"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn timeouts_and_cancellation_stop_a_running_job() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let stoppable = |cx: JobContext| async move {
        tokio::select! {
            () = cx.cancelled() => Err(Error::Unavailable("stopped".into())),
            () = tokio::time::sleep(Duration::from_secs(30)) => Ok(()),
        }
    };
    let registry = JobRegistry::new([
        JobSpec::new("demo.hangs", stoppable).timeout(Duration::from_millis(300)),
        JobSpec::new("demo.long", stoppable),
    ])
    .unwrap();

    let hangs = enqueue_system(&db, &NewJob::new("demo.hangs")).await;
    let w = worker(&db, &registry, "w1").with_lease(Duration::from_millis(600));
    let outcome = w.run_once().await.unwrap().unwrap();
    assert_eq!(
        (outcome.job_id, outcome.status),
        (hangs, Some(JobStatus::Queued))
    );
    assert_eq!(
        row(&db, hangs).await.last_error.as_deref(),
        Some("took longer than 300ms")
    );
    as_kernel(
        &db,
        "UPDATE core.jobs SET status = 'cancelled', finished_at = now() WHERE id = $1",
        Some(hangs),
    )
    .await;

    // Alice queues work in her space and cancels it while it runs.
    let as_alice = db.scoped(alice.id, false);
    let mut tx = as_alice.begin().await.unwrap();
    let Enqueued::Queued(long) = jobs::enqueue(
        &mut tx,
        &NewJob::new("demo.long").in_space(alice.personal_space),
    )
    .await
    .unwrap() else {
        panic!("not queued")
    };
    tx.commit().await.unwrap();
    let run = tokio::spawn(async move { w.run_once().await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let mut tx = as_alice.begin().await.unwrap();
    assert_eq!(
        jobs::cancel(&mut tx, long).await.unwrap(),
        Cancelled::Requested
    );
    tx.commit().await.unwrap();
    let outcome = run.await.unwrap().unwrap().unwrap();
    assert_eq!(
        (outcome.job_id, outcome.status),
        (long, Some(JobStatus::Cancelled))
    );

    // A queued one is cancelled outright; finished ones are not found.
    let mut tx = as_alice.begin().await.unwrap();
    let Enqueued::Queued(queued) = jobs::enqueue(
        &mut tx,
        &NewJob::new("demo.long").in_space(alice.personal_space),
    )
    .await
    .unwrap() else {
        panic!("not queued")
    };
    assert_eq!(
        jobs::cancel(&mut tx, queued).await.unwrap(),
        Cancelled::Cancelled
    );
    assert!(matches!(
        jobs::cancel(&mut tx, long).await,
        Err(Error::NotFound(_))
    ));
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn jobs_run_as_their_enqueuer_checked_again_at_run_time() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let gone = db.user("Gone").await;
    let acting: Arc<Mutex<Vec<Uuid>>> = Arc::default();
    let record = acting.clone();
    let registry = JobRegistry::new([JobSpec::new("demo.whoami", move |cx: JobContext| {
        let record = record.clone();
        async move {
            record.lock().unwrap().push(cx.acting_as());
            Ok(())
        }
    })])
    .unwrap();
    for (user, space) in [
        (alice.id, alice.personal_space),
        (gone.id, gone.personal_space),
    ] {
        let mut tx = db.scoped(user, false).begin().await.unwrap();
        jobs::enqueue(&mut tx, &NewJob::new("demo.whoami").in_space(space))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    enqueue_system(&db, &NewJob::new("demo.whoami")).await;
    sqlx::query!(
        "UPDATE core.users SET status = 'disabled' WHERE id = $1",
        gone.id
    )
    .execute(db.superuser())
    .await
    .unwrap();

    let w = worker(&db, &registry, "w1");
    let mut outcomes = Vec::new();
    while let Some(outcome) = w.run_once().await.unwrap() {
        outcomes.push(outcome);
    }
    assert_eq!(outcomes.len(), 3);
    assert_eq!(*acting.lock().unwrap(), vec![alice.id, SYSTEM_USER_ID]);
    let failed = outcomes
        .iter()
        .find(|o| o.status == Some(JobStatus::Failed))
        .expect("the disabled person's job failed");
    assert_eq!(
        failed.error.as_deref(),
        Some("the person who queued this job can no longer act")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_schedule_occurrence_is_queued_once_whatever_the_processes() {
    let db = TestDb::new().await;
    let registry =
        JobRegistry::new(
            [JobSpec::new("demo.daily", |_cx| async { Ok(()) }).schedule("0 9 * * *")],
        )
        .unwrap();
    // Four processes materialise at the same moment.
    let mut handles = Vec::new();
    for _ in 0..4 {
        let database = db.database().clone();
        let registry = registry.clone();
        handles.push(tokio::spawn(async move {
            jobs::materialize_schedules(&database, &registry).await
        }));
    }
    let mut added = 0;
    for h in handles {
        added += h.await.unwrap().unwrap();
    }
    assert_eq!(added, 1);
    let rows = sqlx::query!(
        r#"SELECT scheduled_for AS "at!", run_at, created_by, unique_key, status FROM core.jobs
           WHERE schedule = 'demo.daily'"#
    )
    .fetch_all(db.superuser())
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    let at: DateTime<Utc> = rows[0].at;
    assert_eq!(rows[0].run_at, at);
    assert_eq!(rows[0].created_by, Some(SYSTEM_USER_ID));
    assert_eq!(rows[0].status, "queued");
    assert_eq!(
        rows[0].unique_key.as_deref(),
        Some(
            format!(
                "demo.daily@{}",
                at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
            )
            .as_str()
        )
    );
    // 09:00 in Brussels.
    let local = at.with_timezone(&jobs::BRUSSELS);
    assert_eq!(local.format("%H:%M").to_string(), "09:00");

    // Again: nothing new. A second row for the same occurrence is refused
    // even after the first finished.
    assert_eq!(
        jobs::materialize_schedules(db.database(), &registry)
            .await
            .unwrap(),
        0
    );
    as_kernel(
        &db,
        "UPDATE core.jobs SET status = 'succeeded', finished_at = now() \
         WHERE schedule = 'demo.daily' AND $1::uuid IS NULL",
        None,
    )
    .await;
    let duplicate = sqlx::query!(
        "INSERT INTO core.jobs (kind, schedule, scheduled_for) VALUES ('demo.daily', 'demo.daily', $1)",
        at
    )
    .execute(db.superuser())
    .await
    .unwrap_err();
    assert!(
        duplicate.to_string().contains("jobs_schedule_once"),
        "{duplicate}"
    );

    // A missed occurrence (the process was down at 09:00 today) runs once,
    // late, if within the catch-up window, then the next one is queued.
    let earlier = sqlx::query_scalar!(
        r#"SELECT (date_trunc('day', now() AT TIME ZONE 'Europe/Brussels') - interval '1 day'
                   + interval '9 hours') AT TIME ZONE 'Europe/Brussels' AS "at!""#
    )
    .fetch_one(db.superuser())
    .await
    .unwrap();
    sqlx::query!("DELETE FROM core.jobs WHERE schedule = 'demo.daily'")
        .execute(db.superuser())
        .await
        .unwrap();
    sqlx::query!(
        "INSERT INTO core.jobs (kind, schedule, scheduled_for, status, finished_at) \
         VALUES ('demo.daily', 'demo.daily', $1, 'succeeded', now())",
        earlier
    )
    .execute(db.superuser())
    .await
    .unwrap();
    let added = jobs::materialize_schedules(db.database(), &registry)
        .await
        .unwrap();
    assert!((1..=2).contains(&added), "{added}");
}

/// The queued occurrences of `demo.daily` after now, as Brussels times.
async fn queued_daily(db: &TestDb) -> Vec<String> {
    sqlx::query_scalar!(
        r#"SELECT to_char(scheduled_for AT TIME ZONE 'Europe/Brussels', 'YYYY-MM-DD HH24:MI') AS "at!"
           FROM core.jobs
           WHERE schedule = 'demo.daily' AND status = 'queued' AND scheduled_for > now()
           ORDER BY scheduled_for"#
    )
    .fetch_all(db.superuser())
    .await
    .unwrap()
}

/// Brussels local time `days` from today at `hour`:00, as a timestamp.
async fn brussels(db: &TestDb, days: i32, hour: i32) -> DateTime<Utc> {
    sqlx::query_scalar!(
        r#"SELECT (date_trunc('day', now() AT TIME ZONE 'Europe/Brussels')
                   + make_interval(days => $1, hours => $2)) AT TIME ZONE 'Europe/Brussels' AS "at!""#,
        days,
        hour,
    )
    .fetch_one(db.superuser())
    .await
    .unwrap()
}

#[tokio::test]
async fn a_changed_schedule_keeps_exactly_the_next_occurrence_queued() {
    let db = TestDb::new().await;
    let daily =
        JobRegistry::new(
            [JobSpec::new("demo.daily", |_cx| async { Ok(()) }).schedule("0 9 * * *")],
        )
        .unwrap();
    let queue_at = |at: DateTime<Utc>| {
        let db = &db;
        async move {
            sqlx::query!(
                "INSERT INTO core.jobs (kind, schedule, scheduled_for, run_at) \
                 VALUES ('demo.daily', 'demo.daily', $1, $1)",
                at
            )
            .execute(db.superuser())
            .await
            .unwrap();
        }
    };
    let next_nine = || async {
        // Today's 09:00 if it is still ahead, else tomorrow's.
        let today = brussels(&db, 0, 9).await;
        let at = if today > Utc::now() {
            today
        } else {
            brussels(&db, 1, 9).await
        };
        at.with_timezone(&jobs::BRUSSELS)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    };

    // It ran at 10:00 and was moved to 09:00: tomorrow's 10:00 was queued.
    queue_at(brussels(&db, 1, 10).await).await;
    for tick in 0..3 {
        jobs::materialize_schedules(db.database(), &daily)
            .await
            .unwrap();
        assert_eq!(queued_daily(&db).await, [next_nine().await], "tick {tick}");
    }

    // It ran once a year and became daily: the New Year's run (which also
    // matches 09:00 daily) makes way for the next 09:00.
    sqlx::query!("DELETE FROM core.jobs WHERE schedule = 'demo.daily'")
        .execute(db.superuser())
        .await
        .unwrap();
    queue_at(brussels(&db, 40, 9).await).await;
    for tick in 0..2 {
        jobs::materialize_schedules(db.database(), &daily)
            .await
            .unwrap();
        assert_eq!(queued_daily(&db).await, [next_nine().await], "tick {tick}");
    }

    // Back and forth (09:00 -> 10:00 -> 09:00): nothing blocks the slot.
    let ten = JobRegistry::new([
        JobSpec::new("demo.daily", |_cx| async { Ok(()) }).schedule("0 10 * * *")
    ])
    .unwrap();
    jobs::materialize_schedules(db.database(), &ten)
        .await
        .unwrap();
    assert_eq!(queued_daily(&db).await.len(), 1);
    assert!(queued_daily(&db).await[0].ends_with("10:00"));
    jobs::materialize_schedules(db.database(), &daily)
        .await
        .unwrap();
    assert_eq!(queued_daily(&db).await, [next_nine().await]);
}

#[tokio::test]
async fn admins_cancel_and_members_cannot_touch_jobs_beyond_cancelling() {
    let db = TestDb::new().await;
    let alice = db.user("Alice").await;
    let bob = db.user("Bob").await;
    let id = {
        let mut tx = db.scoped(alice.id, false).begin().await.unwrap();
        let Enqueued::Queued(id) = jobs::enqueue(
            &mut tx,
            &NewJob::new("demo.x").in_space(alice.personal_space),
        )
        .await
        .unwrap() else {
            panic!("not queued")
        };
        tx.commit().await.unwrap();
        id
    };
    // Bob cannot cancel what he cannot write; Alice cannot rewrite her job.
    let mut tx = db.scoped(bob.id, false).begin().await.unwrap();
    assert!(matches!(
        jobs::cancel(&mut tx, id).await,
        Err(Error::NotFound(_))
    ));
    drop(tx);
    let mut tx = db.scoped(alice.id, false).begin().await.unwrap();
    let err = sqlx::query!(
        "UPDATE core.jobs SET attempts = 0, run_at = now() + interval '1 day' WHERE id = $1",
        id
    )
    .execute(&mut *tx)
    .await
    .unwrap_err();
    assert!(err.to_string().contains("only the kernel"), "{err}");
    drop(tx);

    let view = jobs::cancel_any(db.database(), id).await.unwrap();
    assert_eq!(view.status, JobStatus::Cancelled);
    assert!(matches!(
        jobs::cancel_any(db.database(), id).await,
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        jobs::get_job(db.database(), Uuid::now_v7()).await,
        Err(Error::NotFound(_))
    ));
    // Retrying while an identical keyed job waits is a conflict.
    let mut tx = db.system().begin().await.unwrap();
    let Enqueued::Queued(keyed) =
        jobs::enqueue(&mut tx, &NewJob::new("demo.y").unique_key("only-one"))
            .await
            .unwrap()
    else {
        panic!("not queued")
    };
    tx.commit().await.unwrap();
    jobs::cancel_any(db.database(), keyed).await.unwrap();
    enqueue_system(&db, &NewJob::new("demo.y").unique_key("only-one")).await;
    assert!(matches!(
        jobs::retry_job(db.database(), keyed).await,
        Err(Error::Conflict(_))
    ));
}
