//! `thuis-print-agent run`: heartbeat, listen, claim, print, report.
//!
//! Three loops share a cancellation token:
//! - the stream loop sends a heartbeat (which registers the printer), opens
//!   the job stream and passes offered job ids on, reconnecting with
//!   exponential backoff and jitter;
//! - the worker takes one job at a time: claim (exactly one claim wins on
//!   the server; expired, cancelled or taken jobs are refused), check the
//!   label and its expiry, `lp`, report;
//! - the heartbeat loop reports `lpstat` every 20 seconds.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::{Instant, interval_at};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::AgentError;
use crate::config::{Config, Token};
use crate::cups::Cups;
use crate::label;
use crate::server::{Claim, ClaimedJob, Heartbeat, OfferedJob, Registration, Server};
use crate::sse;

/// The heartbeat period (the server calls a printer offline after 30 s).
pub const HEARTBEAT: Duration = Duration::from_secs(20);
/// First reconnect delay ceiling.
const BACKOFF_BASE: Duration = Duration::from_secs(1);
/// Longest reconnect delay.
const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// Job ids remembered as handled (re-offers of these are skipped).
const REMEMBERED: usize = 256;
/// Tries to report a result before giving up on it.
const REPORT_TRIES: u32 = 5;

/// Runs until `shutdown` is cancelled (returns `Ok`) or the server refuses
/// the token (returns [`AgentError::Unauthorized`]).
pub async fn run(
    config: Config,
    token: Token,
    shutdown: CancellationToken,
) -> Result<(), AgentError> {
    config.check()?;
    let server = Server::new(&config, token)?;
    let cups = Cups::new(&config);
    let printer = Registration {
        name: config.printer_name.clone(),
        queue: config.queue.clone(),
        model: config.model.clone(),
    };
    let local = shutdown.child_token();
    let (jobs_tx, jobs_rx) = mpsc::channel(64);
    let worker = tokio::spawn(work(server.clone(), cups.clone(), jobs_rx, local.clone()));
    let beats = tokio::spawn(heartbeats(
        server.clone(),
        cups.clone(),
        printer.clone(),
        local.clone(),
    ));
    tracing::info!(
        server = %config.base_url(),
        queue = %config.queue,
        printer = %config.printer_name,
        "print agent starting"
    );
    let result = listen(&server, &cups, &printer, &jobs_tx, &local).await;
    local.cancel();
    drop(jobs_tx);
    if let Err(err) = worker.await {
        tracing::error!(error = %err, "the print worker stopped unexpectedly");
    }
    if let Err(err) = beats.await {
        tracing::error!(error = %err, "the heartbeat loop stopped unexpectedly");
    }
    tracing::info!("print agent stopped");
    result
}

/// The reconnect delay after `failures` failed attempts in a row (at least
/// 1): half the ceiling plus a random part of the other half; the ceiling
/// doubles from 2 s up to 60 s.
pub fn backoff(failures: u32, random: u64) -> Duration {
    let base = u64::try_from(BACKOFF_BASE.as_millis()).unwrap_or(1000);
    let max = u64::try_from(BACKOFF_MAX.as_millis()).unwrap_or(60_000);
    let ceiling = base.saturating_mul(1u64 << failures.clamp(1, 16)).min(max);
    let half = ceiling / 2;
    Duration::from_millis(half + random % (half + 1))
}

async fn listen(
    server: &Server,
    cups: &Cups,
    printer: &Registration,
    jobs: &mpsc::Sender<Uuid>,
    shutdown: &CancellationToken,
) -> Result<(), AgentError> {
    let mut failures: u32 = 0;
    loop {
        if shutdown.is_cancelled() {
            return Ok(());
        }
        match connection(server, cups, printer, jobs, shutdown, &mut failures).await {
            Ok(()) if shutdown.is_cancelled() => return Ok(()),
            Ok(()) => tracing::info!("the server closed the job stream"),
            Err(err @ (AgentError::Unauthorized(_) | AgentError::Config(_))) => {
                tracing::error!(error = %err, "stopping");
                return Err(err);
            }
            Err(err) => tracing::warn!(error = %err, "lost the server"),
        }
        failures = failures.saturating_add(1);
        let delay = backoff(failures, getrandom::u64().unwrap_or(0));
        tracing::info!(seconds = delay.as_secs_f32(), "reconnecting");
        tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            () = tokio::time::sleep(delay) => {}
        }
    }
}

