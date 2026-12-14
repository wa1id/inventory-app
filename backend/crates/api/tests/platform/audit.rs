//! The audit log: written with every change, readable by the admin only.

use http::{Method, StatusCode};
use serde_json::json;
use thuis_kernel::audit::{self, AuditEntry, AuditRecord};
use thuis_kernel::files::FileRecord;
use thuis_kernel::{Page, SpaceRole};
use thuis_testkit::TestApp;
use thuis_testkit::areas::platform::samples;

use crate::assert_problem;

#[tokio::test]
async fn the_audit_log_is_for_the_admin_only() {
    let app = TestApp::new().await;
    let admin = app.db.admin("Admin").await;
    let alice = app.db.user("Alice").await;
    let home = app.db.shared_space("Home").await;
    app.db
        .add_member(home, alice.id, SpaceRole::Owner, None)
        .await;
    let admin_token = app.db.session(admin.id).await;
    let alice_token = app.db.session(alice.id).await;

    let file: FileRecord = app
        .upload(&alice_token, home, Some("bon.pdf"), &samples::pdf("bon"))
        .await
        .json();
    let renamed = app
        .send_if_match(
            Method::PATCH,
            &format!("/api/v1/files/{}", file.id),
            &alice_token,
            1,
            Some(&json!({ "name": "kassabon" })),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::OK);
    // The admin changes something in a space they are not a member of.
    let deleted = app
        .send_if_match(
            Method::DELETE,
            &format!("/api/v1/files/{}", file.id),
            &admin_token,
            2,
            None,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);

    let denied = app.get_as("/api/v1/audit", &alice_token).await;
    assert_problem(&denied, StatusCode::FORBIDDEN, "forbidden");

    let log: Page<AuditRecord> = app.get_as("/api/v1/audit", &admin_token).await.json();
    let actions: Vec<&str> = log.items.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(actions, ["file.deleted", "file.renamed", "file.uploaded"]);
    let uploaded = &log.items[2];
    assert_eq!(uploaded.actor_id, Some(alice.id));
    assert_eq!(uploaded.actor_name.as_deref(), Some("Alice"));
    assert_eq!(uploaded.space_id, Some(home));
    assert_eq!(uploaded.space_name.as_deref(), Some("Home"));
    assert_eq!(uploaded.entity.as_deref(), Some("core.file"));
    assert_eq!(uploaded.entity_id, Some(file.id));
    assert_eq!(uploaded.details["name"], "bon.pdf");
    assert!(!uploaded.via_admin);
    assert_eq!(
        log.items[1].details,
        json!({ "from": "bon.pdf", "to": "kassabon.pdf" })
    );
    assert!(log.items[0].via_admin, "the admin was not a member of Home");
    assert_eq!(log.items[0].actor_id, Some(admin.id));

    // Filters and keyset pages (newest first).
    let by_alice: Page<AuditRecord> = app
        .get_as(
            &format!("/api/v1/audit?actor_id={}", alice.id),
            &admin_token,
        )
        .await
        .json();
    assert_eq!(by_alice.items.len(), 2);
    let first: Page<AuditRecord> = app
        .get_as("/api/v1/audit?entity=core.file&limit=1", &admin_token)
        .await
        .json();
    assert_eq!(first.items[0].action, "file.deleted");
    let after = first.next_after.unwrap();
    let second: Page<AuditRecord> = app
        .get_as(
            &format!("/api/v1/audit?entity=core.file&limit=1&after={after}"),
            &admin_token,
        )
        .await
        .json();
    assert_eq!(second.items[0].action, "file.renamed");
    let other_space: Page<AuditRecord> = app
        .get_as(
            &format!("/api/v1/audit?space_id={}", alice.personal_space),
            &admin_token,
        )
        .await
        .json();
    assert!(other_space.items.is_empty());
    let from = uploaded.at;
    let to = uploaded.at + chrono::Duration::microseconds(1);
    let window: Page<AuditRecord> = app
        .get_as(
            &format!(
                "/api/v1/audit?from={}&to={}",
                urlencode(&from.to_rfc3339()),
                urlencode(&to.to_rfc3339())
            ),
            &admin_token,
        )
        .await
        .json();
    assert!(window.items.iter().any(|e| e.id == uploaded.id));
    let backwards = app
        .get_as(
            &format!(
                "/api/v1/audit?from={}&to={}",
                urlencode(&to.to_rfc3339()),
                urlencode(&from.to_rfc3339())
            ),
            &admin_token,
        )
        .await;
    assert_problem(&backwards, StatusCode::UNPROCESSABLE_ENTITY, "invalid");

    // Row-level security on its own: Alice's context reads nothing, but may
    // append her own entries (no RETURNING).
    let mut tx = app.db.scoped(alice.id, false).begin().await.unwrap();
    let visible = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM core.audit_log"#)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(visible, 0);
    audit::record(&mut tx, AuditEntry::new("test.thing.done").space(home))
        .await
        .unwrap();
    // She cannot claim an admin override or write into a space she is not in.
    audit::record(&mut tx, AuditEntry::new("test.thing.done").via_admin(true))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = app.db.scoped(alice.id, false).begin().await.unwrap();
    let outside = audit::record(
        &mut tx,
        AuditEntry::new("test.thing.done").space(app.db.shared_space("Elsewhere").await),
    )
    .await;
    assert!(outside.is_err());
    drop(tx);
    let log: Page<AuditRecord> = app
        .get_as("/api/v1/audit?action=test.thing.done", &admin_token)
        .await
        .json();
    assert_eq!(log.items.len(), 2);
    assert!(log.items.iter().all(|e| !e.via_admin));
    assert!(AuditEntry::new("Not Valid").validate().is_err());
}

fn urlencode(s: &str) -> String {
    s.replace('+', "%2B").replace(':', "%3A")
}
