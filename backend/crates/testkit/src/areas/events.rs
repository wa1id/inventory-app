//! Fixtures of the events workstream: outbox rows, device tokens, an SSE
//! reader for `GET /api/v1/events`, and a polling helper for background work.
//!
//! ```ignore
//! let app = TestApp::new().await;
//! let mut stream = SseReader::open(&app, &token, None).await;
//! app.db.insert_event("demo.note.created", Some(space)).await;
//! let frame = stream.next_event(Duration::from_secs(10)).await.expect("an event");
//! assert_eq!(frame.event.as_deref(), Some("demo.note.created"));
//! ```

use std::future::Future;
use std::time::Duration;

use axum::body::{Body, BodyDataStream};
use futures_util::StreamExt;
use http::{Request, StatusCode, header};
use tokio::time::Instant;
use uuid::Uuid;

use crate::{TestApp, TestDb};

/// How long a test waits for background work (dispatch, jobs, push) at
/// most; it usually takes milliseconds.
pub const BACKGROUND: Duration = Duration::from_secs(10);

impl TestDb {
    /// Inserts an outbox row directly (system context), the way kernel areas
    /// that do not call `events::emit` do. Returns its id.
    pub async fn insert_event(&self, event_type: &str, space: Option<Uuid>) -> Uuid {
        self.insert_event_for(event_type, space, None).await
    }

    /// Like [`TestDb::insert_event`], addressed to one person.
    pub async fn insert_event_for(
        &self,
        event_type: &str,
        space: Option<Uuid>,
        recipient: Option<Uuid>,
    ) -> Uuid {
        let mut tx = self.system().begin().await.expect("begin");
        let id = sqlx::query_scalar!(
            "INSERT INTO core.events (type, space_id, recipient_id) VALUES ($1, $2, $3) RETURNING id",
            event_type,
            space,
            recipient,
        )
        .fetch_one(&mut *tx)
        .await
        .expect("insert event");
        tx.commit().await.expect("commit");
        id
    }

    /// Whether the dispatcher has handled event `id`.
    pub async fn is_dispatched(&self, id: Uuid) -> bool {
        sqlx::query_scalar!(
            r#"SELECT dispatched_at IS NOT NULL AS "done!" FROM core.events WHERE id = $1"#,
            id
        )
        .fetch_one(self.superuser())
        .await
        .expect("read event")
    }

    /// A new app session for `user` that registered `apns_token` for push;
    /// returns the session id.
    pub async fn device(&self, user: Uuid, apns_token: &str) -> Uuid {
        self.session(user).await;
        sqlx::query_scalar!(
            "UPDATE core.sessions SET apns_token = $2 \
             WHERE id = (SELECT id FROM core.sessions WHERE user_id = $1 AND apns_token IS NULL \
                         ORDER BY created_at DESC, id DESC LIMIT 1) \
             RETURNING id",
            user,
            apns_token,
        )
        .fetch_one(self.superuser())
        .await
        .expect("register device")
    }
}

/// Polls `check` every 50 ms until it is true; panics after `timeout`.
pub async fn eventually<F, Fut>(what: &str, timeout: Duration, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + timeout;
    loop {
        if check().await {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// One Server-Sent Events frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SseFrame {
    /// `id:`.
    pub id: Option<String>,
    /// `event:`.
    pub event: Option<String>,
    /// `data:` lines, joined with `\n`.
    pub data: String,
    /// `: comment` lines.
    pub comments: Vec<String>,
    /// `retry:`.
    pub retry: Option<u64>,
}

impl SseFrame {
    fn parse(raw: &str) -> Self {
        let mut frame = Self::default();
        let mut data = Vec::new();
        for line in raw.lines() {
            if let Some(comment) = line.strip_prefix(':') {
                frame.comments.push(comment.trim_start().to_owned());
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "id" => frame.id = Some(value.to_owned()),
                "event" => frame.event = Some(value.to_owned()),
                "data" => data.push(value.to_owned()),
                "retry" => frame.retry = value.parse().ok(),
                _ => {}
            }
        }
        frame.data = data.join("\n");
        frame
    }

    /// Whether it carries an event (not only comments).
    pub fn is_event(&self) -> bool {
        self.event.is_some() || !self.data.is_empty()
    }

    /// `data` as JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.data).expect("frame data is JSON")
    }
}

/// Reads an SSE response frame by frame.
pub struct SseReader {
    body: BodyDataStream,
    buffer: String,
}

impl std::fmt::Debug for SseReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SseReader")
            .field("buffered", &self.buffer.len())
            .finish_non_exhaustive()
    }
}

impl SseReader {
    /// `GET /api/v1/events` with a bearer token (and `Last-Event-ID`);
    /// asserts 200 and `text/event-stream`.
    pub async fn open(app: &TestApp, token: &str, last_event_id: Option<&str>) -> Self {
        let mut request = Request::get("/api/v1/events")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::ACCEPT, "text/event-stream");
        if let Some(id) = last_event_id {
            request = request.header("last-event-id", id);
        }
        let response = app
            .request_stream(request.body(Body::empty()).expect("request"))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/event-stream")
        );
        Self::new(response)
    }

    /// Wraps a streaming response ([`TestApp::request_stream`]).
    pub fn new(response: http::Response<Body>) -> Self {
        Self {
            body: response.into_body().into_data_stream(),
            buffer: String::new(),
        }
    }

    /// The next frame (comments included); `None` on timeout or when the
    /// stream ended.
    pub async fn next_frame(&mut self, timeout: Duration) -> Option<SseFrame> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(end) = self.buffer.find("\n\n") {
                let raw: String = self.buffer.drain(..end + 2).collect();
                return Some(SseFrame::parse(&raw));
            }
            let chunk = tokio::time::timeout_at(deadline, self.body.next())
                .await
                .ok()??
                .ok()?;
            self.buffer.push_str(&String::from_utf8_lossy(&chunk));
        }
    }

    /// The next frame that carries an event (skipping comments); `None` on
    /// timeout or end.
    pub async fn next_event(&mut self, timeout: Duration) -> Option<SseFrame> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let frame = self.next_frame(left).await?;
            if frame.is_event() {
                return Some(frame);
            }
        }
    }

    /// Collects events for `window` (for "nothing else arrived" checks).
    pub async fn events_within(&mut self, window: Duration) -> Vec<SseFrame> {
        let deadline = Instant::now() + window;
        let mut out = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return out;
            }
            match self.next_event(left).await {
                Some(frame) => out.push(frame),
                None => return out,
            }
        }
    }
}
