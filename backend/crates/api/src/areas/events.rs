//! Live updates, notifications and the job queue: the SSE stream
//! (`GET /events`), the signed-in person's notifications (`/notifications`)
//! and the admin's view of background jobs (`/jobs`).
//!
//! **Owner: events workstream.** Mounted under `/api/v1`; this area owns the
//! path prefixes `/events`, `/notifications` and `/jobs`. Device
//! registration for push (`PUT /sessions/current/push`) is identity's.
//!
//! Handlers here may use `state.db().system()` for kernel-internal work;
//! for anything done on behalf of a person, use the [`Db`](crate::Db)
//! extractor.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use futures_util::stream;
use serde::{Deserialize, Serialize};
use thuis_kernel::events::{Event, EventHub, StreamEnd, StreamItem};
use thuis_kernel::jobs::{self, JobFilter, JobStatus, JobView};
use thuis_kernel::notifications::{self, Notification, NotificationFilter};
use thuis_kernel::{Error, Page, PageQuery};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::extract::{Json, Path, Query};
use crate::openapi::tags;
use crate::{ApiResult, AppState, Auth, Db, Problem};

/// Keep-alive comments keep proxies from closing a quiet stream.
const KEEP_ALIVE: Duration = Duration::from_secs(20);
/// How long a client waits before reconnecting.
const RECONNECT: Duration = Duration::from_secs(3);

/// This area's routes (relative to `/api/v1`).
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(open_stream))
        .routes(routes!(list_notifications))
        .routes(routes!(count_unread))
        .routes(routes!(read_notification))
        .routes(routes!(read_all_notifications))
        .routes(routes!(list_jobs))
        .routes(routes!(get_job))
        .routes(routes!(retry_job))
        .routes(routes!(cancel_job))
}

/// `?last_event_id=`.
#[derive(Debug, Clone, Copy, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StreamQuery {
    /// Resume after this event, for clients that cannot send the
    /// `Last-Event-ID` header (the header wins).
    pub last_event_id: Option<Uuid>,
}

/// Live events for the signed-in person (Server-Sent Events).
///
/// Each message is `id: <event id>`, `event: <type>` and `data: <Event as
/// JSON>`. Only events the person may see arrive: those of spaces they can
/// read (everything for the admin) and those addressed to them, such as
/// `notification.created`. Reconnect with `Last-Event-ID` to get what was
/// missed; `event: reset` means too much was missed and the screen should
/// reload. Comments (`: keep-alive`) arrive every 20 s. The stream ends with
/// `event: closed` (`{"reason": "replaced" | "access_lost" | "shutdown"}`);
/// after `access_lost`, sign in again before reconnecting. At most 5 streams
/// per person: a sixth closes the oldest.
#[utoipa::path(get, path = "/events", tag = tags::EVENTS, operation_id = "events_stream_open",
    params(
        ("Last-Event-ID" = Option<String>, Header, description = "Resume after this event id"),
        ("last_event_id" = Option<Uuid>, Query,
         description = "Resume after this event id, for clients that cannot send the header"),
    ),
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "An event stream; each `data:` is an Event",
         content_type = "text/event-stream", body = Event),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "An agent credential", body = Problem,
         content_type = "application/problem+json"),
        (status = 422, description = "Last-Event-ID is not an event id", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn open_stream(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let last_event_id = match headers.get("last-event-id") {
        Some(value) => Some(
            value
                .to_str()
                .ok()
                .and_then(|v| Uuid::parse_str(v.trim()).ok())
                .ok_or_else(|| Error::invalid("Last-Event-ID must be an event id"))?,
        ),
        None => query.last_event_id,
    };
    let hub = state.services().require::<EventHub>()?;
    let events = hub.open(&actor, last_event_id).await?;

    let hello = stream::once(async {
        Ok::<_, Infallible>(SseEvent::default().comment("connected").retry(RECONNECT))
    });
    let live = stream::unfold(Some(events), |state| async move {
        let mut events = state?;
        match events.next().await {
            Some(item) => Some((Ok(frame(item)), Some(events))),
            None => {
                let reason = match events.end_reason() {
                    Some(StreamEnd::Replaced) => "replaced",
                    Some(StreamEnd::AccessLost) => "access_lost",
                    Some(StreamEnd::Shutdown) | None => "shutdown",
                };
                let closed = SseEvent::default()
                    .event("closed")
                    .data(format!("{{\"reason\":\"{reason}\"}}"));
                Some((Ok(closed), None))
            }
        }
    });
    let sse = Sse::new(hello.chain(live))
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE).text("keep-alive"));
    // Tell reverse proxies (nginx, Cloudflare) not to buffer the stream.
    Ok(([("x-accel-buffering", "no")], sse).into_response())
}

fn frame(item: StreamItem) -> SseEvent {
    match item {
        StreamItem::Event(event) => SseEvent::default()
            .id(event.id.to_string())
            .event(event.event_type.clone())
            .json_data(&*event)
            .unwrap_or_else(|_| SseEvent::default().comment("unserialisable event skipped")),
        StreamItem::Reset => SseEvent::default().event("reset").data("{}"),
    }
}

