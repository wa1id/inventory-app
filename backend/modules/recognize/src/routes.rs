//! The two endpoints and their schemas.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Extension;
use axum::body::Body;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use http::header::{CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER};
use http::{HeaderMap, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};
use thuis_api::extract::{Json, Query};
use thuis_api::{ApiResult, Auth, Problem};
use thuis_kernel::Error;
use utoipa::ToSchema;

use crate::anthropic::{Answer, CallError, Reply, Unrecognized};
use crate::image::{self, Declared, MAX_IMAGE_BYTES, MediaType};
use crate::prompt::{self, HintError, Language, MAX_HINT_CHARS};
use crate::{Provider, REQUIRED_PERMISSION, Service};

/// The reasons the app translates (the problem's `reason`).
mod reasons {
    pub const NOT_SET_UP: &str = "recognize.not_configured";
    pub const BUSY: &str = "recognize.busy";
    pub const NOT_WORKING: &str = "recognize.not_working";
    pub const TOO_SLOW: &str = "recognize.timeout";
    pub const TOO_MANY: &str = "recognize.too_many";
    pub const PHOTO_TOO_LARGE: &str = "recognize.photo_too_large";
    pub const PHOTO_TYPE: &str = "recognize.photo_type";
    pub const PHOTO_EMPTY: &str = "recognize.photo_empty";
    pub const PHOTO_CUT_OFF: &str = "recognize.photo_cut_off";
    pub const HINT_TOO_LONG: &str = "recognize.hint_too_long";
}

/// Words people see (the app shows `detail` for a reason it doesn't know).
mod words {
    pub const NOT_SET_UP: &str = "Photo recognition isn't set up on this server.";
    pub const BUSY: &str = "Photo recognition is busy. Try again in a minute.";
    pub const NOT_WORKING: &str = "Photo recognition isn't working right now.";
    pub const TOO_SLOW: &str = "Photo recognition took too long. Try again.";
    pub const TOO_MANY_SOON: &str =
        "You asked for a lot of photo suggestions just now. Try again in a minute.";
    pub const TOO_MANY_LATER: &str = "You asked for a lot of photo suggestions. Try again later.";
    pub const TOO_LARGE: &str = "The photo is larger than 5 MB.";
    pub const WRONG_TYPE: &str = "Send the photo as JPEG, PNG, WebP or GIF.";
    pub const EMPTY: &str = "The photo is empty.";
    pub const CUT_OFF: &str = "The photo did not arrive completely. Try again.";
    pub const HINT_TOO_LONG: &str = "The name can be at most 80 characters.";
}

/// Seconds to wait when the server itself is too busy to send the call.
const LOCAL_BUSY_SECONDS: u64 = 10;

/// `GET /api/v1/recognize/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RecognizeStatus {
    /// Whether the server can recognise photos (an API key is set up). When
    /// false, the app offers no suggestions and lets people type.
    pub available: bool,
    /// Largest photo accepted, in bytes.
    pub max_image_bytes: u64,
    /// The `Content-Type`s accepted: `image/jpeg`, `image/png`,
    /// `image/webp`, `image/gif`.
    pub accepted_types: Vec<String>,
}

/// `POST /api/v1/recognize` query.
// `utoipa::IntoParams` stays qualified: importing it trips
// `unused_qualifications` in the code `#[utoipa::path]` generates.
#[derive(Debug, Clone, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SuggestionQuery {
    /// The name the person typed over an earlier suggestion: the other
    /// fields are worked out again for that item, and the name comes back
    /// as given. Whitespace is collapsed; at most 80 characters (422
    /// beyond); blank means no hint.
    pub name_hint: Option<String>,
    /// The language to suggest in: `nl` or `en`. Default: the person's
    /// own language (`locale` on `/me`).
    #[param(value_type = Option<String>, example = "nl")]
    pub language: Option<Language>,
}

/// What the model made of the photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecognizeOutcome {
    /// `suggestion` holds the fields to fill in.
    Suggested,
    /// The photo could not be named (too dark, blurry, empty, or something
    /// unclear): `suggestion` is null and the person fills in the item.
    Unrecognized,
}

/// A suggested name, category and tags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct RecognizeSuggestion {
    /// What the item is called (at most 80 characters); the hint, when one
    /// was given.
    pub name: String,
    /// One broad grouping ("Power Tools"), at most 80 characters.
    pub category: Option<String>,
    /// Up to 8 lower-case search words, each at most 40 characters.
    pub tags: Vec<String>,
    /// How sure the model is about the name, 0 to 1.
    pub confidence: f64,
}

/// `POST /api/v1/recognize` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct RecognizeResult {
    /// Whether there is a suggestion.
    pub outcome: RecognizeOutcome,
    /// The suggestion; null when `outcome` is `unrecognized`.
    pub suggestion: Option<RecognizeSuggestion>,
}

/// Whether photo suggestions are available, and which photos are accepted.
/// Needs `inventory.write`.
#[utoipa::path(get, path = "/status", tag = "recognize", operation_id = "recognize_status_get",
    security(("bearer" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Whether recognition is set up", body = RecognizeStatus),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "You cannot change the inventory", body = Problem, content_type = "application/problem+json"),
    ))]
