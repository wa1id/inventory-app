//! The event hub: dispatched events, passed to every open SSE stream whose
//! person may see them.
//!
//! One hub per process. The dispatcher (any process) sends the ids of what it
//! dispatched on `NOTIFY thuis_sse`; the hub loads those rows once and
//! broadcasts them; each [`EventStream`] filters with [`Access::allows`],
//! the same rules as `core.events`' read policy. A stream re-reads its
//! person's access at least every `refresh` (30 s) and immediately when an
//! event that may change it passes (space, membership, person, session), and
//! ends when the session is revoked or expires or the person is disabled.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use thuis_db::{Database, SessionContext};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::Event;
use crate::actor::Actor;
use crate::error::{Error, Result};

/// Hub settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubConfig {
    /// Open streams per person; opening one more closes their oldest.
    pub max_streams_per_person: usize,
    /// How often a stream re-reads its person's access (at most 30 s).
    pub refresh: Duration,
    /// Most events replayed after `Last-Event-ID` (or after falling behind);
    /// beyond that the stream sends `reset` and the client reloads.
    pub replay_limit: usize,
    /// Events buffered per process for slow streams.
    pub buffer: usize,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            max_streams_per_person: 5,
            refresh: Duration::from_secs(30),
            replay_limit: 500,
            buffer: 1024,
        }
    }
}

/// What one person may receive: the rules of `core.events`' read policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    user_id: Uuid,
    is_admin: bool,
    /// Spaces they can read, with the end of their membership.
    spaces: HashMap<Uuid, Option<DateTime<Utc>>>,
}

impl Access {
    /// Reads a person's current access (system context): `None` when they
    /// are not an active person, or `session_id` is revoked or expired.
    pub async fn load(
        db: &Database,
        user_id: Uuid,
        session_id: Option<Uuid>,
    ) -> Result<Option<Self>> {
        let mut tx = db.system().begin().await?;
        let user = sqlx::query!(
            r#"SELECT is_admin, (status = 'active' AND kind = 'person') AS "active!"
               FROM core.users WHERE id = $1"#,
            user_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(user) = user.filter(|u| u.active) else {
            tx.rollback().await?;
            return Ok(None);
        };
        if let Some(session_id) = session_id {
            let live = sqlx::query_scalar!(
                r#"SELECT EXISTS (
                       SELECT 1 FROM core.sessions
                       WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL
                         AND (expires_at IS NULL OR expires_at > now())
                   ) AS "live!""#,
                session_id,
                user_id
            )
            .fetch_one(&mut *tx)
            .await?;
            if !live {
                tx.rollback().await?;
                return Ok(None);
            }
        }
        let rows = sqlx::query!(
            r#"
            SELECT m.space_id, m.expires_at
            FROM core.space_members m
            JOIN core.spaces s ON s.id = m.space_id
            WHERE m.user_id = $1
              AND (m.expires_at IS NULL OR m.expires_at > now())
              AND s.deleted_at IS NULL
            "#,
            user_id
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Some(Self {
            user_id,
            is_admin: user.is_admin,
            spaces: rows
                .into_iter()
                .map(|r| (r.space_id, r.expires_at))
                .collect(),
        }))
    }

    /// Whether this person may receive `event` now.
    pub fn allows(&self, event: &Event) -> bool {
        self.allows_at(event, Utc::now())
    }

    /// Whether this person may receive `event` at `now` (memberships expire).
    pub fn allows_at(&self, event: &Event, now: DateTime<Utc>) -> bool {
        match event.recipient_id {
            Some(recipient) => recipient == self.user_id,
            None if self.is_admin => true,
            None => event.space_id.is_some_and(|space| {
                self.spaces
                    .get(&space)
                    .is_some_and(|until| until.is_none_or(|t| t > now))
            }),
        }
    }

    /// The person.
    pub fn user_id(&self) -> Uuid {
        self.user_id
    }

    /// Whether they are the admin.
    pub fn is_admin(&self) -> bool {
        self.is_admin
    }
}

