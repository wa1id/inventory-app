//! Identity routes: joining with an invite, the console's sign-in QR code,
//! login links, sign-in with Pocket ID, sessions, sign-out, CSRF token.
//!
//! **Owner: identity workstream.** Two mount points:
//!
//! * [`routes`], under `/api/v1`: `/auth/invite`, `/auth/token`,
//!   `/auth/browser-sign-in/...`, `/auth/logout`, `/auth/csrf`,
//!   `/sessions...`, `/invites...` (JSON, problem errors).
//! * [`browser_routes`], at the root: `/invite/{code}`, `/sign-in/{code}`,
//!   `/auth/link/{code}`, `/auth/login`, `/auth/callback`, `POST
//!   /auth/logout` (redirects and small HTML pages).
//!
//! The public sign-in routes are rate limited per client address: the TCP
//! peer, or `CF-Connecting-IP` when the peer is a trusted proxy
//! (`THUIS_TRUSTED_PROXIES`, by default private addresses).
//!
//! Handlers here may use `state.db().system()` for kernel-internal work;
//! for anything done on behalf of a person, use the [`Db`](crate::Db)
//! extractor.

mod browser;
mod invites;
mod pages;
mod sessions;
mod sign_in;

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::header::{CONTENT_TYPE, RETRY_AFTER};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use thuis_kernel::identity::Identity;
use thuis_kernel::identity::ratelimit::TrustedProxies;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::{ApiError, AppState, Problem};

pub use sign_in::BINDING_COOKIE_PREFIX;

/// This area's routes (relative to `/api/v1`).
pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(sign_in::join))
        .routes(routes!(sign_in::token))
        .routes(routes!(browser::look))
        .routes(routes!(browser::approve))
        .routes(routes!(sign_in::logout))
        .routes(routes!(sign_in::csrf_token))
        .routes(routes!(sessions::list))
        .routes(routes!(sessions::revoke))
        .routes(routes!(sessions::put_push))
        .routes(routes!(invites::create, invites::list))
        .routes(routes!(invites::get, invites::revoke))
        .routes(routes!(invites::qr_svg))
}

/// The browser routes, mounted at the root (outside `/api/v1`).
pub fn browser_routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(sign_in::login))
        .routes(routes!(sign_in::callback))
        .routes(routes!(sign_in::open_invite))
        .routes(routes!(sign_in::open_browser_sign_in))
        .routes(routes!(sign_in::show_login_link, sign_in::use_login_link))
        .routes(routes!(sign_in::logout_form))
}

/// The identity service (registered by the kernel's start hook).
fn service(state: &AppState) -> Result<Arc<Identity>, ApiError> {
    Ok(state.services().require::<Identity>()?)
}

/// Who calls a public sign-in route: the rate-limit key and the page
/// language. Never rejects.
#[derive(Debug, Clone)]
pub(crate) struct Caller {
    /// [`Identity::client_key`]: `CF-Connecting-IP` (set by Cloudflare in
    /// front of Thuis) when the TCP peer is a trusted proxy, else the peer
    /// address; IPv6 per /64.
    key: String,
    lang: pages::Lang,
}

impl Caller {
    /// The rate-limit key (the console's sign-in page counts its requests
    /// for a new QR code too).
    pub(crate) fn key(&self) -> &str {
        &self.key
    }
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Infallible> {
        let (peer, forwarded) = addresses(parts);
        let key = match service(state) {
            Ok(identity) => identity.client_key(peer, forwarded),
            Err(_) => thuis_kernel::identity::ratelimit::client_key(
                &TrustedProxies::Nobody,
                peer,
                forwarded,
            ),
        };
        Ok(Self {
            key,
            lang: pages::Lang::from_headers(&parts.headers),
        })
    }
}

/// The TCP peer and the address in `CF-Connecting-IP`, if any.
fn addresses(parts: &Parts) -> (Option<IpAddr>, Option<IpAddr>) {
    let forwarded = parts
        .headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<IpAddr>().ok());
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip());
    (peer, forwarded)
}

/// 429 problem with `Retry-After` (the JSON routes).
fn too_many_problem(wait: Duration) -> Response {
    let problem = Problem::new(
        "/problems/too-many-requests",
        "Too many requests",
        StatusCode::TOO_MANY_REQUESTS,
        "too many sign-in attempts; wait a minute and try again",
        "too_many_requests",
    );
    let mut response = (StatusCode::TOO_MANY_REQUESTS, axum::Json(problem)).into_response();
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/problem+json"),
    );
    headers.insert(RETRY_AFTER, HeaderValue::from(wait.as_secs().max(1)));
    response
}

#[cfg(test)]
mod tests {
    use axum::http::Request;
    use thuis_kernel::identity::ratelimit::client_key;

    use super::*;

    fn parts(cf: Option<&'static str>, peer: Option<&str>) -> Parts {
        let mut builder = Request::builder().uri("/auth/login");
        if let Some(cf) = cf {
            builder = builder.header("cf-connecting-ip", cf);
        }
        let (mut parts, ()) = builder.body(()).unwrap().into_parts();
        if let Some(peer) = peer {
            parts
                .extensions
                .insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        }
        parts
    }

    fn key(cf: Option<&'static str>, peer: Option<&str>) -> String {
        let (peer, forwarded) = addresses(&parts(cf, peer));
        client_key(&TrustedProxies::Private, peer, forwarded)
    }

    #[test]
    fn client_key_believes_cloudflare_only_through_a_trusted_peer() {
        assert_eq!(
            key(Some("203.0.113.7"), Some("10.0.0.2:5555")),
            "203.0.113.7"
        );
        assert_eq!(key(Some("not an ip"), Some("10.0.0.2:5555")), "10.0.0.2");
        // Straight from the internet: the header is ignored.
        assert_eq!(
            key(Some("203.0.113.7"), Some("198.51.100.4:5555")),
            "198.51.100.4"
        );
        assert_eq!(key(None, None), "unknown");
    }
}