pub(crate) async fn get_status(
    Auth(actor): Auth,
    Extension(service): Extension<Arc<Service>>,
) -> ApiResult<Json<RecognizeStatus>> {
    actor.require_permission(REQUIRED_PERMISSION)?;
    Ok(Json(RecognizeStatus {
        available: matches!(service.provider, Provider::Ready(_)),
        max_image_bytes: MAX_IMAGE_BYTES as u64,
        accepted_types: MediaType::ALL
            .iter()
            .map(|t| t.as_str().to_owned())
            .collect(),
    }))
}

/// Suggests a name, category and tags for the item in a photo. The body is
/// the photo itself (JPEG, PNG, WebP or GIF, at most 5 MB; the type is read
/// from the bytes). Needs `inventory.write`.
///
/// A photo the model cannot name is a 200 with `outcome: unrecognized`, not
/// an error. Limits: 6 a minute and 60 an hour per person, 500 a day for
/// the household (429 with `Retry-After`).
#[utoipa::path(post, path = "/", tag = "recognize", operation_id = "recognize_suggestion_create",
    security(("bearer" = []), ("session_cookie" = [])),
    params(SuggestionQuery),
    request_body(description = "The photo's bytes",
        content(
            (Vec<u8> = "image/jpeg"),
            (Vec<u8> = "image/png"),
            (Vec<u8> = "image/webp"),
            (Vec<u8> = "image/gif"),
        )),
    responses(
        (status = 200, description = "A suggestion, or none when the photo could not be named", body = RecognizeResult),
        (status = 401, description = "No valid session", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "You cannot change the inventory", body = Problem, content_type = "application/problem+json"),
        (status = 413, description = "The photo is larger than 5 MB", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "Not a JPEG, PNG, WebP or GIF photo", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "An empty or cut-off photo, or a name_hint over 80 characters", body = Problem, content_type = "application/problem+json"),
        (status = 429, description = "Too many suggestions asked for; wait and try again", body = Problem, content_type = "application/problem+json",
         headers(("Retry-After" = u64, description = "Seconds to wait"))),
        (status = 503, description = "Recognition is not set up, busy, failing or too slow", body = Problem, content_type = "application/problem+json",
         headers(("Retry-After" = Option<u64>, description = "Seconds to wait, when busy"))),
    ))]
pub(crate) async fn create_suggestion(
    Auth(actor): Auth,
    Extension(service): Extension<Arc<Service>>,
    Query(query): Query<SuggestionQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    actor.require_permission(REQUIRED_PERMISSION)?;
    // Before reading a byte: no key, no call.
    let client = match &service.provider {
        Provider::Ready(client) => client,
        Provider::Off => {
            return Ok(unavailable(words::NOT_SET_UP, reasons::NOT_SET_UP, None));
        }
        Provider::Broken => {
            return Ok(unavailable(words::NOT_WORKING, reasons::NOT_WORKING, None));
        }
    };
    let content_type = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok());
    if image::declared(content_type) == Declared::Refused {
        return Err(wrong_type().into());
    }
    let declared_length = headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    if declared_length.is_some_and(|n| n > MAX_IMAGE_BYTES as u64) {
        return Err(too_large().into());
    }
    let hint = prompt::clean_hint(query.name_hint.as_deref()).map_err(|HintError::TooLong| {
        Error::invalid(words::HINT_TOO_LONG)
            .reason(reasons::HINT_TOO_LONG)
            .param("field", "name_hint")
            .param("max", MAX_HINT_CHARS)
    })?;

    let photo = read_photo(body, declared_length).await?;
    let media_type = MediaType::sniff(&photo).ok_or_else(wrong_type)?;

    // Only a photo that will be sent counts against the allowance.
    let person = actor.user_id();
    let counted_at = Instant::now();
    if let Err(wait) = service.limiter.try_acquire(person, counted_at) {
        tracing::info!(retry_after = wait.as_secs(), "recognition: over the limit");
        return Ok(too_many(wait));
    }
    let Ok(Ok(_slot)) =
        tokio::time::timeout(service.tuning.queue_wait, service.slots.acquire()).await
    else {
        service.limiter.refund(person, counted_at);
        tracing::warn!("recognition: every slot busy; refused");
        return Ok(unavailable(
            words::BUSY,
            reasons::BUSY,
            Some(LOCAL_BUSY_SECONDS),
        ));
    };

    let language = query
        .language
        .unwrap_or_else(|| Language::from_locale(actor.locale()));
    let started = Instant::now();
    let result = client
        .recognize(&photo, media_type, hint.as_deref(), language)
        .await;
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    Ok(match result {
        Ok(reply) => {
            let Reply {
                answer,
                usage,
                attempts,
            } = reply;
            let (result, outcome) = match answer {
                Answer::Extracted(extraction) => {
                    match extraction.into_suggestion(hint.as_deref()) {
                        Some(s) => (
                            RecognizeResult {
                                outcome: RecognizeOutcome::Suggested,
                                suggestion: Some(RecognizeSuggestion {
                                    name: s.name,
                                    category: s.category,
                                    tags: s.tags,
                                    confidence: s.confidence,
                                }),
                            },
                            "suggested",
                        ),
                        None => (unrecognized(), Unrecognized::NotIdentified.as_str()),
                    }
                }
                Answer::Unrecognized(why) => (unrecognized(), why.as_str()),
            };
            tracing::info!(
                outcome,
                latency_ms,
                attempts,
                model = client.model(),
                input_tokens = usage.input_tokens,
                output_tokens = usage.output_tokens,
                image_bytes = photo.len(),
                media_type = media_type.as_str(),
                hinted = hint.is_some(),
                language = language.as_str(),
                "recognition finished"
            );
            Json(result).into_response()
        }
        Err(err) => {
            log_failure(
                &err,
                latency_ms,
                client.model(),
                photo.len(),
                hint.is_some(),
            );
            match err {
                CallError::Busy { retry_after, .. } => {
                    unavailable(words::BUSY, reasons::BUSY, Some(retry_after))
                }
                CallError::Timeout => unavailable(words::TOO_SLOW, reasons::TOO_SLOW, None),
                CallError::Failed { .. } | CallError::Network(_) => {
                    unavailable(words::NOT_WORKING, reasons::NOT_WORKING, None)
                }
            }
        }
    })
}

