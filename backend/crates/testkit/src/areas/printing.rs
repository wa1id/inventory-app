//! Fixtures of the printing workstream: printers bound to agent sessions,
//! back-dated jobs, an SSE reader, and the application on a real local port
//! (for the print agent's end-to-end test).

use std::net::SocketAddr;
use std::pin::Pin;
use std::time::Duration;

use axum::body::{Body, HttpBody};
use chrono::{DateTime, Utc};
use thuis_kernel::identity::{session, token};
use thuis_kernel::printing::QueueState;
use thuis_kernel::printing::agent::{self, Heartbeat, PrinterRegistration};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::{TestApp, TestDb};

/// A tiny valid label (`^XA ... ^XZ`) for jobs made by fixtures.
pub const TEST_ZPL: &str = "^XA^FO50,50^A0N,50,50^FDfixture^FS^XZ";

impl TestDb {
    /// `core.sessions.id` of a session token.
    pub async fn session_id_of(&self, token: &str) -> Uuid {
        sqlx::query_scalar("SELECT id FROM core.sessions WHERE token_hash = $1")
            .bind(&token::hash(token)[..])
            .fetch_one(self.superuser())
            .await
            .expect("session of token")
    }

    /// Registers printer `name` for the agent with `agent_token` through the
    /// agent's own heartbeat (queue `ZTC-GK420d`, idle, seen now); returns
    /// its id.
    pub async fn printer(&self, name: &str, agent_token: &str) -> Uuid {
        self.printer_in_state(name, agent_token, QueueState::Idle)
            .await
    }

    /// Like [`TestDb::printer`], with the queue in `state`.
    pub async fn printer_in_state(&self, name: &str, agent_token: &str, state: QueueState) -> Uuid {
        let actor = session::authenticate(&self.system(), agent_token)
            .await
            .expect("authenticate agent")
            .expect("a valid agent token");
        agent::heartbeat(
            &self.system(),
            &actor,
            &Heartbeat {
                printer: PrinterRegistration {
                    name: name.to_owned(),
                    queue: "ZTC-GK420d".to_owned(),
                    model: None,
                },
                queue_state: state,
                detail: None,
            },
        )
        .await
        .expect("printer heartbeat")
        .printer_id
    }

    /// Moves a printer's last sign of life `seconds` into the past.
    pub async fn printer_last_seen_ago(&self, printer: Uuid, seconds: i64) {
        sqlx::query(
            "UPDATE printing.printers SET last_seen_at = now() - make_interval(secs => $2) \
             WHERE id = $1",
        )
        .bind(printer)
        .bind(seconds as f64)
        .execute(self.superuser())
        .await
        .expect("age printer");
    }

    /// A queued job made `created_at` (so it may already be expired: jobs
    /// expire two minutes after creation), written behind row-level
    /// security with [`TEST_ZPL`] as its label. Returns its id.
    pub async fn print_job_created_at(
        &self,
        space: Uuid,
        printer: Uuid,
        created_by: Uuid,
        created_at: DateTime<Utc>,
    ) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO printing.print_jobs \
                 (space_id, printer_id, source_type, copies, payload, idempotency_key, \
                  request_sha256, created_by, created_at, expires_at) \
             VALUES ($1, $2, 'test', 1, $3, $4, $5, $6, $7, $7 + interval '2 minutes') \
             RETURNING id",
        )
        .bind(space)
        .bind(printer)
        .bind(TEST_ZPL.as_bytes())
        .bind(Uuid::now_v7().to_string())
        .bind(&[0u8; 32][..])
        .bind(created_by)
        .bind(created_at)
        .fetch_one(self.superuser())
        .await
        .expect("insert print job")
    }

    /// A job's stored status (behind row-level security).
    pub async fn print_job_status(&self, job: Uuid) -> String {
        sqlx::query_scalar("SELECT status FROM printing.print_jobs WHERE id = $1")
            .bind(job)
            .fetch_one(self.superuser())
            .await
            .expect("job status")
    }
}

/// One server-sent event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// `event:` (`message` when absent).
    pub event: String,
    /// `id:`.
    pub id: Option<String>,
    /// `data:` lines joined with `\n`.
    pub data: String,
}

impl SseEvent {
    /// The data as JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.data).expect("event data is JSON")
    }
}

/// Reads server-sent events from a streaming response
/// ([`TestApp::request_stream`]).
pub struct SseReader {
    body: Body,
    buffer: String,
}

impl std::fmt::Debug for SseReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SseReader").finish_non_exhaustive()
    }
}

impl SseReader {
    /// Reads `response`'s body as an event stream.
    pub fn new(response: http::Response<Body>) -> Self {
        Self {
            body: response.into_body(),
            buffer: String::new(),
        }
    }

    /// The next event (comments skipped), `None` when the stream ended;
    /// panics when nothing comes within `timeout`.
    pub async fn next_event(&mut self, timeout: Duration) -> Option<SseEvent> {
        tokio::time::timeout(timeout, self.read_event())
            .await
            .expect("no server-sent event in time")
    }

    /// Whether the stream ends (or sends nothing) within `timeout` without
    /// another event.
    pub async fn ends_within(&mut self, timeout: Duration) -> bool {
        matches!(
            tokio::time::timeout(timeout, self.read_event()).await,
            Ok(None)
        )
    }

    async fn read_event(&mut self) -> Option<SseEvent> {
        loop {
            while let Some(end) = self.buffer.find("\n\n") {
                let block: String = self.buffer.drain(..end + 2).collect();
                if let Some(event) = parse_block(&block) {
                    return Some(event);
                }
            }
            let frame = std::future::poll_fn(|cx| Pin::new(&mut self.body).poll_frame(cx)).await?;
            let frame = frame.expect("read event stream");
            if let Ok(data) = frame.into_data() {
                self.buffer.push_str(&String::from_utf8_lossy(&data));
            }
        }
    }
}

fn parse_block(block: &str) -> Option<SseEvent> {
    let mut event = None;
    let mut id = None;
    let mut data: Vec<&str> = Vec::new();
    for line in block.lines() {
        if let Some(value) = line.strip_prefix("event:") {
            event = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("id:") {
            id = Some(value.trim().to_owned());
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push(value.strip_prefix(' ').unwrap_or(value));
        }
    }
    if event.is_none() && data.is_empty() {
        return None;
    }
    Some(SseEvent {
        event: event.unwrap_or_else(|| "message".to_owned()),
        id,
        data: data.join("\n"),
    })
}

/// The application served on a real local port, for clients that speak
/// HTTP themselves (the print agent). Stops when dropped.
#[derive(Debug)]
pub struct LocalServer {
    /// `http://127.0.0.1:<port>`.
    pub base_url: String,
    /// The bound address.
    pub addr: SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl TestApp {
    /// Serves this application on 127.0.0.1, on the first free port in
    /// 18100-18199 (the range this machine keeps for such servers), else
    /// any free port.
    pub async fn serve_locally(&self) -> LocalServer {
        let mut listener = None;
        for port in 18100..=18199 {
            if let Ok(bound) = TcpListener::bind(("127.0.0.1", port)).await {
                listener = Some(bound);
                break;
            }
        }
        let listener = match listener {
            Some(listener) => listener,
            None => TcpListener::bind(("127.0.0.1", 0)).await.expect("bind"),
        };
        let addr = listener.local_addr().expect("local address");
        let router = thuis_api::router(self.state().clone());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.ok();
        });
        LocalServer {
            base_url: format!("http://{addr}"),
            addr,
            task,
        }
    }
}
