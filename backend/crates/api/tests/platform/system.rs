//! System status, the backup report ingest and the backup watchdog.

use chrono::{DateTime, Duration, TimeZone, Utc};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use thuis_kernel::Clock;
use thuis_kernel::status::backup::{self, BackupJob, BackupReport, RunStatus};
use thuis_kernel::status::{self, CheckStatus, SystemStatus};
use thuis_testkit::TestApp;

use crate::assert_problem;

fn at(day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, hour, minute, 0)
        .single()
        .unwrap()
}

fn report(job: BackupJob, status: RunStatus, finished_at: DateTime<Utc>) -> BackupReport {
    BackupReport {
        job,
        status,
        started_at: finished_at - Duration::minutes(3),
        finished_at,
        bytes: Some(1_234_567),
        snapshot: Some("4f2a9c1e".into()),
        message: match status {
            RunStatus::Ok => None,
            RunStatus::Failed => Some("pg_dump: connection refused".into()),
        },
    }
}

fn kinds(notifications: &[(String, String, String, Value)]) -> Vec<&str> {
    notifications.iter().map(|n| n.0.as_str()).collect()
}

#[tokio::test]
async fn backup_reports_need_an_agent_token_with_the_backup_scope() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Admin").await;
    let member = app.db.user("Bob").await;
    let backup_token = app
        .db
        .agent_session(admin.id, &["system.backup_report"])
        .await;
    let print_token = app.db.agent_session(admin.id, &["printing.agent"]).await;
    let person_token = app.db.session(admin.id).await;
    // A member cannot hand an agent a scope they do not hold themselves.
    let member_agent = app
        .db
        .agent_session(member.id, &["system.backup_report"])
        .await;
    // The application's (fake) clock decides what "in the future" means.
    let now = app.clock.now();
    let body = json!({
        "job": "dump", "status": "ok",
        "started_at": now - Duration::minutes(2), "finished_at": now,
        "bytes": 52_428_800, "snapshot": "thuis-2026-12-13T0200.dump", "message": null,
        "host": "nas",
    });
    let path = "/api/v1/system/backup-reports";

    let none = app.send(Method::POST, path, None, Some(&body)).await;
    assert_problem(&none, StatusCode::UNAUTHORIZED, "unauthenticated");
    let person = app
        .send(Method::POST, path, Some(&person_token), Some(&body))
        .await;
    assert_problem(&person, StatusCode::FORBIDDEN, "forbidden");
    let wrong_scope = app
        .send(Method::POST, path, Some(&print_token), Some(&body))
        .await;
    assert_problem(&wrong_scope, StatusCode::FORBIDDEN, "forbidden");
    // The scope is checked before the body: no hint about the format.
    let wrong_scope_bad_body = app
        .send(Method::POST, path, Some(&print_token), Some(&json!({})))
        .await;
    assert_problem(&wrong_scope_bad_body, StatusCode::FORBIDDEN, "forbidden");
    let member_scope = app
        .send(Method::POST, path, Some(&member_agent), Some(&body))
        .await;
    assert_problem(&member_scope, StatusCode::FORBIDDEN, "forbidden");
    assert!(app.db.status_row("backup.dump").await.is_none());

    let ok = app
        .send(Method::POST, path, Some(&backup_token), Some(&body))
        .await;
    assert_eq!(ok.status, StatusCode::NO_CONTENT, "{}", ok.text());

    let bad = app
        .send(
            Method::POST,
            path,
            Some(&backup_token),
            Some(&json!({ "job": "dump", "status": "maybe" })),
        )
        .await;
    assert_problem(&bad, StatusCode::UNPROCESSABLE_ENTITY, "invalid");
    let backwards = app
        .send(
            Method::POST,
            path,
            Some(&backup_token),
            Some(&json!({
                "job": "offsite", "status": "ok",
                "started_at": now, "finished_at": now - Duration::hours(1),
                "bytes": null, "snapshot": null, "message": null,
            })),
        )
        .await;
    assert_problem(&backwards, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // The admin sees it on the System page; members and agents do not.
    let status = app.get_as("/api/v1/system/status", &person_token).await;
    assert_eq!(status.status, StatusCode::OK);
    let status: SystemStatus = status.json();
    let dump = status
        .checks
        .iter()
        .find(|c| c.check == "backup.dump")
        .unwrap();
    assert_eq!(dump.status, CheckStatus::Ok);
    assert_eq!(dump.details["last"]["bytes"], 52_428_800);
    assert_eq!(
        dump.details["last"]["snapshot"],
        "thuis-2026-12-13T0200.dump"
    );
    assert_eq!(status.overall, CheckStatus::Ok);
    let member_token = app.db.session(member.id).await;
    let denied = app.get_as("/api/v1/system/status", &member_token).await;
    assert_problem(&denied, StatusCode::FORBIDDEN, "forbidden");
    let agent = app.get_as("/api/v1/system/status", &backup_token).await;
    assert_problem(&agent, StatusCode::FORBIDDEN, "forbidden");
}

