//! Printing routes: people queue labels and ask whether the printer is
//! ready; the print agent registers its printer, streams its jobs (SSE),
//! claims them and reports back.
//!
//! **Owner: printing workstream.** Mounted under `/api/v1`; this area owns
//! the path prefix `/printing`. Tag operations with `tags::PRINTING`.
//!
//! | Method | Path | Who |
//! |---|---|---|
//! | POST | `/printing/jobs` (`Idempotency-Key`) | person, `printing.print`, editor in the space |
//! | GET | `/printing/jobs/{id}` | person, `printing.print`, viewer in the space |
//! | POST | `/printing/jobs/{id}/cancel` | person, `printing.print`, editor in the space |
//! | GET | `/printing/status` | person, `printing.print` |
//! | POST | `/printing/agent/heartbeat` | agent, `printing.agent` |
//! | GET | `/printing/agent/stream` (SSE) | agent, `printing.agent` |
//! | POST | `/printing/agent/jobs/{id}/claim` | agent, `printing.agent` |
//! | POST | `/printing/agent/jobs/{id}/result` | agent, `printing.agent` |
//!
//! People's routes act as the person (`Db`, row-level security). Agent
//! routes take [`AgentAuth`] (a person's session gets 403 there, an agent's
//! gets 403 on people's routes) and use `SystemDb`: the agent is no member
//! of any space (see `thuis_kernel::printing::agent`).

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use thuis_db::SystemDb;
use thuis_kernel::Error;
use thuis_kernel::printing::agent::{
    self, AgentJob, ClaimedJob, Heartbeat, HeartbeatReply, JobResult,
};
use thuis_kernel::printing::raster::MAX_IMAGE_BYTES;
use thuis_kernel::printing::{self, Hub, PrintJob, PrintRequest, PrinterStatus, Source};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, interval, interval_at};
use tokio_stream::wrappers::ReceiverStream;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::extract::{Json, Path, etag};
use crate::{AgentAuth, ApiError, ApiResult, AppState, Auth, Db, Problem};

/// Request bodies of `POST /printing/jobs` may carry an image of up to
/// 10 MB as base64.
const CREATE_BODY_LIMIT: usize = 16 * 1024 * 1024;
/// The agent stream's keep-alive, which also marks the printer as seen.
const KEEP_ALIVE: Duration = Duration::from_secs(20);
/// The agent stream looks for jobs this often even without a wake-up.
const POLL: Duration = Duration::from_secs(5);
/// A job still queued this long after it was offered is offered again (the
/// agent's claim may have been lost on the way).
const REOFFER_AFTER: Duration = Duration::from_secs(15);
/// `Idempotent-Replayed: true` on a 202 that returns an earlier job.
const IDEMPOTENT_REPLAYED: HeaderName = HeaderName::from_static("idempotent-replayed");

/// This area's routes (relative to `/api/v1`).
pub fn routes() -> OpenApiRouter<AppState> {
    let create = OpenApiRouter::new()
        .routes(routes!(create_job))
        .layer(DefaultBodyLimit::max(CREATE_BODY_LIMIT));
    OpenApiRouter::new()
        .merge(create)
        .routes(routes!(get_job))
        .routes(routes!(cancel_job))
        .routes(routes!(printer_status))
        .routes(routes!(agent_heartbeat))
        .routes(routes!(agent_stream))
        .routes(routes!(agent_claim))
        .routes(routes!(agent_result))
}

/// `POST /api/v1/printing/jobs`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CreatePrintJob {
    /// The space the label belongs to (you need editor there).
    pub space_id: Uuid,
    /// A specific printer; leave it out for the household's printer.
    #[serde(default)]
    pub printer_id: Option<Uuid>,
    /// What to print.
    pub source: JobSource,
    /// 1 to 5 (default 1).
    #[serde(default = "one")]
    pub copies: u8,
}

fn one() -> u8 {
    1
}

/// What to print. More types come later (`pdf_crop` for return labels).
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobSource {
    /// A test label: a frame, "Thuis" and the date.
    Test,
    /// A PNG or JPEG of at most 10 MB, scaled to fit the 4×6 label and made
    /// black and white.
    Image {
        /// The file, base64.
        content_base64: String,
    },
    /// Printer commands (`^XA ... ^XZ`). Household admin only: they can
    /// change printer settings for good.
    Zpl {
        /// The ZPL document.
        zpl: String,
    },
}

