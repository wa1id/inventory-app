//! `LISTEN` for wake-ups (Postgres `NOTIFY`): the event dispatcher, the job
//! workers and the push worker sleep until a trigger tells them there is work.
//!
//! The listener holds one pool connection for as long as it lives and runs no
//! queries besides `LISTEN`, so it never needs a session context. Payloads are
//! hints only (the tables are the truth): a notification can be lost while
//! the connection is re-established, which [`Listener::recv`] reports as
//! [`Wakeup::Reconnected`] so callers can catch up.

use std::fmt;

use sqlx::postgres::PgListener;

use crate::DbError;

/// What [`Listener::recv`] returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wakeup {
    /// A notification on one of the channels.
    Notification {
        /// The channel (`thuis_events`).
        channel: String,
        /// Its payload (often empty).
        payload: String,
    },
    /// The connection was lost and re-established: notifications sent in
    /// between are gone, so look at the tables again.
    Reconnected,
}

/// A connection listening on some channels.
pub struct Listener {
    inner: PgListener,
}

impl fmt::Debug for Listener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Listener")
    }
}

impl Listener {
    pub(crate) async fn new(pool: &sqlx::PgPool, channels: &[&str]) -> Result<Self, DbError> {
        let mut inner = PgListener::connect_with(pool).await?;
        inner.listen_all(channels.iter().copied()).await?;
        Ok(Self { inner })
    }

    /// The next notification, or [`Wakeup::Reconnected`] after a lost
    /// connection. An error means the pool is closed or unreachable.
    pub async fn recv(&mut self) -> Result<Wakeup, DbError> {
        Ok(match self.inner.try_recv().await? {
            Some(n) => Wakeup::Notification {
                channel: n.channel().to_owned(),
                payload: n.payload().to_owned(),
            },
            None => Wakeup::Reconnected,
        })
    }
}