/// One connection: heartbeat, then the stream until it ends.
async fn connection(
    server: &Server,
    cups: &Cups,
    printer: &Registration,
    jobs: &mpsc::Sender<Uuid>,
    shutdown: &CancellationToken,
    failures: &mut u32,
) -> Result<(), AgentError> {
    let (queue_state, detail) = cups.state().await;
    let reply = server
        .heartbeat(&Heartbeat {
            printer: printer.clone(),
            queue_state,
            detail,
        })
        .await?;
    let skew = (reply.server_time - chrono::Utc::now()).num_seconds();
    if skew.abs() > 30 {
        tracing::warn!(
            seconds = skew,
            "this computer's clock differs from the server's"
        );
    }
    let mut response = server.stream().await?;
    let mut parser = sse::Parser::default();
    loop {
        let chunk = tokio::select! {
            () = shutdown.cancelled() => return Ok(()),
            chunk = response.chunk() => chunk?,
        };
        let Some(chunk) = chunk else {
            return Ok(());
        };
        for event in parser.feed(&chunk).map_err(AgentError::Stream)? {
            match event.event.as_str() {
                "hello" => {
                    *failures = 0;
                    tracing::info!(printer_id = %reply.printer_id, "connected; waiting for labels");
                }
                "job" => match serde_json::from_str::<OfferedJob>(&event.data) {
                    Ok(job) => {
                        tracing::debug!(job = %job.id, expires_at = %job.expires_at, "offered");
                        // Full means busy: the server offers it again.
                        if jobs.try_send(job.id).is_err() {
                            tracing::debug!(job = %job.id, "busy; it will be offered again");
                        }
                    }
                    Err(err) => tracing::warn!(error = %err, "unreadable job event"),
                },
                other => tracing::debug!(event = other, "ignoring event"),
            }
        }
    }
}

async fn heartbeats(
    server: Server,
    cups: Cups,
    printer: Registration,
    shutdown: CancellationToken,
) {
    let mut tick = interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
    let mut last = None;
    loop {
        tokio::select! {
            () = shutdown.cancelled() => return,
            _ = tick.tick() => {}
        }
        let (queue_state, detail) = cups.state().await;
        if last != Some(queue_state) {
            tracing::info!(state = ?queue_state, detail = detail.as_deref().unwrap_or(""), "printer queue");
            last = Some(queue_state);
        }
        let beat = Heartbeat {
            printer: printer.clone(),
            queue_state,
            detail,
        };
        if let Err(err) = server.heartbeat(&beat).await {
            tracing::warn!(error = %err, "heartbeat failed");
        }
    }
}

async fn work(
    server: Server,
    cups: Cups,
    mut jobs: mpsc::Receiver<Uuid>,
    shutdown: CancellationToken,
) {
    let mut handled = Recent::default();
    loop {
        let id = tokio::select! {
            () = shutdown.cancelled() => return,
            id = jobs.recv() => match id {
                Some(id) => id,
                None => return,
            },
        };
        if handled.contains(id) {
            continue;
        }
        // A job in hand is finished even during shutdown: a claimed job
        // must be printed and reported, not left half done.
        match handle(&server, &cups, id).await {
            Ok(()) => handled.insert(id),
            Err(err) => {
                tracing::warn!(job = %id, error = %err, "will try again if it is offered again");
            }
        }
    }
}

/// Claim, check, print, report.
async fn handle(server: &Server, cups: &Cups, id: Uuid) -> Result<(), AgentError> {
    let (job, received) = match server.claim(id).await? {
        Claim::Mine(job, received) => (job, received),
        Claim::Refused(reason) => {
            tracing::info!(job = %id, reason = %reason, "not printing");
            return Ok(());
        }
    };
    let outcome = match check(&job, received) {
        Ok(left) => match printer_ready(cups).await {
            // CUPS gives up on it when the label expires.
            Ok(()) => {
                let left = left.saturating_sub(received.elapsed());
                cups.print(&job.zpl, &format!("thuis-{id}"), Some(left))
                    .await
            }
            Err(reason) => Err(reason),
        },
        Err(reason) => Err(reason),
    };
    match &outcome {
        Ok(()) => tracing::info!(job = %id, copies = job.copies, "printed"),
        Err(reason) => tracing::warn!(job = %id, reason = %reason, "not printed"),
    }
    let error = outcome.err();
    let mut tries = 0;
    loop {
        tries += 1;
        match server.report(id, error.as_deref()).await {
            Ok(()) => return Ok(()),
            Err(err @ AgentError::Unauthorized(_)) => return Err(err),
            // The server has its answer (or gave up on this one): done.
            Err(
                err @ AgentError::Server {
                    status: 400..=499, ..
                },
            ) => {
                tracing::warn!(job = %id, error = %err, "the server did not take the result");
                return Ok(());
            }
            Err(err) if tries >= REPORT_TRIES => {
                tracing::error!(job = %id, error = %err, "could not report the result");
                // Printed (or not) either way: never print it twice.
                return Ok(());
            }
            Err(err) => {
                tracing::warn!(job = %id, error = %err, "reporting failed; trying again");
                tokio::time::sleep(backoff(tries, getrandom::u64().unwrap_or(0))).await;
            }
        }
    }
}