#[tokio::test]
async fn a_failing_backup_tells_the_admin_once_and_again_when_it_recovers() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Admin").await;
    let member = app.db.user("Bob").await;
    let db = app.db.system();

    let t0 = at(13, 2, 0);
    backup::ingest(&db, &report(BackupJob::Dump, RunStatus::Failed, t0), t0)
        .await
        .unwrap();
    let row = app.db.status_row("backup.dump").await.unwrap();
    assert_eq!(row.status, "failed");
    assert_eq!(row.incident_at, Some(t0));
    assert_eq!(
        row.last_error.as_deref(),
        Some("pg_dump: connection refused")
    );
    let sent = app.db.notifications_of(admin.id).await;
    assert_eq!(kinds(&sent), ["system.backup_failed"]);
    assert_eq!(sent[0].1, "Backup failed");
    assert_eq!(sent[0].2, "The database backup did not finish.");
    assert_eq!(sent[0].3["job"], "dump");
    assert_eq!(sent[0].3["check"], "backup.dump");

    // Still failing six hours later: no second message.
    let t1 = t0 + Duration::hours(6);
    backup::ingest(&db, &report(BackupJob::Dump, RunStatus::Failed, t1), t1)
        .await
        .unwrap();
    assert_eq!(app.db.notifications_of(admin.id).await.len(), 1);

    // Working again: one recovery message, the incident closes.
    let t2 = t1 + Duration::hours(6);
    backup::ingest(&db, &report(BackupJob::Dump, RunStatus::Ok, t2), t2)
        .await
        .unwrap();
    let row = app.db.status_row("backup.dump").await.unwrap();
    assert_eq!(
        (row.status.as_str(), row.incident_at, row.last_ok_at),
        ("ok", None, Some(t2))
    );
    // The last error stays visible after the recovery.
    assert_eq!(
        row.last_error.as_deref(),
        Some("pg_dump: connection refused")
    );
    let sent = app.db.notifications_of(admin.id).await;
    assert_eq!(
        kinds(&sent),
        ["system.backup_failed", "system.backup_recovered"]
    );
    assert_eq!(sent[1].2, "The database backup worked again.");

    // Healthy runs say nothing; a late report does not change the state.
    let t3 = t2 + Duration::hours(6);
    backup::ingest(&db, &report(BackupJob::Dump, RunStatus::Ok, t3), t3)
        .await
        .unwrap();
    backup::ingest(&db, &report(BackupJob::Dump, RunStatus::Failed, t1), t3)
        .await
        .unwrap();
    let row = app.db.status_row("backup.dump").await.unwrap();
    assert_eq!((row.status.as_str(), row.last_ok_at), ("ok", Some(t3)));
    assert_eq!(app.db.notifications_of(admin.id).await.len(), 2);

    // Only the admin is told.
    assert!(app.db.notifications_of(member.id).await.is_empty());

    // A report from the future is refused.
    let future = report(BackupJob::Check, RunStatus::Ok, t3 + Duration::hours(1));
    assert!(backup::ingest(&db, &future, t3).await.is_err());
}

