//! CSRF protection for cookie sessions (the web console).
//!
//! Every web session has its own CSRF secret, derived from the session token
//! itself: `thuis_x_` + base64url(SHA-256("thuis.csrf.v1\0" + token)). Only
//! someone who holds the cookie value (HttpOnly, so not page scripts) or got
//! the token from a same-origin response can produce it, nothing extra is
//! stored, and it changes with every new session.
//!
//! An unsafe request (anything but GET, HEAD, OPTIONS, TRACE) authenticated
//! by the cookie must:
//!
//! * carry the token in `X-CSRF-Token` (or the `_csrf` form field, see
//!   `thuis_api::extract::CsrfForm`), and
//! * come from our own origin: `Origin` equal to `THUIS_PUBLIC_ORIGIN`, or,
//!   without `Origin`, a `Referer` on it. A request with neither is refused.
//!
//! Bearer requests (the apps, agents) are exempt: browsers never add an
//! `Authorization` header on their own.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use super::token::{CSRF_PREFIX, constant_time_eq};

/// The request header that carries the token.
pub const HEADER: &str = "x-csrf-token";
/// The form field that carries the token in a urlencoded form post.
pub const FORM_FIELD: &str = "_csrf";

/// The CSRF token of the session whose token (cookie value) is
/// `session_token`.
pub fn token_for(session_token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"thuis.csrf.v1\0");
    hasher.update(session_token.as_bytes());
    format!("{CSRF_PREFIX}{}", URL_SAFE_NO_PAD.encode(hasher.finalize()))
}

/// Whether `presented` is the CSRF token of `session_token`.
pub fn verify(session_token: &str, presented: &str) -> bool {
    constant_time_eq(
        token_for(session_token).as_bytes(),
        presented.trim().as_bytes(),
    )
}

/// Whether an HTTP method changes state (and so needs CSRF protection).
pub fn is_unsafe_method(method: &str) -> bool {
    !matches!(method, "GET" | "HEAD" | "OPTIONS" | "TRACE")
}

/// Whether the request comes from `public_origin` (`https://thuis.example`,
/// no trailing slash): its `Origin` header equals it, or, when there is no
/// `Origin`, its `Referer` is a URL on it. Neither header: refused.
pub fn same_origin(origin: Option<&str>, referer: Option<&str>, public_origin: &str) -> bool {
    let public_origin = public_origin.trim_end_matches('/');
    match (origin, referer) {
        (Some(origin), _) => origin.trim().eq_ignore_ascii_case(public_origin),
        (None, Some(referer)) => {
            let referer = referer.trim().as_bytes();
            let n = public_origin.len();
            referer
                .get(..n)
                .is_some_and(|start| start.eq_ignore_ascii_case(public_origin.as_bytes()))
                && referer.get(n) == Some(&b'/')
        }
        (None, None) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_per_session_and_verifiable() {
        let a = token_for("thuis_s_aaa");
        let b = token_for("thuis_s_bbb");
        assert_ne!(a, b);
        assert!(a.starts_with(CSRF_PREFIX));
        assert!(verify("thuis_s_aaa", &a));
        assert!(verify("thuis_s_aaa", &format!(" {a} ")));
        assert!(!verify("thuis_s_aaa", &b));
        assert!(!verify("thuis_s_aaa", ""));
        // Not the stored session hash.
        assert_ne!(
            a.trim_start_matches(CSRF_PREFIX),
            URL_SAFE_NO_PAD.encode(super::super::token::hash("thuis_s_aaa"))
        );
    }

    #[test]
    fn unsafe_methods() {
        for m in ["POST", "PUT", "PATCH", "DELETE"] {
            assert!(is_unsafe_method(m), "{m}");
        }
        for m in ["GET", "HEAD", "OPTIONS", "TRACE"] {
            assert!(!is_unsafe_method(m), "{m}");
        }
    }

    #[test]
    fn origin_and_referer_checks() {
        let o = "https://thuis.example";
        assert!(same_origin(Some("https://thuis.example"), None, o));
        assert!(same_origin(Some("https://THUIS.example"), None, o));
        assert!(!same_origin(Some("https://evil.example"), None, o));
        assert!(!same_origin(Some("https://thuis.example.evil"), None, o));
        assert!(!same_origin(
            Some("null"),
            Some("https://thuis.example/x"),
            o
        ));
        assert!(same_origin(None, Some("https://thuis.example/people"), o));
        assert!(!same_origin(None, Some("https://thuis.example"), o));
        assert!(!same_origin(None, Some("https://thuis.example.evil/x"), o));
        assert!(!same_origin(None, Some("https://thuis.example@evil/x"), o));
        assert!(!same_origin(None, None, o));
    }
}
