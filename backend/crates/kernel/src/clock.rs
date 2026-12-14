//! Time, injectable so tests can move it (`thuis_testkit::FakeClock`).
//!
//! Use the clock for decisions made in Rust (due dates, reminders, token
//! expiry checks). Rows keep using the database's `now()` for timestamps, and
//! row-level security compares membership expiry with the database clock.

use std::fmt;
use std::sync::Arc;

use chrono::{DateTime, Utc};

/// A source of the current time.
pub trait Clock: Send + Sync + fmt::Debug + 'static {
    /// The current instant.
    fn now(&self) -> DateTime<Utc>;
}

/// How the clock is shared through the application.
pub type SharedClock = Arc<dyn Clock>;

/// The real clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}
