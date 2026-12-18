//! Notifications: what a person is told, in the app and by Apple push
//! (`core.notifications`).
//!
//! **Owner: events workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! # Telling someone
//!
//! ```ignore
//! notifications::notify(&mut tx, job.requested_by, &NewNotification::new(
//!         "printing.job_printed",                     // stable kind: the app's string key
//!         "The label is printed",                     // English fallback
//!     )
//!     .body(&format!("{} came out of {}", title, printer))
//!     .loc_args([title.as_str(), printer.as_str()])   // fill the app's nl/en strings
//!     .in_space(job.space_id)
//!     .data(json!({ "job_id": job.id }))).await?;
//! ```
//!
//! Inserting needs system context or the admin (the system identity is the
//! admin, so scheduled jobs and subscription handlers acting as the system
//! may notify). [`notify`] only notifies an active person who can still see
//! the space; [`notify_admins`] tells every admin ("Backup failed").
//!
//! Every new notification, however it was inserted, becomes a
//! `notification.created` outbox event for that person only (open screens
//! update) and is pushed by the delivery worker to every signed-in device of
//! theirs (`pushed_at`, `push_result`).
//!
//! # Wording
//!
//! `kind` is stable: the iOS app shows its localised `"<kind>.title"` and
//! `"<kind>.body"` strings (APNs `title-loc-key`/`loc-key`), filled with
//! `loc_args` in order (`%@`, or `%1$@`). `title` and `body` are plain
//! English fallbacks for the web and for older apps. Keep both free of
//! secrets: they appear on lock screens.

mod apns;
mod deliver;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thuis_db::{PgConnection, ScopedDb};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

pub use apns::{
    ApnsClient, ApnsConfig, ApnsEnvironment, FakePushSender, Push, PushContent, PushFuture,
    PushOutcome, PushSender, build_payload, classify,
};
pub use deliver::{DeliveryReport, deliver_pending};

/// Permissions this area checks: none. People read their own notifications;
/// only the kernel and the admin create them.
pub const PERMISSIONS: &[crate::Permission] = &[];

use crate::boot::Boot;
use crate::error::{Error, Result};
use crate::events::{self, NewEvent, Wakeups, config_error};
use crate::ids::new_id;
use crate::page::{Page, PageQuery};
use crate::permission::is_valid_key;

/// `NOTIFY` channel: a notification was inserted (trigger
/// `core.notifications_announce`).
pub(crate) const CHANNEL_NOTIFICATIONS: &str = "thuis_notifications";

const TITLE_MAX: usize = 200;
const BODY_MAX: usize = 2000;
const DATA_MAX_BYTES: usize = 4096;
const LOC_ARGS_MAX: usize = 10;

/// A notification to create.
#[derive(Debug, Clone, PartialEq)]
pub struct NewNotification<'a> {
    /// `<module>.<what>`: `printing.job_printed`. The app's string key.
    pub kind: &'a str,
    /// English fallback title (cut at 200 characters).
    pub title: &'a str,
    /// English fallback text (cut at 2000 characters).
    pub body: &'a str,
    /// Arguments for the localised strings, in order (at most 10).
    pub loc_args: Vec<String>,
    /// What the app needs to open the right screen (ids; at most 4 KiB).
    pub data: serde_json::Value,
    /// The space it is about.
    pub space_id: Option<Uuid>,
}

impl<'a> NewNotification<'a> {
    /// A notification of `kind` with an English fallback `title`.
    pub fn new(kind: &'a str, title: &'a str) -> Self {
        Self {
            kind,
            title,
            body: "",
            loc_args: Vec::new(),
            data: serde_json::Value::Object(serde_json::Map::new()),
            space_id: None,
        }
    }

    /// English fallback text.
    pub fn body(mut self, body: &'a str) -> Self {
        self.body = body;
        self
    }

    /// Arguments for the localised strings.
    pub fn loc_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.loc_args = args.into_iter().map(Into::into).collect();
        self
    }

    /// Data for the app.
    pub fn data(mut self, data: serde_json::Value) -> Self {
        self.data = data;
        self
    }

    /// About something in `space_id`.
    pub fn in_space(mut self, space_id: Uuid) -> Self {
        self.space_id = Some(space_id);
        self
    }

    fn checked(&self) -> Result<(String, String)> {
        if !is_valid_key(self.kind) {
            return Err(Error::internal(format!(
                "notification kind {:?} must look like <module>.<what>",
                self.kind
            )));
        }
        let title = cut(self.title, TITLE_MAX);
        if title.trim().is_empty() {
            return Err(Error::internal("a notification needs a title"));
        }
        if self.loc_args.len() > LOC_ARGS_MAX {
            return Err(Error::internal("at most 10 localisation arguments"));
        }
        if self.data.to_string().len() > DATA_MAX_BYTES {
            return Err(Error::internal("notification data is larger than 4 KiB"));
        }
        Ok((title, cut(self.body, BODY_MAX)))
    }
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Notifies `user_id`, inside the caller's transaction (system context, or
/// a `ScopedTx` of the admin or the system identity). Returns `None`, and
/// notifies nobody, when they are not an active person or can no longer see
/// `space_id`.
pub async fn notify(
    conn: &mut PgConnection,
    user_id: Uuid,
    notification: &NewNotification<'_>,
) -> Result<Option<Uuid>> {
    let (title, body) = notification.checked()?;
    let id = new_id();
    let inserted = sqlx::query!(
        r#"
        INSERT INTO core.notifications (id, user_id, space_id, kind, title, body, data, loc_args)
        SELECT $1, u.id, $3, $4, $5, $6, $7, $8
        FROM core.users u
        WHERE u.id = $2 AND u.status = 'active' AND u.kind = 'person'
          AND ($3::uuid IS NULL OR u.is_admin OR EXISTS (
                SELECT 1 FROM core.space_members m
                JOIN core.spaces s ON s.id = m.space_id
                WHERE m.user_id = u.id AND m.space_id = $3
                  AND (m.expires_at IS NULL OR m.expires_at > now())
                  AND s.deleted_at IS NULL))
        "#,
        id,
        user_id,
        notification.space_id,
        notification.kind,
        title,
        body,
        notification.data,
        &notification.loc_args,
    )
    .execute(conn)
    .await?
    .rows_affected();
    Ok((inserted == 1).then_some(id))
}

