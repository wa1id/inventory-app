//! Problem responses of this module: rendering failures in plain words
//! (render.md, "Errors"), the "printed recently" question, and the
//! `Idempotency-Key` header.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use thuis_api::{ApiError, Problem};
use thuis_kernel::Error;
use thuis_render::RenderError;

use crate::rules;

/// The words people see for a rendering failure, with the status that goes
/// with them and a reason the apps translate (`returns.file_unreadable`).
pub fn render_error(err: RenderError) -> Error {
    match err {
        RenderError::UnsupportedType(_) => unsupported_type(),
        RenderError::Encrypted => Error::invalid(
            "This PDF is protected with a password. Save a copy without one and try again.",
        )
        .reason("returns.file_encrypted"),
        RenderError::Unreadable => Error::invalid("This file can't be opened. It may be damaged.")
            .reason("returns.file_unreadable"),
        RenderError::TooManyPages { pages, max } => Error::invalid(format!(
            "This PDF has {pages} pages; labels can have at most {max}."
        ))
        .reason("returns.too_many_pages")
        .param("pages", pages)
        .param("max", max),
        RenderError::TooLarge { .. } => too_large(),
        RenderError::PageTooLarge(_) => Error::invalid("This page or image is too large to print.")
            .reason("returns.page_too_large"),
        RenderError::NoSuchPage { .. } => no_such_page(),
        RenderError::InvalidCrop(rule) => Error::invalid(rule).reason("returns.frame_invalid"),
        RenderError::Timeout { .. } => {
            Error::Unavailable("This file took too long to prepare. Try again.".to_owned())
                .reason("returns.render_timeout")
        }
        RenderError::Busy => Error::Unavailable(
            "Many labels are being prepared right now. Try again in a minute.".to_owned(),
        )
        .reason("returns.render_busy"),
        RenderError::RendererUnavailable(why) => {
            tracing::warn!(%why, "the label renderer is not available");
            Error::Unavailable(
                "This label can't be opened right now. Try a picture of it, or try again later."
                    .to_owned(),
            )
            .reason("returns.render_unavailable")
        }
        other => Error::internal(format!("rendering: {other}")),
    }
}

/// 413 for a label file over 20 MB.
pub fn too_large() -> Error {
    Error::PayloadTooLarge("This file is too large (at most 20 MB).".to_owned())
        .reason("returns.file_too_large")
}

/// 415 for anything but PDF, PNG or JPEG.
pub fn unsupported_type() -> Error {
    Error::UnsupportedMediaType("Use a PDF, PNG or JPEG file.".to_owned())
        .reason("returns.file_type")
}

/// 503 when another request with the same `Idempotency-Key` is recording
/// its print right now (two taps sent the same key at once): try again,
/// and the same key answers with that print.
pub fn print_in_progress() -> Error {
    Error::Unavailable("This print is already on its way. Try again.".to_owned())
        .reason("returns.print_in_progress")
}

/// 409 when a shop of this name appeared and went again while it was
/// being made (another request): try again.
pub fn shop_changed() -> Error {
    Error::conflict("The shop changed meanwhile. Try again.").reason("returns.shop_changed")
}

/// 422 for a page past the last one.
pub fn no_such_page() -> Error {
    Error::invalid("That page doesn't exist.").reason("returns.no_such_page")
}

/// 422 for a field that breaks its rule: `detail` in English, `reason` and
/// the field's name for the apps.
pub fn invalid(reason: &'static str, field: &str, detail: impl Into<String>) -> Error {
    Error::invalid(detail).reason(reason).param("field", field)
}

/// 422 for a number of days outside 1-365.
pub fn days_out_of_range(field: &str) -> Error {
    invalid(
        "returns.days_out_of_range",
        field,
        format!("{field} must be 1 to 365 days"),
    )
    .param("min", 1)
    .param("max", 365)
}

/// 422 for a field both given and listed in `clear`.
pub fn both_set_and_cleared(field: &str) -> Error {
    invalid(
        "returns.set_and_cleared",
        field,
        format!("{field} is both set and cleared"),
    )
}

