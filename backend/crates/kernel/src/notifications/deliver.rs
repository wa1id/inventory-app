//! Push delivery: every notification with `pushed_at IS NULL` (whoever
//! inserted it) goes to each signed-in device of its person, then gets
//! `pushed_at` and a `push_result`.
//!
//! Each device counts on its own: when Apple takes the push for one device
//! and asks to retry another, the session that got it is remembered
//! (`push_sent_sessions`) and the retry goes to the others only. The result
//! is `sent` once at least one device got it and none waits for a retry.

use std::sync::Arc;
use std::time::Duration;

use thuis_db::Database;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::apns::{ApnsEnvironment, Push, PushContent, PushOutcome, PushSender, build_payload};
use crate::error::Result;
use crate::events::Wakeups;
use crate::events::wake::{Trouble, idle};
use crate::identity::session;

const BATCH: i64 = 20;
/// A claimed notification is someone else's to retry after this.
const CLAIM_SECS: f64 = 120.0;
/// Attempts before a notification that keeps failing is given up.
const MAX_ATTEMPTS: i32 = 5;
/// Apple keeps trying an offline device this long.
const EXPIRATION_SECS: i64 = 24 * 3600;
const POLL: Duration = Duration::from_secs(30);

/// What one delivery pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeliveryReport {
    /// Notifications pushed to at least one device.
    pub sent: u64,
    /// Notifications whose person has no device to push to.
    pub no_device: u64,
    /// Notifications given up on.
    pub failed: u64,
    /// Notifications to try again later.
    pub retrying: u64,
    /// Notifications marked without pushing (push not configured).
    pub skipped: u64,
    /// Device tokens Apple said are gone, now cleared.
    pub tokens_cleared: u64,
}

struct Device {
    session_id: Uuid,
    token: String,
    environment: ApnsEnvironment,
}