/// Event types (and entities) whose events may change who sees what; every
/// stream re-reads its access when one passes (whoever it is addressed
/// to). Authz emits `space.*` (`space.created`, `space.renamed`,
/// `space.deleted`, `space.restored`, `space.purged`, `space.member_added`,
/// `space.member_changed`, `space.member_removed`, `space.member_left`)
/// about entities `space` and `space_member`, and `person.deactivated`,
/// `person.admin_granted` and `person.admin_revoked` about `person`.
/// Identity emits `identity.session_revoked` about `session` for every
/// revoked session (sign-out, "sign out this device", an agent token). So
/// a revoked session's stream ends as soon as the event is dispatched;
/// only an expiring session or membership waits for the periodic check
/// (`THUIS_SSE_REFRESH_SECONDS`).
const ACCESS_EVENT_PREFIXES: &[&str] = &["space.", "person.", "identity."];
const ACCESS_ENTITIES: &[&str] = &["space", "space_member", "person", "session"];

fn affects_access(event: &Event) -> bool {
    ACCESS_EVENT_PREFIXES
        .iter()
        .any(|p| event.event_type.starts_with(p))
        || event
            .entity
            .as_deref()
            .is_some_and(|e| ACCESS_ENTITIES.contains(&e))
}

enum Pump {
    Dispatched(Vec<Uuid>),
    CatchUp,
}

struct Registration {
    id: u64,
    evict: CancellationToken,
}

struct Inner {
    db: Database,
    config: HubConfig,
    live: broadcast::Sender<Arc<Event>>,
    pump: mpsc::UnboundedSender<Pump>,
    streams: Mutex<HashMap<Uuid, VecDeque<Registration>>>,
    next_id: AtomicU64,
    shutdown: CancellationToken,
}

/// The process's event hub (a service: `services.require::<EventHub>()`).
#[derive(Clone)]
pub struct EventHub {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for EventHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventHub")
            .field("config", &self.inner.config)
            .finish_non_exhaustive()
    }
}

impl EventHub {
    /// A hub and the task that feeds it (spawn it). Streams end when
    /// `shutdown` is cancelled.
    pub fn new(
        db: Database,
        config: HubConfig,
        shutdown: CancellationToken,
    ) -> (Self, impl Future<Output = ()> + Send + 'static) {
        let (live, _) = broadcast::channel(config.buffer.max(16));
        let (pump_tx, pump_rx) = mpsc::unbounded_channel();
        let inner = Arc::new(Inner {
            db: db.clone(),
            config,
            live: live.clone(),
            pump: pump_tx,
            streams: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            shutdown: shutdown.clone(),
        });
        (Self { inner }, pump(db, live, pump_rx, shutdown))
    }

    /// Events with these ids were dispatched (from `NOTIFY thuis_sse`).
    pub(crate) fn dispatched(&self, ids: Vec<Uuid>) {
        if !ids.is_empty() {
            let _ = self.inner.pump.send(Pump::Dispatched(ids));
        }
    }

    /// Wake-ups may have been lost: look at what was dispatched recently.
    pub(crate) fn catch_up(&self) {
        let _ = self.inner.pump.send(Pump::CatchUp);
    }

    /// Number of open streams of `user_id`.
    pub fn open_streams(&self, user_id: Uuid) -> usize {
        self.streams().get(&user_id).map_or(0, VecDeque::len)
    }