impl JobSource {
    fn into_source(self) -> Result<Source, Error> {
        Ok(match self {
            Self::Test => Source::Test,
            Self::Zpl { zpl } => Source::Zpl(zpl),
            Self::Image { content_base64 } => {
                // Base64 is 4/3 of the size; refuse before decoding.
                if content_base64.len() > (MAX_IMAGE_BYTES / 3 + 1) * 4 + 1024 {
                    return Err(Error::invalid("the image is larger than 10 MB"));
                }
                let compact: Vec<u8> = content_base64
                    .bytes()
                    .filter(|b| !b.is_ascii_whitespace())
                    .collect();
                let bytes = STANDARD
                    .decode(compact)
                    .map_err(|_| Error::invalid("content_base64 is not valid base64"))?;
                Source::Image(bytes)
            }
        })
    }
}

/// The `Idempotency-Key` request header: one per tap. Missing or empty: 422.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyKey(pub String);

impl<S: Send + Sync> FromRequestParts<S> for IdempotencyKey {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, ApiError> {
        let value = parts
            .headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                Error::invalid("send an Idempotency-Key header, a new one for each print")
            })?;
        Ok(Self(value.to_owned()))
    }
}

/// Queue a label. The same `Idempotency-Key` from the same person returns
/// the same job (a double tap or a retry prints once).
#[utoipa::path(post, path = "/printing/jobs", tag = "printing", operation_id = "printing_jobs_create",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("Idempotency-Key" = String, Header,
            description = "A new random value for each print (a UUID). Sending it again returns the same job.")),
    request_body = CreatePrintJob,
    responses(
        (status = 202, description = "Queued; the printer has two minutes to take it", body = PrintJob,
         headers(
            ("Location" = String, description = "The job's URL"),
            ("Idempotent-Replayed" = String, description = "`true` when this key already made the job"),
         )),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No printing.print, not an editor in the space, raw ZPL from a member, or an agent credential",
         body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "The printer or (for the admin) the space does not exist",
         body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "No printer has been set up yet", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "Body over 16 MB", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "Bad body, image, copies or Idempotency-Key, or the key was used for another print",
         body = Problem, content_type = "application/problem+json"),
    ))]
pub async fn create_job(
    State(state): State<AppState>,
    Auth(actor): Auth,
    Db(db): Db,
    IdempotencyKey(key): IdempotencyKey,
    Json(body): Json<CreatePrintJob>,
) -> ApiResult<Response> {
    let hub = state.services().require::<Hub>()?;
    let submitted = printing::submit(
        &db,
        &actor,
        &hub,
        state.clock().now(),
        PrintRequest {
            space_id: body.space_id,
            printer_id: body.printer_id,
            source: body.source.into_source()?,
            copies: body.copies,
            idempotency_key: key,
        },
    )
    .await?;
    let location = HeaderValue::from_str(&format!("/api/v1/printing/jobs/{}", submitted.job.id))
        .map_err(|e| Error::internal(e.to_string()))?;
    let mut response = (StatusCode::ACCEPTED, Json(submitted.job)).into_response();
    response.headers_mut().insert(header::LOCATION, location);
    if submitted.replayed {
        response
            .headers_mut()
            .insert(IDEMPOTENT_REPLAYED, HeaderValue::from_static("true"));
    }
    Ok(response)
}