/// Pushes every waiting notification that is due; without a sender (push not
/// configured) marks them all `skipped`.
pub async fn deliver_pending(
    db: &Database,
    sender: Option<&dyn PushSender>,
) -> Result<DeliveryReport> {
    let mut report = DeliveryReport::default();
    let Some(sender) = sender else {
        let mut tx = db.system().begin().await?;
        report.skipped = sqlx::query!(
            "UPDATE core.notifications SET pushed_at = now(), push_result = 'skipped' \
             WHERE pushed_at IS NULL"
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        return Ok(report);
    };

    loop {
        let mut tx = db.system().begin().await?;
        let batch = sqlx::query!(
            r#"
            UPDATE core.notifications
            SET push_retry_at = now() + make_interval(secs => $2),
                push_attempts = push_attempts + 1
            WHERE id IN (
                SELECT id FROM core.notifications
                WHERE pushed_at IS NULL AND (push_retry_at IS NULL OR push_retry_at <= now())
                ORDER BY id
                LIMIT $1
                FOR UPDATE SKIP LOCKED
            )
            RETURNING id, user_id, kind, title, body, data, loc_args, space_id, push_attempts,
                      push_sent_sessions,
                      (SELECT count(*) FROM core.notifications u
                       WHERE u.user_id = notifications.user_id AND u.read_at IS NULL) AS "unread!"
            "#,
            BATCH,
            CLAIM_SECS,
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        if batch.is_empty() {
            return Ok(report);
        }

        for n in batch {
            let devices = devices(db, n.user_id).await?;
            let payload = build_payload(&PushContent {
                id: n.id,
                kind: &n.kind,
                title: &n.title,
                body: &n.body,
                loc_args: &n.loc_args,
                data: &n.data,
                space_id: n.space_id,
                badge: Some(n.unread),
            });
            // Devices that got it on an earlier attempt are not sent it again.
            let mut sent_to = n.push_sent_sessions.clone();
            let mut retry: Option<String> = None;
            let mut rejected: Option<String> = None;
            for device in &devices {
                if sent_to.contains(&device.session_id) {
                    continue;
                }
                if !is_device_token(&device.token) {
                    rejected = Some("malformed device token".into());
                    continue;
                }
                let push = Push {
                    device_token: device.token.clone(),
                    environment: device.environment,
                    collapse_id: n.id.to_string(),
                    expiration: chrono::Utc::now().timestamp() + EXPIRATION_SECS,
                    payload: payload.clone(),
                };
                match sender.send(&push).await {
                    PushOutcome::Sent => sent_to.push(device.session_id),
                    PushOutcome::Unregistered => {
                        report.tokens_cleared += forget_token(db, device).await?;
                    }
                    PushOutcome::Rejected(reason) => {
                        if reason == "BadDeviceToken" {
                            report.tokens_cleared += forget_token(db, device).await?;
                        }
                        rejected = Some(reason);
                    }
                    PushOutcome::Retry(reason) => retry = Some(reason),
                }
            }

            if let Some(reason) = &retry
                && n.push_attempts < MAX_ATTEMPTS
            {
                // A device still needs it: again later (30 s, 1 min, 2 min,
                // ...), for the devices that did not get it yet.
                let delay = 30.0 * 2f64.powi(n.push_attempts.saturating_sub(1).min(10));
                let mut tx = db.system().begin().await?;
                sqlx::query!(
                    "UPDATE core.notifications \
                     SET push_retry_at = now() + make_interval(secs => $2), push_error = $3, \
                         push_sent_sessions = $4 \
                     WHERE id = $1 AND pushed_at IS NULL",
                    n.id,
                    delay,
                    reason,
                    &sent_to,
                )
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                report.retrying += 1;
                continue;
            }
            let (result, error) = if !sent_to.is_empty() {
                // At least one device has it; a device given up on after
                // its retries is noted.
                report.sent += 1;
                ("sent", retry)
            } else if let Some(reason) = retry {
                report.failed += 1;
                ("failed", Some(reason))
            } else if let Some(reason) = rejected {
                report.failed += 1;
                ("failed", Some(reason))
            } else {
                // No device, or every one of them is gone.
                report.no_device += 1;
                ("no_device", None)
            };
            let mut tx = db.system().begin().await?;
            sqlx::query!(
                "UPDATE core.notifications \
                 SET pushed_at = now(), push_result = $2, push_error = $3, push_retry_at = NULL, \
                     push_sent_sessions = $4 \
                 WHERE id = $1 AND pushed_at IS NULL",
                n.id,
                result,
                error,
                &sent_to,
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
        }
    }
}

/// The person's signed-in app sessions that registered for push, with the
/// APNs environment each token belongs to (identity's
/// `PUT /api/v1/sessions/current/push`).
async fn devices(db: &Database, user_id: Uuid) -> Result<Vec<Device>> {
    let mut tx = db.system().begin().await?;
    let targets = session::push_targets(&mut tx, user_id).await?;
    tx.commit().await?;
    Ok(targets
        .into_iter()
        .map(|t| Device {
            session_id: t.session_id,
            token: t.apns_token,
            environment: t.environment,
        })
        .collect())
}

/// Apple said the token is gone (410 `Unregistered`, 400 `BadDeviceToken`):
/// clear it from every session that has it (identity keeps a token on one
/// session at most; the app registers again on its next launch).
async fn forget_token(db: &Database, device: &Device) -> Result<u64> {
    let mut tx = db.system().begin().await?;
    let n = session::forget_push_token(&mut tx, &device.token).await?;
    tx.commit().await?;
    tracing::info!(session = %device.session_id, cleared = n, "APNs said a device token is gone");
    Ok(n)
}

/// APNs device tokens are hex (64 characters today; Apple may lengthen them).
fn is_device_token(token: &str) -> bool {
    (32..=200).contains(&token.len()) && token.chars().all(|c| c.is_ascii_hexdigit())
}

/// The push worker.
pub(crate) async fn run(
    db: Database,
    sender: Option<Arc<dyn PushSender>>,
    wake: Wakeups,
    cancel: CancellationToken,
) {
    if sender.is_none() {
        tracing::warn!(
            "Apple push is not configured (THUIS_APNS_KEY_FILE, THUIS_APNS_KEY_ID, \
             THUIS_APNS_TEAM_ID, THUIS_APNS_TOPIC): notifications are shown in the app only"
        );
    }
    let mut trouble = Trouble::default();
    loop {
        let notified = wake.notifications().notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        match deliver_pending(&db, sender.as_deref()).await {
            Ok(_) => trouble.ok("notifications.push"),
            Err(err) => trouble.failed("notifications.push", &err),
        }
        if !idle(notified.as_mut(), POLL, &cancel).await {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_tokens_are_hex() {
        assert!(is_device_token(&"ab".repeat(32)));
        assert!(!is_device_token("short"));
        assert!(!is_device_token(&"zz".repeat(32)));
        assert!(!is_device_token(&format!("{}/../x", "ab".repeat(32))));
    }
}