    fn streams(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, VecDeque<Registration>>> {
        self.inner
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens a stream for `actor`. With `last_event_id`, first replays what
    /// they missed after it (read through row-level security as them), or
    /// starts with [`StreamItem::Reset`] when that is too much.
    pub async fn open(&self, actor: &Actor, last_event_id: Option<Uuid>) -> Result<EventStream> {
        // Subscribe first: nothing dispatched during the replay is lost.
        let rx = self.inner.live.subscribe();
        let access = Access::load(&self.inner.db, actor.user_id(), Some(actor.session_id()))
            .await?
            .ok_or(Error::Unauthenticated)?;

        let evict = CancellationToken::new();
        let registration = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut streams = self.streams();
            let open = streams.entry(actor.user_id()).or_default();
            while open.len() >= self.inner.config.max_streams_per_person.max(1) {
                if let Some(oldest) = open.pop_front() {
                    oldest.evict.cancel();
                }
            }
            open.push_back(Registration {
                id: registration,
                evict: evict.clone(),
            });
        }

        let mut stream = EventStream {
            hub: self.clone(),
            registration,
            ctx: actor.session_context(),
            session_id: actor.session_id(),
            access,
            rx,
            backlog: VecDeque::new(),
            reset: false,
            seen: Seen::new(4096),
            last_id: last_event_id,
            refresh_at: Instant::now() + self.inner.config.refresh,
            evict,
            end: None,
        };
        if let Some(after) = last_event_id {
            stream.replay(after).await;
        }
        Ok(stream)
    }
}

/// Why a stream ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEnd {
    /// The server is shutting down.
    Shutdown,
    /// The person opened more streams than allowed; this was their oldest.
    Replaced,
    /// The session was revoked or expired, or the person was disabled.
    AccessLost,
}

/// What a stream yields.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamItem {
    /// An event the person may see.
    Event(Arc<Event>),
    /// Events were missed (too many to replay): reload what is on screen.
    Reset,
}

/// One open stream (one SSE connection).
pub struct EventStream {
    hub: EventHub,
    registration: u64,
    ctx: SessionContext,
    session_id: Uuid,
    access: Access,
    rx: broadcast::Receiver<Arc<Event>>,
    backlog: VecDeque<Arc<Event>>,
    reset: bool,
    seen: Seen,
    last_id: Option<Uuid>,
    refresh_at: Instant,
    evict: CancellationToken,
    end: Option<StreamEnd>,
}

impl std::fmt::Debug for EventStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventStream")
            .field("user_id", &self.ctx.user_id)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

enum Woke {
    Stop(StreamEnd),
    Refresh,
    Received(std::result::Result<Arc<Event>, RecvError>),
}

impl EventStream {
    /// The next event for this person; `None` once the stream ended (see
    /// [`EventStream::end_reason`]).
    pub async fn next(&mut self) -> Option<StreamItem> {
        loop {
            if self.end.is_some() {
                return None;
            }
            if self.reset {
                self.reset = false;
                return Some(StreamItem::Reset);
            }
            if let Some(event) = self.backlog.pop_front() {
                if let Some(item) = self.offer(event) {
                    return Some(item);
                }
                continue;
            }
            if Instant::now() >= self.refresh_at {
                self.refresh().await;
                continue;
            }
            let shutdown = self.hub.inner.shutdown.clone();
            let evict = self.evict.clone();
            let refresh_at = self.refresh_at;
            let woke = tokio::select! {
                biased;
                () = shutdown.cancelled() => Woke::Stop(StreamEnd::Shutdown),
                () = evict.cancelled() => Woke::Stop(StreamEnd::Replaced),
                () = tokio::time::sleep_until(refresh_at) => Woke::Refresh,
                received = self.rx.recv() => Woke::Received(received),
            };
            match woke {
                Woke::Stop(reason) => self.end = Some(reason),
                Woke::Refresh => self.refresh().await,
                Woke::Received(Ok(event)) => {
                    if affects_access(&event) {
                        self.refresh().await;
                    }
                    self.backlog.push_back(event);
                }
                Woke::Received(Err(RecvError::Lagged(missed))) => {
                    tracing::debug!(missed, "event stream fell behind; replaying");
                    match self.last_id {
                        Some(after) => self.replay(after).await,
                        None => self.reset = true,
                    }
                }
                Woke::Received(Err(RecvError::Closed)) => self.end = Some(StreamEnd::Shutdown),
            }
        }
    }

    /// Why the stream ended, once [`EventStream::next`] returned `None`.
    pub fn end_reason(&self) -> Option<StreamEnd> {
        self.end
    }