/// The signed-in person's notifications, newest first (`?unread=true` for
/// unread ones; `after` continues with older ones).
#[utoipa::path(get, path = "/notifications", tag = tags::EVENTS,
    operation_id = "events_notifications_list",
    params(
        ("unread" = Option<bool>, Query, description = "Only unread ones"),
        ("limit" = Option<u32>, Query, description = "Page size, 1-200 (default 50)"),
        ("after" = Option<Uuid>, Query, description = "The previous page's next_after"),
    ),
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "A page of notifications", body = Page<Notification>),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "An agent credential", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn list_notifications(
    Db(db): Db,
    Query(filter): Query<NotificationFilter>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<Notification>>> {
    Ok(Json(notifications::list_own(&db, filter, &page).await?))
}

/// The unread count (the app's badge).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
pub struct UnreadCount {
    /// Unread notifications.
    pub unread: i64,
}

/// How many of the signed-in person's notifications are unread.
#[utoipa::path(get, path = "/notifications/unread-count", tag = tags::EVENTS,
    operation_id = "events_notifications_count",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "The unread count", body = UnreadCount),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "An agent credential", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn count_unread(Db(db): Db) -> ApiResult<Json<UnreadCount>> {
    Ok(Json(UnreadCount {
        unread: notifications::unread_count(&db).await?,
    }))
}

/// Marks one of the signed-in person's notifications read (again is fine).
#[utoipa::path(post, path = "/notifications/{id}/read", tag = tags::EVENTS,
    operation_id = "events_notifications_read",
    params(("id" = Uuid, Path, description = "Notification id")),
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 204, description = "Read"),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "An agent credential", body = Problem,
         content_type = "application/problem+json"),
        (status = 404, description = "Not one of theirs", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn read_notification(Db(db): Db, Path(id): Path<Uuid>) -> ApiResult<StatusCode> {
    notifications::mark_read(&db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// How many notifications were marked read.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
pub struct MarkedRead {
    /// Notifications that were unread.
    pub marked: u64,
}

/// Marks all of the signed-in person's notifications read.
#[utoipa::path(post, path = "/notifications/read-all", tag = tags::EVENTS,
    operation_id = "events_notifications_read_all",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Marked", body = MarkedRead),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "An agent credential", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn read_all_notifications(Db(db): Db) -> ApiResult<Json<MarkedRead>> {
    Ok(Json(MarkedRead {
        marked: notifications::mark_all_read(&db).await?,
    }))
}

/// Background jobs, newest first (admin only): `?status=failed` lists what
/// needs attention.
#[utoipa::path(get, path = "/jobs", tag = tags::EVENTS, operation_id = "events_jobs_list",
    extensions(("x-thuis-audience" = json!("console"))),
    params(
        ("status" = Option<JobStatus>, Query, description = "Only jobs in this state"),
        ("kind" = Option<String>, Query, description = "Only jobs of this kind"),
        ("limit" = Option<u32>, Query, description = "Page size, 1-200 (default 50)"),
        ("after" = Option<Uuid>, Query, description = "The previous page's next_after"),
    ),
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "A page of jobs", body = Page<JobView>),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn list_jobs(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Query(filter): Query<JobFilter>,
    Query(page): Query<PageQuery>,
) -> ApiResult<Json<Page<JobView>>> {
    actor.require_admin()?;
    Ok(Json(jobs::list_jobs(state.db(), &filter, &page).await?))
}

/// One background job (admin only).
#[utoipa::path(get, path = "/jobs/{id}", tag = tags::EVENTS, operation_id = "events_jobs_get",
    extensions(("x-thuis-audience" = json!("console"))),
    params(("id" = Uuid, Path, description = "Job id")),
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "The job", body = JobView),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem,
         content_type = "application/problem+json"),
        (status = 404, description = "No such job", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn get_job(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<JobView>> {
    actor.require_admin()?;
    Ok(Json(jobs::get_job(state.db(), id).await?))
}

/// Runs a failed or cancelled job again, with fresh attempts (admin only).
#[utoipa::path(post, path = "/jobs/{id}/retry", tag = tags::EVENTS,
    operation_id = "events_jobs_retry",
    extensions(("x-thuis-audience" = json!("console"))),
    params(("id" = Uuid, Path, description = "Job id")),
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Queued again", body = JobView),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem,
         content_type = "application/problem+json"),
        (status = 404, description = "No such job", body = Problem,
         content_type = "application/problem+json"),
        (status = 409, description = "Not failed or cancelled, or the same job is already waiting",
         body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn retry_job(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<JobView>> {
    actor.require_admin()?;
    Ok(Json(jobs::retry_job(state.db(), id).await?))
}

/// Cancels a waiting job, or asks a running one to stop (admin only).
#[utoipa::path(post, path = "/jobs/{id}/cancel", tag = tags::EVENTS,
    operation_id = "events_jobs_cancel",
    extensions(("x-thuis-audience" = json!("console"))),
    params(("id" = Uuid, Path, description = "Job id")),
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Cancelled, or asked to stop", body = JobView),
        (status = 401, description = "No valid session", body = Problem,
         content_type = "application/problem+json"),
        (status = 403, description = "Not the admin", body = Problem,
         content_type = "application/problem+json"),
        (status = 404, description = "No such job", body = Problem,
         content_type = "application/problem+json"),
        (status = 409, description = "It already ended", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn cancel_job(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<JobView>> {
    actor.require_admin()?;
    Ok(Json(jobs::cancel_any(state.db(), id).await?))
}