/// One print job (live status). Jobs in spaces you cannot see are 404.
#[utoipa::path(get, path = "/printing/jobs/{id}", tag = "printing", operation_id = "printing_jobs_get",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Job id")),
    responses(
        (status = 200, description = "The job", body = PrintJob,
         headers(("ETag" = String, description = "The job's version"))),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No printing.print, or an agent credential", body = Problem,
         content_type = "application/problem+json"),
        (status = 404, description = "No such job, or not in a space you can see", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn get_job(Auth(actor): Auth, Db(db): Db, Path(id): Path<Uuid>) -> ApiResult<Response> {
    let job = printing::get(&db, &actor, id).await?;
    Ok(([(header::ETAG, etag(job.version))], Json(job)).into_response())
}

/// Cancel a label that has not gone to the printer yet.
#[utoipa::path(post, path = "/printing/jobs/{id}/cancel", tag = "printing", operation_id = "printing_jobs_cancel",
    security(("bearer" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Job id")),
    responses(
        (status = 200, description = "Cancelled", body = PrintJob),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No printing.print or not an editor in the space", body = Problem,
         content_type = "application/problem+json"),
        (status = 404, description = "No such job, or not in a space you can see", body = Problem,
         content_type = "application/problem+json"),
        (status = 409, description = "Already sent to the printer, finished or expired", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn cancel_job(
    Auth(actor): Auth,
    Db(db): Db,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<PrintJob>> {
    Ok(Json(printing::cancel(&db, &actor, id).await?))
}

/// Whether a label sent now would print: the app shows "Print" when
/// `ready`, and plain words for `state` otherwise.
#[utoipa::path(get, path = "/printing/status", tag = "printing", operation_id = "printing_status_get",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "The household printer's state", body = PrinterStatus),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No printing.print, or an agent credential", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn printer_status(Auth(actor): Auth, Db(db): Db) -> ApiResult<Json<PrinterStatus>> {
    Ok(Json(printing::status(&db, &actor).await?))
}

/// The agent's heartbeat (every 20 seconds): registers or takes over its
/// printer by name and reports the CUPS queue state. Taking over a printer
/// that another person's working agent serves is refused (409), unless this
/// agent belongs to the admin.
#[utoipa::path(post, path = "/printing/agent/heartbeat", tag = "printing", operation_id = "printing_agent_heartbeat",
    extensions(("x-thuis-audience" = json!("agent"))),
    security(("bearer" = [])),
    request_body = Heartbeat,
    responses(
        (status = 200, description = "Recorded", body = HeartbeatReply),
        (status = 401, description = "No valid credential", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an agent with printing.agent", body = Problem,
         content_type = "application/problem+json"),
        (status = 409, description = "Another person's print agent serves a printer with this name", body = Problem,
         content_type = "application/problem+json"),
        (status = 422, description = "Bad printer name, queue or model", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn agent_heartbeat(
    State(state): State<AppState>,
    AgentAuth(agent): AgentAuth,
    Json(beat): Json<Heartbeat>,
) -> ApiResult<Json<HeartbeatReply>> {
    Ok(Json(
        agent::heartbeat(&state.db().system(), &agent, &beat).await?,
    ))
}

/// The first event on the agent stream.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AgentHello {
    /// The printers this agent session serves now (register one with a
    /// heartbeat first).
    pub printer_ids: Vec<Uuid>,
}

/// The agent's event stream (`text/event-stream`). First `event: hello`
/// ([`AgentHello`]), then `event: job` ([`AgentJob`], `id:` the job id) for
/// every queued job of its printers that has not expired, now and as they
/// are queued, offered again while still queued. A comment every 20 seconds
/// keeps it open and marks the printer as seen. It ends when the session is
/// revoked or the server stops; reconnect with backoff.
#[utoipa::path(get, path = "/printing/agent/stream", tag = "printing", operation_id = "printing_agent_stream",
    extensions(("x-thuis-audience" = json!("agent"))),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Server-sent events; `job` events carry an AgentJob", body = AgentJob,
         content_type = "text/event-stream"),
        (status = 401, description = "No valid credential", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an agent with printing.agent", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn agent_stream(
    State(state): State<AppState>,
    AgentAuth(agent): AgentAuth,
) -> ApiResult<Sse<ReceiverStream<Result<Event, Infallible>>>> {
    agent::require_agent(&agent)?;
    let hub = state.services().require::<Hub>()?;
    let db = state.db().system();
    let session = agent.session_id();
    let printer_ids = agent::mark_seen(&db, session).await?;
    let hello = Event::default()
        .event("hello")
        .json_data(AgentHello { printer_ids })
        .map_err(|e| Error::internal(format!("agent hello: {e}")))?;
    let (tx, rx) = mpsc::channel(16);
    tx.try_send(Ok(hello))
        .map_err(|e| Error::internal(format!("agent hello: {e}")))?;
    tracing::info!(%session, "print agent connected");
    tokio::spawn(feed(db, hub, session, tx));
    Ok(Sse::new(ReceiverStream::new(rx)))
}

/// Feeds one agent stream until the agent goes away, its session is
/// revoked, or the server shuts down (`thuis serve` cancels the kernel's
/// task token as soon as the shutdown signal fires, before axum waits for
/// open connections, so this stream ends and shutdown completes).
async fn feed(
    db: SystemDb,
    hub: Arc<Hub>,
    session: Uuid,
    tx: mpsc::Sender<Result<Event, Infallible>>,
) {
    let mut queued = hub.subscribe();
    let shutdown = hub.shutdown();
    let mut poll = interval(POLL);
    poll.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut keep_alive = interval_at(Instant::now() + KEEP_ALIVE, KEEP_ALIVE);
    keep_alive.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut offered: HashMap<Uuid, Instant> = HashMap::new();
    loop {
        let check_session = tokio::select! {
            () = shutdown.cancelled() => break,
            () = tx.closed() => break,
            changed = queued.changed() => {
                if changed.is_err() {
                    break;
                }
                false
            }
            _ = poll.tick() => true,
            _ = keep_alive.tick() => {
                if let Err(err) = agent::mark_seen(&db, session).await {
                    tracing::warn!(error = %err, "could not mark the printer as seen");
                }
                if tx.send(Ok(Event::default().comment("keep-alive"))).await.is_err() {
                    break;
                }
                continue;
            }
        };
        if check_session {
            match agent::session_active(&db, session).await {
                Ok(true) => {}
                Ok(false) => {
                    tracing::info!(%session, "print agent session ended; closing its stream");
                    break;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "could not check the print agent's session");
                    continue;
                }
            }
        }
        let jobs = match agent::pending(&db, session).await {
            Ok(jobs) => jobs,
            Err(err) => {
                tracing::warn!(error = %err, "could not list print jobs for the agent");
                continue;
            }
        };
        offered.retain(|id, _| jobs.iter().any(|job| job.id == *id));
        for job in jobs {
            let due = offered
                .get(&job.id)
                .is_none_or(|at| at.elapsed() >= REOFFER_AFTER);
            if !due {
                continue;
            }
            let event = match Event::default()
                .event("job")
                .id(job.id.to_string())
                .json_data(&job)
            {
                Ok(event) => event,
                Err(err) => {
                    tracing::warn!(error = %err, "could not encode a print job event");
                    continue;
                }
            };
            if tx.send(Ok(event)).await.is_err() {
                return;
            }
            offered.insert(job.id, Instant::now());
        }
    }
    tracing::info!(%session, "print agent stream closed");
}

/// Take a job before printing it. Exactly one claim wins; an expired,
/// cancelled or already taken job is refused, and must not be printed.
#[utoipa::path(post, path = "/printing/agent/jobs/{id}/claim", tag = "printing", operation_id = "printing_agent_jobs_claim",
    extensions(("x-thuis-audience" = json!("agent"))),
    security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Job id")),
    responses(
        (status = 200, description = "Yours: print `zpl` now", body = ClaimedJob),
        (status = 401, description = "No valid credential", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an agent with printing.agent, or the job's printer is served by another agent",
         body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such job", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Expired, cancelled, or already taken: do not print", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn agent_claim(
    State(state): State<AppState>,
    AgentAuth(agent): AgentAuth,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ClaimedJob>> {
    Ok(Json(agent::claim(&state.db().system(), &agent, id).await?))
}

/// Report how a claimed job went. Repeating the same report is fine.
#[utoipa::path(post, path = "/printing/agent/jobs/{id}/result", tag = "printing", operation_id = "printing_agent_jobs_result",
    extensions(("x-thuis-audience" = json!("agent"))),
    security(("bearer" = [])),
    params(("id" = Uuid, Path, description = "Job id")),
    request_body = JobResult,
    responses(
        (status = 204, description = "Recorded"),
        (status = 401, description = "No valid credential", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Not an agent with printing.agent, or another agent took the job",
         body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such job", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The job already has another result", body = Problem,
         content_type = "application/problem+json"),
    ))]
pub async fn agent_result(
    State(state): State<AppState>,
    AgentAuth(agent): AgentAuth,
    Path(id): Path<Uuid>,
    Json(result): Json<JobResult>,
) -> ApiResult<StatusCode> {
    agent::report(&state.db().system(), &agent, id, &result).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_decode_base64_and_refuse_garbage() {
        let image = JobSource::Image {
            content_base64: "iVBO\nRw0K".into(),
        };
        assert!(matches!(image.into_source(), Ok(Source::Image(b)) if b.starts_with(b"\x89PNG")));
        let bad = JobSource::Image {
            content_base64: "***".into(),
        };
        assert!(matches!(bad.into_source(), Err(Error::Invalid(_))));
        let huge = JobSource::Image {
            content_base64: "A".repeat(15 * 1024 * 1024),
        };
        assert!(matches!(huge.into_source(), Err(Error::Invalid(_))));
        let parsed: CreatePrintJob = serde_json::from_str(
            r#"{"space_id":"0193b4a0-7c2e-7d3e-9f00-1234567890ab","source":{"type":"test"}}"#,
        )
        .unwrap();
        assert_eq!(parsed.copies, 1);
        assert!(matches!(parsed.source, JobSource::Test));
        assert!(
            serde_json::from_str::<CreatePrintJob>(
                r#"{"space_id":"0193b4a0-7c2e-7d3e-9f00-1234567890ab","source":{"type":"pdf"}}"#
            )
            .is_err()
        );
    }
}
