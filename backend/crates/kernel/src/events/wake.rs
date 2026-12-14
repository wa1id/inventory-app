//! Wake-ups: one connection `LISTEN`s for the triggers of migration 1300 and
//! wakes the dispatcher, the job workers and the push worker; dispatched
//! event ids go to the [`EventHub`]. Every worker also polls, so a lost
//! notification only delays work.

use std::sync::Arc;
use std::time::Duration;

use thuis_db::{Database, Listener, Wakeup};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{CHANNEL_EVENTS, CHANNEL_SSE, EventHub};
use crate::jobs::CHANNEL_JOBS;
use crate::notifications::CHANNEL_NOTIFICATIONS;

/// Where workers wait for work.
#[derive(Debug, Clone, Default)]
pub(crate) struct Wakeups {
    inner: Arc<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    events: Notify,
    jobs: Notify,
    notifications: Notify,
}

impl Wakeups {
    /// New outbox rows.
    pub(crate) fn events(&self) -> &Notify {
        &self.inner.events
    }

    /// A job became queued.
    pub(crate) fn jobs(&self) -> &Notify {
        &self.inner.jobs
    }

    /// A notification was created.
    pub(crate) fn notifications(&self) -> &Notify {
        &self.inner.notifications
    }

    fn all(&self) {
        self.inner.events.notify_waiters();
        self.inner.jobs.notify_waiters();
        self.inner.notifications.notify_waiters();
    }
}

/// The channels the listener follows.
pub(crate) const CHANNELS: [&str; 4] = [
    CHANNEL_EVENTS,
    CHANNEL_SSE,
    CHANNEL_JOBS,
    CHANNEL_NOTIFICATIONS,
];

/// Waits for `notify` (registered before the caller looked for work, see
/// [`Notify::notified`]), `poll`, or cancellation. Returns false when
/// cancelled.
pub(crate) async fn idle(
    notified: std::pin::Pin<&mut tokio::sync::futures::Notified<'_>>,
    poll: Duration,
    cancel: &CancellationToken,
) -> bool {
    tokio::select! {
        () = cancel.cancelled() => false,
        () = notified => true,
        () = tokio::time::sleep(poll) => true,
    }
}

/// The listener task: reconnects with backoff, and after every reconnect
/// wakes everyone, since notifications sent meanwhile are lost. `first` is
/// the connection made during start-up, if the database was there.
pub(crate) async fn listen(
    db: Database,
    wake: Wakeups,
    hub: EventHub,
    cancel: CancellationToken,
    first: Option<Listener>,
) {
    let mut backoff = Duration::from_secs(1);
    let mut first = first;
    loop {
        let mut listener = if let Some(listener) = first.take() {
            listener
        } else {
            let connected = tokio::select! {
                () = cancel.cancelled() => return,
                result = db.listen(&CHANNELS) => result,
            };
            match connected {
                Ok(listener) => {
                    wake.all();
                    hub.catch_up();
                    listener
                }
                Err(err) => {
                    tracing::warn!(error = %err, retry_in = ?backoff, "cannot listen for wake-ups");
                    tokio::select! {
                        () = cancel.cancelled() => return,
                        () = tokio::time::sleep(backoff) => {}
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                    continue;
                }
            }
        };
        backoff = Duration::from_secs(1);
        loop {
            let next = tokio::select! {
                () = cancel.cancelled() => return,
                next = listener.recv() => next,
            };
            match next {
                Ok(Wakeup::Notification { channel, payload }) => match channel.as_str() {
                    CHANNEL_EVENTS => wake.events().notify_waiters(),
                    CHANNEL_JOBS => wake.jobs().notify_waiters(),
                    CHANNEL_NOTIFICATIONS => wake.notifications().notify_waiters(),
                    CHANNEL_SSE => hub.dispatched(parse_ids(&payload)),
                    _ => {}
                },
                Ok(Wakeup::Reconnected) => {
                    tracing::info!("wake-up listener reconnected");
                    wake.all();
                    hub.catch_up();
                }
                Err(err) => {
                    tracing::warn!(error = %err, "wake-up listener lost its connection");
                    break;
                }
            }
        }
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(backoff) => {}
        }
    }
}

/// Logs a background loop's first failure as a warning and the repeats
/// quietly, so a database outage does not flood the log.
#[derive(Debug, Default)]
pub(crate) struct Trouble {
    failing: bool,
}

impl Trouble {
    pub(crate) fn failed(&mut self, what: &'static str, err: &dyn std::fmt::Display) {
        if self.failing {
            tracing::debug!(task = what, error = %err, "still failing");
        } else {
            tracing::warn!(task = what, error = %err, "background work failed; retrying");
        }
        self.failing = true;
    }

    pub(crate) fn ok(&mut self, what: &'static str) {
        if self.failing {
            tracing::info!(task = what, "background work recovered");
        }
        self.failing = false;
    }
}

/// `id,id,id` (the dispatcher's payload); ignores anything else.
pub(crate) fn parse_ids(payload: &str) -> Vec<Uuid> {
    payload
        .split(',')
        .filter_map(|s| Uuid::parse_str(s.trim()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_parsed_from_the_payload() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        assert_eq!(parse_ids(&format!("{a},{b}")), vec![a, b]);
        assert_eq!(parse_ids(""), Vec::<Uuid>::new());
        assert_eq!(parse_ids("nonsense,"), Vec::<Uuid>::new());
    }
}
