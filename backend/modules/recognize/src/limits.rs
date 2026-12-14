//! How often recognition may be asked for, so a stuck client or a curious
//! child cannot run up the API bill: per person a few a minute and some an
//! hour, for the whole household a ceiling a day.
//!
//! Sliding windows kept in memory: a restart forgets them, which is fine for
//! a cost guard. Only requests that reach the API count (a refused photo
//! costs nothing).

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use uuid::Uuid;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Forget people with no recent calls once this many are tracked.
const SWEEP_AT: usize = 256;

/// The allowances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimits {
    /// Calls per person in any 60 seconds (6).
    pub per_person_per_minute: usize,
    /// Calls per person in any hour (60).
    pub per_person_per_hour: usize,
    /// Calls for everyone together in any 24 hours (500).
    pub household_per_day: usize,
}

impl Default for RateLimits {
    fn default() -> Self {
        Self {
            per_person_per_minute: 6,
            per_person_per_hour: 60,
            household_per_day: 500,
        }
    }
}

/// The counters.
#[derive(Debug)]
pub struct RateLimiter {
    limits: RateLimits,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// Each person's calls in the last hour, oldest first.
    people: HashMap<Uuid, VecDeque<Instant>>,
    /// Everyone's calls in the last day, oldest first.
    household: VecDeque<Instant>,
}

impl RateLimiter {
    /// Counters for `limits`.
    pub fn new(limits: RateLimits) -> Self {
        Self {
            limits,
            state: Mutex::new(State::default()),
        }
    }

    /// Counts a call by `person` at `now`, or says how long until one is
    /// allowed (at least a second).
    pub fn try_acquire(&self, person: Uuid, now: Instant) -> Result<(), Duration> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let State { people, household } = &mut *state;
        prune(household, now, DAY);
        if people.len() >= SWEEP_AT {
            people.retain(|_, calls| {
                prune(calls, now, HOUR);
                !calls.is_empty()
            });
        }
        let calls = people.entry(person).or_default();
        prune(calls, now, HOUR);

        let waits = [
            wait(calls, now, MINUTE, self.limits.per_person_per_minute),
            wait(calls, now, HOUR, self.limits.per_person_per_hour),
            wait(household, now, DAY, self.limits.household_per_day),
        ];
        if let Some(longest) = waits.into_iter().flatten().max() {
            return Err(longest.max(Duration::from_secs(1)));
        }
        calls.push_back(now);
        household.push_back(now);
        Ok(())
    }

    /// Gives back a call counted at `at` that never reached the API (the
    /// server was too busy to send it).
    pub fn refund(&self, person: Uuid, at: Instant) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(calls) = state.people.get_mut(&person)
            && let Some(i) = calls.iter().rposition(|t| *t == at)
        {
            calls.remove(i);
        }
        if let Some(i) = state.household.iter().rposition(|t| *t == at) {
            state.household.remove(i);
        }
    }
}

/// Drops calls older than `window`.
fn prune(calls: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while calls
        .front()
        .is_some_and(|t| now.saturating_duration_since(*t) >= window)
    {
        calls.pop_front();
    }
}

/// How long until a call fits in `window`, when `limit` calls are already in
/// it.
fn wait(
    calls: &VecDeque<Instant>,
    now: Instant,
    window: Duration,
    limit: usize,
) -> Option<Duration> {
    let recent: Vec<Instant> = calls
        .iter()
        .copied()
        .filter(|t| now.saturating_duration_since(*t) < window)
        .collect();
    if recent.len() < limit {
        return None;
    }
    // The call that must leave the window before another fits.
    let index = recent.len() - limit.max(1);
    let frees_at = recent.get(index).copied().unwrap_or(now) + window;
    Some(frees_at.saturating_duration_since(now))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limiter(minute: usize, hour: usize, day: usize) -> RateLimiter {
        RateLimiter::new(RateLimits {
            per_person_per_minute: minute,
            per_person_per_hour: hour,
            household_per_day: day,
        })
    }

    #[test]
    fn six_a_minute_then_wait_for_the_oldest() {
        let l = RateLimiter::new(RateLimits::default());
        let alice = Uuid::from_u128(1);
        let start = Instant::now();
        for i in 0..6 {
            l.try_acquire(alice, start + Duration::from_secs(i))
                .unwrap();
        }
        let wait = l
            .try_acquire(alice, start + Duration::from_secs(10))
            .unwrap_err();
        assert_eq!(wait, Duration::from_secs(50));
        // Someone else is not affected.
        l.try_acquire(Uuid::from_u128(2), start + Duration::from_secs(10))
            .unwrap();
        // A minute after the first call there is room for one more.
        l.try_acquire(alice, start + Duration::from_secs(60))
            .unwrap();
        assert!(
            l.try_acquire(alice, start + Duration::from_secs(60))
                .is_err()
        );
    }

    #[test]
    fn sixty_an_hour() {
        let l = limiter(100, 3, 100);
        let alice = Uuid::from_u128(1);
        let start = Instant::now();
        for i in 0..3 {
            l.try_acquire(alice, start + Duration::from_secs(120 * i))
                .unwrap();
        }
        let wait = l
            .try_acquire(alice, start + Duration::from_secs(600))
            .unwrap_err();
        assert_eq!(wait, Duration::from_secs(3000));
        l.try_acquire(alice, start + HOUR).unwrap();
    }

    #[test]
    fn the_household_shares_a_day() {
        let l = limiter(10, 10, 3);
        let start = Instant::now();
        for i in 0..3 {
            l.try_acquire(Uuid::from_u128(i), start).unwrap();
        }
        let wait = l.try_acquire(Uuid::from_u128(9), start).unwrap_err();
        assert_eq!(wait, DAY);
        l.try_acquire(Uuid::from_u128(9), start + DAY).unwrap();
    }

    #[test]
    fn a_refund_gives_the_call_back() {
        let l = limiter(1, 10, 10);
        let alice = Uuid::from_u128(1);
        let now = Instant::now();
        l.try_acquire(alice, now).unwrap();
        assert!(l.try_acquire(alice, now).is_err());
        l.refund(alice, now);
        l.try_acquire(alice, now).unwrap();
    }

    #[test]
    fn forgets_quiet_people() {
        let l = limiter(1, 1, 10_000);
        let start = Instant::now();
        for i in 0..300 {
            l.try_acquire(Uuid::from_u128(i), start).unwrap();
        }
        l.try_acquire(Uuid::from_u128(1000), start + HOUR).unwrap();
        let tracked = l.state.lock().unwrap().people.len();
        assert!(tracked < 300, "{tracked}");
    }
}