    fn offer(&mut self, event: Arc<Event>) -> Option<StreamItem> {
        if !self.access.allows(&event) || !self.seen.insert(event.id) {
            return None;
        }
        if self.last_id.is_none_or(|last| event.id > last) {
            self.last_id = Some(event.id);
        }
        Some(StreamItem::Event(event))
    }

    async fn refresh(&mut self) {
        let config = self.hub.inner.config;
        match Access::load(&self.hub.inner.db, self.ctx.user_id, Some(self.session_id)).await {
            Ok(Some(access)) => {
                self.access = access;
                self.refresh_at = Instant::now() + config.refresh;
            }
            Ok(None) => self.end = Some(StreamEnd::AccessLost),
            Err(err) => {
                tracing::warn!(error = %err, "cannot re-read access for an event stream");
                self.refresh_at = Instant::now() + config.refresh.min(Duration::from_secs(5));
            }
        }
    }

    /// Events after `after` that this person can read (row-level security),
    /// queued before live ones; too many means [`StreamItem::Reset`].
    async fn replay(&mut self, after: Uuid) {
        let limit = self.hub.inner.config.replay_limit;
        match replay(&self.hub.inner.db, self.ctx, after, limit).await {
            Ok(Some(events)) => self.backlog.extend(events.into_iter().map(Arc::new)),
            Ok(None) => self.reset = true,
            Err(err) => {
                tracing::warn!(error = %err, "cannot replay events for a stream");
                self.reset = true;
            }
        }
    }
}

impl Drop for EventStream {
    fn drop(&mut self) {
        let mut streams = self.hub.streams();
        if let Some(open) = streams.get_mut(&self.ctx.user_id) {
            open.retain(|r| r.id != self.registration);
            if open.is_empty() {
                streams.remove(&self.ctx.user_id);
            }
        }
    }
}

async fn replay(
    db: &Database,
    ctx: SessionContext,
    after: Uuid,
    limit: usize,
) -> Result<Option<Vec<Event>>> {
    let mut tx = db.scoped(ctx).begin().await?;
    let events = sqlx::query_as!(
        Event,
        r#"
        SELECT id, type AS event_type, space_id, entity, entity_id, actor_id, recipient_id,
               at, payload
        FROM core.events
        WHERE id > $1
        ORDER BY id
        LIMIT $2
        "#,
        after,
        i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1),
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((events.len() <= limit).then_some(events))
}

/// Ids already passed on (bounded).
struct Seen {
    set: HashSet<Uuid>,
    order: VecDeque<Uuid>,
    capacity: usize,
}

