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
/// with them.
pub fn render_error(err: RenderError) -> Error {
    match err {
        RenderError::UnsupportedType(_) => {
            Error::UnsupportedMediaType("Use a PDF, PNG or JPEG file.".to_owned())
        }
        RenderError::Encrypted => Error::invalid(
            "This PDF is protected with a password. Save a copy without one and try again.",
        ),
        RenderError::Unreadable => Error::invalid("This file can't be opened. It may be damaged."),
        RenderError::TooManyPages { pages, max } => Error::invalid(format!(
            "This PDF has {pages} pages; labels can have at most {max}."
        )),
        RenderError::TooLarge { .. } => too_large(),
        RenderError::PageTooLarge(_) => Error::invalid("This page or image is too large to print."),
        RenderError::NoSuchPage { .. } => no_such_page(),
        RenderError::InvalidCrop(rule) => Error::invalid(rule),
        RenderError::Timeout { .. } => {
            Error::Unavailable("This file took too long to prepare. Try again.".to_owned())
        }
        RenderError::RendererUnavailable(why) => {
            tracing::warn!(%why, "the label renderer is not available");
            Error::Unavailable("Label printing isn't set up on the server.".to_owned())
        }
        other => Error::internal(format!("rendering: {other}")),
    }
}

/// 413 for a label file over 20 MB.
pub fn too_large() -> Error {
    Error::PayloadTooLarge("This file is too large (at most 20 MB).".to_owned())
}

/// 415 for anything but PDF, PNG or JPEG.
pub fn unsupported_type() -> Error {
    Error::UnsupportedMediaType("Use a PDF, PNG or JPEG file.".to_owned())
}

/// 422 for a page past the last one.
pub fn no_such_page() -> Error {
    Error::invalid("That page doesn't exist.")
}

/// The 409 the app recognises by its `type` and turns into "Print again?":
/// a print of this case was made less than ten minutes ago.
pub fn recently_printed(printed_at: DateTime<Utc>, now: DateTime<Utc>) -> Response {
    let minutes = now.signed_duration_since(printed_at).num_minutes().max(0);
    let ago = match minutes {
        0 => "less than a minute ago".to_owned(),
        1 => "1 minute ago".to_owned(),
        n => format!("{n} minutes ago"),
    };
    let problem = Problem {
        kind: "/problems/recently-printed".to_owned(),
        title: "Printed recently".to_owned(),
        status: StatusCode::CONFLICT.as_u16(),
        detail: format!("This label was printed {ago}. Print it again?"),
        code: "conflict".to_owned(),
    };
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
                Error::invalid("send an Idempotency-Key header, a new one for each print")
            })?;
        if !rules::valid_print_key(value) {
            return Err(Error::invalid(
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
                "Label printing isn't set up on the server.",
            ),
        ];
        for (err, status, detail) in cases {
            let problem = ApiError(render_error(err)).problem();
            assert_eq!((problem.status, problem.detail.as_str()), (status, detail));
        }
        let internal = ApiError(render_error(RenderError::Internal("boom".into()))).problem();
        assert_eq!(internal.status, 500);
    }

    #[test]
    fn the_reprint_question_counts_minutes() {
        let now = Utc::now();
        let response = recently_printed(now - chrono::Duration::seconds(200), now);
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
    }
}