/// A claimed label prints only before its expiry (measured from the
/// server's clock at the claim, so this computer's clock does not matter)
/// and only if it is a plain ZPL document. Returns its lifetime from the
/// claim.
fn check(job: &ClaimedJob, received: std::time::Instant) -> Result<Duration, String> {
    let left = (job.expires_at - job.server_time)
        .to_std()
        .map_err(|_| "the label had expired before it was claimed".to_owned())?;
    if received.elapsed() >= left {
        return Err("the label expired before it reached the printer".to_owned());
    }
    label::validate(&job.zpl)?;
    Ok(left)
}

/// What `lpstat` says just before printing: a printer that is off, stopped
/// or gone fails the label now (CUPS would accept it, and "printed" would
/// be a lie until the printer came back, hours later).
async fn printer_ready(cups: &Cups) -> Result<(), String> {
    let (state, detail) = cups.state().await;
    match state.refusal() {
        None => Ok(()),
        Some(why) => Err(match detail {
            Some(detail) => format!("{why} ({detail})"),
            None => why.to_owned(),
        }),
    }
}

/// The last [`REMEMBERED`] handled job ids.
#[derive(Debug, Default)]
struct Recent {
    set: HashSet<Uuid>,
    order: VecDeque<Uuid>,
}

impl Recent {
    fn contains(&self, id: Uuid) -> bool {
        self.set.contains(&id)
    }

    fn insert(&mut self, id: Uuid) {
        if self.set.insert(id) {
            self.order.push_back(id);
            if self.order.len() > REMEMBERED
                && let Some(old) = self.order.pop_front()
            {
                self.set.remove(&old);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn backoff_grows_to_a_minute_with_jitter() {
        assert_eq!(backoff(1, 0), Duration::from_secs(1));
        assert_eq!(
            backoff(1, u64::MAX),
            Duration::from_millis(1000 + u64::MAX % 1001)
        );
        assert!(backoff(1, 999) <= Duration::from_secs(2));
        assert_eq!(backoff(3, 0), Duration::from_secs(4));
        assert_eq!(backoff(6, 0), Duration::from_secs(30));
        for failures in [7, 20, u32::MAX] {
            assert_eq!(backoff(failures, 0), Duration::from_secs(30));
            assert_eq!(backoff(failures, 30_000), Duration::from_secs(60));
            assert!(backoff(failures, u64::MAX) <= Duration::from_secs(60));
        }
        assert_eq!(backoff(0, 0), backoff(1, 0));
    }

    #[test]
    fn expired_or_odd_labels_are_not_printed() {
        let now = Utc::now();
        let job = |left: i64, zpl: &str| ClaimedJob {
            id: Uuid::now_v7(),
            copies: 1,
            expires_at: now + chrono::Duration::seconds(left),
            server_time: now,
            zpl: zpl.to_owned(),
        };
        let fresh = std::time::Instant::now();
        assert!(check(&job(60, "^XA^XZ"), fresh).is_ok());
        assert!(check(&job(-1, "^XA^XZ"), fresh).is_err());
        assert!(check(&job(0, "^XA^XZ"), fresh).is_err());
        assert!(check(&job(60, "~JUF"), fresh).is_err());
        let stale = std::time::Instant::now()
            .checked_sub(Duration::from_secs(61))
            .unwrap();
        assert!(check(&job(60, "^XA^XZ"), stale).is_err());
    }

    #[test]
    fn handled_jobs_are_remembered_for_a_while() {
        let mut recent = Recent::default();
        let first = Uuid::now_v7();
        recent.insert(first);
        recent.insert(first);
        assert!(recent.contains(first));
        for _ in 0..REMEMBERED {
            recent.insert(Uuid::now_v7());
        }
        assert!(!recent.contains(first));
        assert_eq!(recent.set.len(), REMEMBERED);
    }
}