impl Seen {
    fn new(capacity: usize) -> Self {
        Self {
            set: HashSet::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    /// False when `id` was seen.
    fn insert(&mut self, id: Uuid) -> bool {
        if !self.set.insert(id) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
        true
    }
}

/// Loads dispatched events once per process and broadcasts them.
async fn pump(
    db: Database,
    live: broadcast::Sender<Arc<Event>>,
    mut rx: mpsc::UnboundedReceiver<Pump>,
    shutdown: CancellationToken,
) {
    let mut seen = Seen::new(8192);
    loop {
        let first = tokio::select! {
            () = shutdown.cancelled() => return,
            message = rx.recv() => message,
        };
        let Some(first) = first else { return };
        let mut ids = Vec::new();
        let mut catch_up = false;
        let mut take = |message: Pump| match message {
            Pump::Dispatched(more) => ids.extend(more),
            Pump::CatchUp => catch_up = true,
        };
        take(first);
        while let Ok(message) = rx.try_recv() {
            take(message);
        }

        let mut attempt = 0;
        let events = loop {
            let loaded = if catch_up {
                load_recent(&db).await
            } else {
                load(&db, &ids).await
            };
            match loaded {
                Ok(events) => break events,
                Err(err) => {
                    attempt += 1;
                    tracing::warn!(error = %err, attempt, "cannot load dispatched events");
                    if attempt >= 3 {
                        break Vec::new();
                    }
                    // A retry looks at everything recent.
                    catch_up = true;
                    tokio::select! {
                        () = shutdown.cancelled() => return,
                        () = tokio::time::sleep(Duration::from_secs(1)) => {}
                    }
                }
            }
        };
        for event in events {
            if seen.insert(event.id) {
                // No receivers is fine: nobody has a stream open.
                let _ = live.send(Arc::new(event));
            }
        }
    }
}

async fn load(db: &Database, ids: &[Uuid]) -> Result<Vec<Event>> {
    let mut tx = db.system().begin().await?;
    let events = sqlx::query_as!(
        Event,
        r#"
        SELECT id, type AS event_type, space_id, entity, entity_id, actor_id, recipient_id,
               at, payload
        FROM core.events
        WHERE id = ANY($1)
        ORDER BY id
        "#,
        ids
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(events)
}

async fn load_recent(db: &Database) -> Result<Vec<Event>> {
    let mut tx = db.system().begin().await?;
    let events = sqlx::query_as!(
        Event,
        r#"
        SELECT id, type AS event_type, space_id, entity, entity_id, actor_id, recipient_id,
               at, payload
        FROM core.events
        WHERE dispatched_at > now() - interval '2 minutes'
        ORDER BY id
        LIMIT 2000
        "#,
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(space: Option<Uuid>, recipient: Option<Uuid>) -> Event {
        Event {
            id: Uuid::now_v7(),
            event_type: "demo.note.created".into(),
            space_id: space,
            entity: None,
            entity_id: None,
            actor_id: None,
            recipient_id: recipient,
            at: Utc::now(),
            payload: serde_json::json!({}),
        }
    }

    #[test]
    fn the_filter_follows_the_read_policy() {
        let me = Uuid::now_v7();
        let other = Uuid::now_v7();
        let mine = Uuid::now_v7();
        let theirs = Uuid::now_v7();
        let leaving = Uuid::now_v7();
        let now = Utc::now();
        let access = Access {
            user_id: me,
            is_admin: false,
            spaces: [
                (mine, None),
                (leaving, Some(now + chrono::Duration::seconds(10))),
            ]
            .into_iter()
            .collect(),
        };
        assert!(access.allows_at(&event(Some(mine), None), now));
        assert!(!access.allows_at(&event(Some(theirs), None), now));
        assert!(!access.allows_at(&event(None, None), now));
        // Addressed events: only the recipient, whatever the space.
        assert!(access.allows_at(&event(None, Some(me)), now));
        assert!(access.allows_at(&event(Some(theirs), Some(me)), now));
        assert!(!access.allows_at(&event(Some(mine), Some(other)), now));
        // A membership that ends stops granting at its end.
        assert!(access.allows_at(&event(Some(leaving), None), now));
        assert!(!access.allows_at(
            &event(Some(leaving), None),
            now + chrono::Duration::seconds(11)
        ));

        let admin = Access {
            user_id: other,
            is_admin: true,
            spaces: HashMap::new(),
        };
        assert!(admin.allows_at(&event(Some(theirs), None), now));
        assert!(admin.allows_at(&event(None, None), now));
        assert!(!admin.allows_at(&event(None, Some(me)), now));
    }

    #[test]
    fn membership_events_trigger_a_refresh() {
        let mut e = event(None, None);
        e.event_type = "space.member_removed".into();
        assert!(affects_access(&e));
        e.event_type = "demo.note.created".into();
        assert!(!affects_access(&e));
        e.entity = Some("space_member".into());
        assert!(affects_access(&e));
    }

    #[test]
    fn seen_ids_are_bounded() {
        let mut seen = Seen::new(2);
        let (a, b, c) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        assert!(seen.insert(a));
        assert!(!seen.insert(a));
        assert!(seen.insert(b));
        assert!(seen.insert(c));
        assert!(seen.insert(a), "the oldest id was forgotten");
    }
}