#[tokio::test]
async fn the_watchdog_tells_the_admin_once_per_incident() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Admin").await;
    let db = app.db.system();
    let overdue = |sent: &[(String, String, String, Value)]| {
        sent.iter()
            .filter(|n| n.0 == "system.backup_overdue")
            .map(|n| n.3["job"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    // First watched at 00:00: nothing is late yet.
    let t0 = at(13, 0, 0);
    backup::watchdog(&db, t0).await.unwrap();
    assert_eq!(
        app.db.status_row("backup.dump").await.unwrap().status,
        "unknown"
    );
    assert!(app.db.notifications_of(admin.id).await.is_empty());

    // 7 hours is still fine; a minute later the dump is overdue.
    backup::watchdog(&db, t0 + Duration::hours(7))
        .await
        .unwrap();
    assert!(app.db.notifications_of(admin.id).await.is_empty());
    let t1 = t0 + Duration::hours(7) + Duration::minutes(1);
    backup::watchdog(&db, t1).await.unwrap();
    let sent = app.db.notifications_of(admin.id).await;
    assert_eq!(overdue(&sent), ["dump"]);
    assert_eq!(sent[0].1, "Backup overdue");
    assert_eq!(
        sent[0].2,
        "No database backup has finished in the last 7 hours."
    );
    assert_eq!(sent[0].3["hours"], 7);
    let row = app.db.status_row("backup.dump").await.unwrap();
    assert_eq!((row.status.as_str(), row.incident_at), ("failed", Some(t1)));

    // The next runs (every 15 minutes) do not repeat it.
    for minutes in [15, 30, 60, 120] {
        backup::watchdog(&db, t1 + Duration::minutes(minutes))
            .await
            .unwrap();
    }
    assert_eq!(app.db.notifications_of(admin.id).await.len(), 1);

    // A dump succeeds at 09:00: recovered.
    let t2 = at(13, 9, 0);
    backup::ingest(&db, &report(BackupJob::Dump, RunStatus::Ok, t2), t2)
        .await
        .unwrap();
    let sent = app.db.notifications_of(admin.id).await;
    assert_eq!(
        kinds(&sent),
        ["system.backup_overdue", "system.backup_recovered"]
    );

    // 14 Dec 02:01: the off-site backup never ran (26 h since 00:00 on the
    // 13th) and the dump is late again (17 h since 09:00): one message each.
    let t3 = at(14, 2, 1);
    backup::watchdog(&db, t3).await.unwrap();
    let sent = app.db.notifications_of(admin.id).await;
    let mut late = overdue(&sent);
    late.sort();
    assert_eq!(late, ["dump", "dump", "offsite"]);
    let offsite = sent.iter().find(|n| n.3["job"] == "offsite").unwrap();
    assert_eq!(
        offsite.2,
        "No off-site backup has finished in the last 26 hours."
    );
    backup::watchdog(&db, t3 + Duration::hours(1))
        .await
        .unwrap();
    assert_eq!(app.db.notifications_of(admin.id).await.len(), 4);

    // The off-site backup runs at 03:00: recovered, and it is not late again
    // until 26 hours after that.
    let t4 = at(14, 3, 0);
    backup::ingest(&db, &report(BackupJob::Offsite, RunStatus::Ok, t4), t4)
        .await
        .unwrap();
    backup::watchdog(&db, t4 + Duration::hours(26))
        .await
        .unwrap();
    let sent = app.db.notifications_of(admin.id).await;
    assert_eq!(sent.len(), 5);
    assert_eq!(sent[4].0, "system.backup_recovered");
    assert_eq!(sent[4].2, "The off-site backup worked again.");
}

#[tokio::test]
async fn storage_checks_and_the_overall_state() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Admin").await;
    let token = app.db.session(admin.id).await;

    let empty: SystemStatus = app.get_as("/api/v1/system/status", &token).await.json();
    assert_eq!(empty.overall, CheckStatus::Unknown);
    assert!(empty.checks.is_empty());

    let now = Utc::now();
    status::run_checks(app.db.database(), &app.files_dir(), now)
        .await
        .unwrap();
    let after: SystemStatus = app.get_as("/api/v1/system/status", &token).await.json();
    let names: Vec<&str> = after.checks.iter().map(|c| c.check.as_str()).collect();
    assert_eq!(
        names,
        [
            "backup.dump",
            "backup.offsite",
            "storage.database",
            "storage.files"
        ]
    );
    let database = &after.checks[2];
    assert_eq!(database.status, CheckStatus::Ok);
    assert!(database.details["bytes"].as_i64().unwrap() > 0);
    let files = &after.checks[3];
    assert!(files.details["free_percent"].as_f64().is_some());
    // Backups were only just first watched: unknown, so overall is unknown
    // at best.
    assert!(after.overall >= CheckStatus::Unknown);

    // Low space: one warning, one recovery. (A check of its own, so the
    // real disk of the machine running the tests does not matter.)
    let before = app.db.notifications_of(admin.id).await.len();
    let alerts = (
        status::notice::Notice::StorageLow(5.0),
        status::notice::Notice::StorageRecovered(50.0),
    );
    for free in [50, 40] {
        let mut tx = app.db.system().begin().await.unwrap();
        status::record_with_alerts(
            &mut tx,
            "storage.archive",
            &status::disk_status(1000, free, now),
            &alerts,
            now,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    let low: SystemStatus = app.get_as("/api/v1/system/status", &token).await.json();
    assert!(low.overall >= CheckStatus::Warning);
    let archive = low
        .checks
        .iter()
        .find(|c| c.check == "storage.archive")
        .unwrap();
    assert_eq!(archive.status, CheckStatus::Warning);
    assert!(archive.incident_since.is_some());
    let mut tx = app.db.system().begin().await.unwrap();
    status::record_with_alerts(
        &mut tx,
        "storage.archive",
        &status::disk_status(1000, 500, now),
        &alerts,
        now,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let sent = app.db.notifications_of(admin.id).await;
    assert_eq!(
        kinds(&sent[before..]),
        ["system.storage_low", "system.storage_recovered"]
    );
    assert_eq!(sent[before].1, "Storage almost full");
}