/// The 409 the app recognises by its `type` (or `reason`
/// `returns.recently_printed`) and turns into a question: the same label,
/// framed the same way, went to the printer less than ten minutes ago.
/// `status` is that print's (`printed`: "printed … Print it again?";
/// otherwise it hasn't come out yet: "sent … Send it again?"); the params
/// carry `minutes` and `status`.
pub fn recently_printed(printed_at: DateTime<Utc>, status: &str, now: DateTime<Utc>) -> Response {
    let minutes = now.signed_duration_since(printed_at).num_minutes().max(0);
    let ago = match minutes {
        0 => "less than a minute ago".to_owned(),
        1 => "1 minute ago".to_owned(),
        n => format!("{n} minutes ago"),
    };
    let detail = if status == "printed" {
        format!("This label was printed {ago}. Print it again?")
    } else {
        format!("This label was sent to the printer {ago} and hasn't come out yet. Send it again?")
    };
    let mut problem = Problem::new(
        "/problems/recently-printed",
        "Printed recently",
        StatusCode::CONFLICT,
        detail,
        "conflict",
    );
    problem.reason = Some("returns.recently_printed".to_owned());
    problem
        .params
        .insert("minutes".to_owned(), minutes.to_string());
    problem
        .params
        .insert("status".to_owned(), status.to_owned());
    let mut response = (StatusCode::CONFLICT, axum::Json(problem)).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    response
}

/// The print request's `Idempotency-Key` header: 1-100 visible ASCII
/// characters, a new one per tap. Missing or malformed: 422.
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
                invalid(
                    "returns.print_key",
                    "Idempotency-Key",
                    "send an Idempotency-Key header, a new one for each print",
                )
            })?;
        if !rules::valid_print_key(value) {
            return Err(invalid(
                "returns.print_key",
                "Idempotency-Key",
                "the Idempotency-Key must be 1 to 100 visible ASCII characters",
            )
            .into());
        }
        Ok(Self(value.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_errors_map_to_plain_words() {
        let cases: Vec<(RenderError, u16, &str)> = vec![
            (
                RenderError::UnsupportedType("x".into()),
                415,
                "Use a PDF, PNG or JPEG file.",
            ),
            (
                RenderError::Encrypted,
                422,
                "This PDF is protected with a password. Save a copy without one and try again.",
            ),
            (
                RenderError::Unreadable,
                422,
                "This file can't be opened. It may be damaged.",
            ),
            (
                RenderError::TooManyPages { pages: 25, max: 20 },
                422,
                "This PDF has 25 pages; labels can have at most 20.",
            ),
            (
                RenderError::TooLarge { bytes: 1, max: 1 },
                413,
                "This file is too large (at most 20 MB).",
            ),
            (
                RenderError::PageTooLarge("x".into()),
                422,
                "This page or image is too large to print.",
            ),
            (
                RenderError::NoSuchPage {
                    page_index: 3,
                    pages: 1,
                },
                422,
                "That page doesn't exist.",
            ),
            (
                RenderError::InvalidCrop("the frame is entirely outside the page".into()),
                422,
                "the frame is entirely outside the page",
            ),
            (
                RenderError::Timeout { seconds: 20 },
                503,
                "This file took too long to prepare. Try again.",
            ),
            (
                RenderError::RendererUnavailable("no pdfium".into()),
                503,
                "This label can't be opened right now. Try a picture of it, or try again later.",
            ),
            (
                RenderError::Busy,
                503,
                "Many labels are being prepared right now. Try again in a minute.",
            ),
        ];
        for (err, status, detail) in cases {
            let problem = ApiError(render_error(err)).problem();
            assert_eq!((problem.status, problem.detail.as_str()), (status, detail));
            let reason = problem.reason.expect("every refusal has a reason");
            assert!(reason.starts_with("returns."), "{reason}");
        }
        let internal = ApiError(render_error(RenderError::Internal("boom".into()))).problem();
        assert_eq!(internal.status, 500);
    }

    #[test]
    fn module_refusals_have_reasons() {
        for (err, status, reason) in [
            (print_in_progress(), 503, "returns.print_in_progress"),
            (shop_changed(), 409, "returns.shop_changed"),
            (too_large(), 413, "returns.file_too_large"),
            (unsupported_type(), 415, "returns.file_type"),
            (no_such_page(), 422, "returns.no_such_page"),
        ] {
            let problem = ApiError(err).problem();
            assert_eq!(problem.status, status, "{reason}");
            assert_eq!(problem.reason.as_deref(), Some(reason));
        }
    }

    #[test]
    fn the_reprint_question_counts_minutes() {
        let now = Utc::now();
        let response = recently_printed(now - chrono::Duration::seconds(200), "queued", now);
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
    }
}