fn unrecognized() -> RecognizeResult {
    RecognizeResult {
        outcome: RecognizeOutcome::Unrecognized,
        suggestion: None,
    }
}

fn log_failure(err: &CallError, latency_ms: u64, model: &str, image_bytes: usize, hinted: bool) {
    let (status, error_type, request_id) = match err {
        CallError::Busy {
            status, request_id, ..
        } => (Some(*status), Some("busy"), request_id.as_deref()),
        CallError::Failed {
            status,
            error_type,
            request_id,
        } => (
            Some(*status),
            Some(error_type.as_str()),
            request_id.as_deref(),
        ),
        CallError::Network(_) | CallError::Timeout => (None, None, None),
    };
    tracing::warn!(
        outcome = "failed",
        error = %err,
        status,
        error_type,
        request_id,
        latency_ms,
        model,
        image_bytes,
        hinted,
        "recognition failed"
    );
}

/// 415: not one of the four photo types.
fn wrong_type() -> Error {
    Error::UnsupportedMediaType(words::WRONG_TYPE.into()).reason(reasons::PHOTO_TYPE)
}

/// 413: over [`MAX_IMAGE_BYTES`].
fn too_large() -> Error {
    Error::PayloadTooLarge(words::TOO_LARGE.into())
        .reason(reasons::PHOTO_TOO_LARGE)
        .param("max_bytes", MAX_IMAGE_BYTES)
}

/// Reads the photo, at most [`MAX_IMAGE_BYTES`].
async fn read_photo(body: Body, declared_length: Option<u64>) -> Result<Vec<u8>, Error> {
    let capacity = declared_length
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(64 * 1024)
        .min(MAX_IMAGE_BYTES);
    let mut photo = Vec::with_capacity(capacity);
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|_| Error::invalid(words::CUT_OFF).reason(reasons::PHOTO_CUT_OFF))?;
        if photo.len() + chunk.len() > MAX_IMAGE_BYTES {
            return Err(too_large());
        }
        photo.extend_from_slice(&chunk);
    }
    if photo.is_empty() {
        return Err(Error::invalid(words::EMPTY).reason(reasons::PHOTO_EMPTY));
    }
    Ok(photo)
}

/// A problem document with a reason and an optional `Retry-After`.
fn problem(
    status: StatusCode,
    code: &str,
    title: &str,
    detail: &str,
    reason: &str,
    retry_after: Option<u64>,
) -> Response {
    let mut body = Problem::new(
        format!("/problems/{}", code.replace('_', "-")),
        title,
        status,
        detail,
        code,
    );
    body.reason = Some(reason.to_owned());
    if let Some(seconds) = retry_after {
        body.params
            .insert("retry_after".to_owned(), seconds.max(1).to_string());
    }
    let mut response = (status, axum::Json(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    if let Some(seconds) = retry_after {
        headers.insert(RETRY_AFTER, HeaderValue::from(seconds.max(1)));
    }
    response
}

/// 503 `unavailable`.
fn unavailable(detail: &str, reason: &str, retry_after: Option<u64>) -> Response {
    problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "unavailable",
        "Temporarily unavailable",
        detail,
        reason,
        retry_after,
    )
}

/// 429 `too_many_requests` (as identity's sign-in limit).
fn too_many(wait: Duration) -> Response {
    let seconds = wait.as_secs_f64().ceil();
    // Bounded by the longest window (a day), so the cast cannot truncate.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let seconds = seconds.clamp(1.0, 86_400.0) as u64;
    let detail = if seconds <= 90 {
        words::TOO_MANY_SOON
    } else {
        words::TOO_MANY_LATER
    };
    problem(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_requests",
        "Too many requests",
        detail,
        reasons::TOO_MANY,
        Some(seconds),
    )
}