/// Notifies every active admin (system context, or the admin's or system
/// identity's `ScopedTx`). Returns how many.
pub async fn notify_admins(
    conn: &mut PgConnection,
    notification: &NewNotification<'_>,
) -> Result<u64> {
    let (title, body) = notification.checked()?;
    Ok(sqlx::query!(
        r#"
        INSERT INTO core.notifications (user_id, space_id, kind, title, body, data, loc_args)
        SELECT u.id, $1, $2, $3, $4, $5, $6
        FROM core.users u
        WHERE u.is_admin AND u.status = 'active' AND u.kind = 'person'
        "#,
        notification.space_id,
        notification.kind,
        title,
        body,
        notification.data,
        &notification.loc_args,
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// One notification, as its person sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Notification {
    /// Notification id.
    pub id: Uuid,
    /// Stable kind: `printing.job_printed`. The app's string key.
    pub kind: String,
    /// English fallback title.
    pub title: String,
    /// English fallback text.
    pub body: String,
    /// Arguments for the localised strings.
    pub loc_args: Vec<String>,
    /// What the app needs to open the right screen.
    #[schema(value_type = Object)]
    pub data: serde_json::Value,
    /// The space it is about.
    pub space_id: Option<Uuid>,
    /// When it was created.
    pub created_at: DateTime<Utc>,
    /// When they read it.
    pub read_at: Option<DateTime<Utc>>,
}

/// `?unread=true`.
#[derive(Debug, Clone, Copy, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct NotificationFilter {
    /// Only unread ones.
    pub unread: Option<bool>,
}

/// The acting person's own notifications, newest first.
pub async fn list_own(
    db: &ScopedDb,
    filter: NotificationFilter,
    page: &PageQuery,
) -> Result<Page<Notification>> {
    let mut tx = db.begin().await?;
    // Explicit owner filter: the admin's context reads everyone's.
    let rows = sqlx::query_as!(
        Notification,
        r#"
        SELECT id, kind, title, body, loc_args, data, space_id, created_at, read_at
        FROM core.notifications
        WHERE user_id = $1
          AND (NOT $2 OR read_at IS NULL)
          AND ($3::uuid IS NULL OR id < $3)
        ORDER BY id DESC
        LIMIT $4
        "#,
        db.user_id(),
        filter.unread.unwrap_or(false),
        page.after,
        page.fetch_limit(),
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Page::from_rows(rows, page, |n| n.id))
}

/// How many of the acting person's notifications are unread.
pub async fn unread_count(db: &ScopedDb) -> Result<i64> {
    let mut tx = db.begin().await?;
    let count = sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!" FROM core.notifications WHERE user_id = $1 AND read_at IS NULL"#,
        db.user_id()
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(count)
}

/// Marks one of the acting person's notifications read (again is fine);
/// [`Error::NotFound`] when it is not theirs. Their other screens hear about
/// it (`notification.read`).
pub async fn mark_read(db: &ScopedDb, id: Uuid) -> Result<()> {
    let mut tx = db.begin().await?;
    let found = sqlx::query_scalar!(
        r#"
        UPDATE core.notifications SET read_at = coalesce(read_at, now())
        WHERE id = $1 AND user_id = $2
        RETURNING (read_at = now()) AS "changed!"
        "#,
        id,
        db.user_id()
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::not_found("notification"))?;
    if found {
        events::emit(
            &mut tx,
            &NewEvent::new("notification.read")
                .for_person(db.user_id())
                .about("notification", id)
                .payload(serde_json::json!({ "ids": [id] })),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Marks all of the acting person's notifications read; returns how many
/// changed.
pub async fn mark_all_read(db: &ScopedDb) -> Result<u64> {
    let mut tx = db.begin().await?;
    let changed = sqlx::query!(
        "UPDATE core.notifications SET read_at = now() WHERE user_id = $1 AND read_at IS NULL",
        db.user_id()
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed > 0 {
        events::emit(
            &mut tx,
            &NewEvent::new("notification.read")
                .for_person(db.user_id())
                .payload(serde_json::json!({ "all": true })),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(changed)
}

/// Start-up hook (see [`boot::start`](crate::boot::start)): reads the APNs
/// settings (all or none; the key is loaded now, so a bad key stops start-up)
/// and spawns the push worker.
pub(crate) async fn start(boot: &mut Boot<'_>) -> Result<()> {
    let sender: Option<std::sync::Arc<dyn PushSender>> =
        match ApnsConfig::load(boot.env).map_err(config_error)? {
            Some(config) => Some(std::sync::Arc::new(ApnsClient::new(&config)?)),
            None => None,
        };
    let wakeups = boot
        .services
        .get::<Wakeups>()
        .map(|w| (*w).clone())
        .unwrap_or_default();
    boot.tasks.spawn(
        "notifications.push",
        deliver::run(boot.db.clone(), sender, wakeups, boot.tasks.cancellation()),
    );
    Ok(())
}
