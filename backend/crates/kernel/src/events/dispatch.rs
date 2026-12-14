//! The outbox dispatcher: undispatched `core.events` rows become subscription
//! deliveries (jobs) and live SSE events, exactly once per row.

use std::time::Duration;

use serde::Deserialize;
use thuis_db::Database;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::wake::{Trouble, idle};
use super::{CHANNEL_SSE, DELIVER_JOB, Event, Subscriptions, Wakeups};
use crate::acting::SYSTEM_USER_ID;
use crate::error::Result;
use crate::ids::new_id;
use crate::jobs::JobContext;

/// Rows per dispatch transaction.
const BATCH: i64 = 200;
/// Event ids per `NOTIFY` (8000-byte payload limit; 37 bytes per id).
const IDS_PER_NOTIFY: usize = 150;
/// The dispatcher looks even without a wake-up this often.
const POLL: Duration = Duration::from_secs(5);

/// Dispatches every undispatched event (in batches) and returns how many.
/// Several processes may run this at once: rows are claimed with
/// `FOR UPDATE SKIP LOCKED`.
pub async fn dispatch_pending(db: &Database, subscriptions: &Subscriptions) -> Result<usize> {
    let mut total = 0;
    loop {
        let n = dispatch_batch(db, subscriptions).await?;
        total += n;
        if n < usize::try_from(BATCH).unwrap_or(usize::MAX) {
            return Ok(total);
        }
    }
}

async fn dispatch_batch(db: &Database, subscriptions: &Subscriptions) -> Result<usize> {
    let mut tx = db.system().begin().await?;
    let events = sqlx::query_as!(
        Event,
        r#"
        SELECT id, type AS event_type, space_id, entity, entity_id, actor_id, recipient_id,
               at, payload
        FROM core.events
        WHERE dispatched_at IS NULL
        ORDER BY id
        LIMIT $1
        FOR UPDATE SKIP LOCKED
        "#,
        BATCH,
    )
    .fetch_all(&mut *tx)
    .await?;
    if events.is_empty() {
        tx.rollback().await?;
        return Ok(0);
    }

    for event in &events {
        for (id, subscription) in subscriptions.matching(&event.event_type) {
            let payload = serde_json::json!({ "subscription": id, "event": event });
            let unique_key = format!("{}/{id}", event.id);
            sqlx::query!(
                "INSERT INTO core.jobs (id, kind, payload, space_id, unique_key, max_attempts, created_by) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7) \
                 ON CONFLICT DO NOTHING",
                new_id(),
                DELIVER_JOB,
                payload,
                event.space_id,
                unique_key,
                i32::try_from(subscription.max_attempts).unwrap_or(10),
                event.actor_id.unwrap_or(SYSTEM_USER_ID),
            )
            .execute(&mut *tx)
            .await?;
        }
    }

    let ids: Vec<Uuid> = events.iter().map(|e| e.id).collect();
    sqlx::query!(
        "UPDATE core.events SET dispatched_at = now() WHERE id = ANY($1)",
        &ids
    )
    .execute(&mut *tx)
    .await?;
    // Delivered with the commit: no stream sees an event that rolled back.
    for chunk in ids.chunks(IDS_PER_NOTIFY) {
        let payload = chunk
            .iter()
            .map(Uuid::to_string)
            .collect::<Vec<_>>()
            .join(",");
        sqlx::query!("SELECT pg_notify($1, $2)", CHANNEL_SSE, payload)
            .fetch_one(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(events.len())
}

/// The dispatcher task.
pub(crate) async fn run(
    db: Database,
    subscriptions: Subscriptions,
    wake: Wakeups,
    cancel: CancellationToken,
) {
    let mut trouble = Trouble::default();
    loop {
        let notified = wake.events().notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        match dispatch_pending(&db, &subscriptions).await {
            Ok(_) => trouble.ok("events.dispatcher"),
            Err(err) => trouble.failed("events.dispatcher", &err),
        }
        if !idle(notified.as_mut(), POLL, &cancel).await {
            return;
        }
    }
}

/// The `events.deliver` job: one subscription handler for one event.
pub(crate) async fn deliver(subscriptions: Subscriptions, cx: JobContext) -> Result<()> {
    #[derive(Deserialize)]
    struct Delivery {
        subscription: String,
        event: Event,
    }
    let delivery: Delivery = cx.payload()?;
    let Some(subscription) = subscriptions.get(&delivery.subscription) else {
        tracing::warn!(
            subscription = %delivery.subscription,
            event = %delivery.event.id,
            "subscription no longer exists; delivery dropped"
        );
        return Ok(());
    };
    subscription.call(cx, delivery.event).await
}
