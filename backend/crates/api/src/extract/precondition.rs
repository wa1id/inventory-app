//! Optimistic concurrency: every module row has a `version` column; reads
//! send it as `ETag: "<version>"`, writes must send it back as `If-Match`.
//!
//! ```ignore
//! async fn update(IfMatch(version): IfMatch, Db(db): Db, ...) -> ApiResult<impl IntoResponse> {
//!     let row = query!("UPDATE m.t SET ... WHERE id = $1 AND version = $2 AND deleted_at IS NULL
//!                       RETURNING version", id, version).fetch_optional(&mut *tx).await?;
//!     let Some(row) = row else {
//!         // Distinguish "gone or invisible" (404) from "changed" (412).
//!         return Err(match query_scalar!("SELECT version FROM m.t WHERE id = $1", id)
//!             .fetch_optional(&mut *tx).await? {
//!             Some(_) => Error::PreconditionFailed("someone else changed this first".into()),
//!             None => Error::not_found("thing"),
//!         }.into());
//!     };
//!     Ok(([(header::ETAG, etag(row.version))], Json(...)))
//! }
//! ```

use axum::extract::FromRequestParts;
use http::request::Parts;
use http::{HeaderValue, header};
use thuis_kernel::Error;

use crate::error::ApiError;

/// The `version` a write is based on, from `If-Match: "<version>"` (weak
/// `W/"<version>"` accepted). Missing: 428; malformed: 422.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IfMatch(pub i32);

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let value = parts.headers.get(header::IF_MATCH).ok_or_else(|| {
            Error::PreconditionRequired("send If-Match with the version you edited".into())
        })?;
        parse(value)
            .map(IfMatch)
            .ok_or_else(|| Error::invalid("If-Match must be a quoted version, like \"3\"").into())
    }
}

fn parse(value: &HeaderValue) -> Option<i32> {
    let text = value.to_str().ok()?.trim();
    let text = text.strip_prefix("W/").unwrap_or(text);
    text.strip_prefix('"')?.strip_suffix('"')?.parse().ok()
}

/// The `ETag` header value for a row version: `"<version>"`.
pub fn etag(version: i32) -> HeaderValue {
    HeaderValue::from(version)
        .to_str()
        .ok()
        .and_then(|v| HeaderValue::from_str(&format!("\"{v}\"")).ok())
        .unwrap_or_else(|| HeaderValue::from_static("\"0\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_strong_and_weak_tags() {
        assert_eq!(parse(&HeaderValue::from_static("\"3\"")), Some(3));
        assert_eq!(parse(&HeaderValue::from_static("W/\"12\"")), Some(12));
        assert_eq!(parse(&HeaderValue::from_static("3")), None);
        assert_eq!(parse(&HeaderValue::from_static("\"x\"")), None);
        assert_eq!(parse(&HeaderValue::from_static("*")), None);
    }

    #[test]
    fn etag_round_trips() {
        assert_eq!(etag(7), HeaderValue::from_static("\"7\""));
        assert_eq!(parse(&etag(41)), Some(41));
    }
}
