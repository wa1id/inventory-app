//! Pocket ID's admin REST API (optional): create a newcomer's account and a
//! one-time sign-in code for it, so they add a passkey without the admin
//! touching Pocket ID.
//!
//! * Authentication: an API key in `X-API-Key` (Pocket ID: My account ->
//!   Developers -> API keys; enable "API keys" under Administration ->
//!   Configuration -> Features). The key needs `users:write` and
//!   `users:login-codes`.
//! * `POST /api/admin/users` `{username, displayName, firstName}` -> `{id}`.
//!   The id is the OIDC subject of that person's ID tokens.
//! * `POST /api/admin/users/{id}/one-time-access-token` `{ttl}` ->
//!   `{token}`; the person opens `<issuer>/lc/<token>?redirect=<path>`,
//!   taps Sign in, and Pocket ID continues to `redirect` (a path on its own
//!   origin: the OIDC authorize URL).

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::token::{self, Secret};
use crate::error::{Error, Result};

/// The admin API client.
pub struct PocketIdApi {
    base: String,
    api_key: Secret,
    http: reqwest::Client,
}

impl std::fmt::Debug for PocketIdApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PocketIdApi")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateUser<'a> {
    username: &'a str,
    display_name: &'a str,
    first_name: &'a str,
}

#[derive(Deserialize)]
struct CreatedUser {
    id: String,
}

#[derive(Serialize)]
struct CreateToken {
    /// Seconds.
    ttl: u64,
}

#[derive(Deserialize)]
struct CreatedToken {
    token: String,
}

impl PocketIdApi {
    /// A client for `base` (`http://pocket-id:1411`, no trailing slash).
    pub fn new(base: &str, api_key: Secret, http: reqwest::Client) -> Self {
        Self {
            base: base.trim_end_matches('/').to_owned(),
            api_key,
            http,
        }
    }

    /// Creates a Pocket ID account for `display_name` and returns its id
    /// (the OIDC subject). The username is derived from the name plus a
    /// random suffix, so it never collides.
    pub async fn create_user(&self, display_name: &str) -> Result<String> {
        let username = username_for(display_name)?;
        let display: String = display_name.chars().take(100).collect();
        let first: String = display_name.chars().take(50).collect();
        let response = self
            .http
            .post(format!("{}/api/admin/users", self.base))
            .header("X-API-Key", self.api_key.expose())
            .json(&CreateUser {
                username: &username,
                display_name: &display,
                first_name: &first,
            })
            .send()
            .await
            .map_err(unreachable)?;
        let user: CreatedUser = parse(response, "create a user").await?;
        if !is_provider_id(&user.id) {
            return Err(Error::internal("Pocket ID returned an unusable user id"));
        }
        Ok(user.id)
    }

    /// A one-time sign-in code for the account `user_id`, valid for `ttl`.
    pub async fn one_time_access_token(&self, user_id: &str, ttl: Duration) -> Result<Secret> {
        if !is_provider_id(user_id) {
            return Err(Error::internal("not a Pocket ID user id"));
        }
        let response = self
            .http
            .post(format!(
                "{}/api/admin/users/{user_id}/one-time-access-token",
                self.base
            ))
            .header("X-API-Key", self.api_key.expose())
            .json(&CreateToken {
                ttl: ttl.as_secs().max(60),
            })
            .send()
            .await
            .map_err(unreachable)?;
        let created: CreatedToken = parse(response, "create a sign-in code").await?;
        if created.token.is_empty()
            || created.token.len() > 200
            || !created
                .token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(Error::internal(
                "Pocket ID returned an unusable sign-in code",
            ));
        }
        Ok(Secret::from_string(created.token))
    }
}

/// The page where the person uses a one-time code:
/// `<issuer>/lc/<token>?redirect=<path on the issuer's origin>`.
pub fn login_code_url(issuer: &str, token: &str, redirect: Option<&str>) -> String {
    let issuer = issuer.trim_end_matches('/');
    match redirect {
        Some(path) => {
            let encoded: String = url::form_urlencoded::byte_serialize(path.as_bytes()).collect();
            format!("{issuer}/lc/{token}?redirect={encoded}")
        }
        None => format!("{issuer}/lc/{token}"),
    }
}

/// Where a person adds a passkey to their Pocket ID account.
pub fn passkey_setup_url(issuer: &str) -> String {
    format!("{}/settings/account", issuer.trim_end_matches('/'))
}

/// Pocket ID user ids are UUIDs; accept that alphabet only, since the id
/// goes into a URL path.
pub fn is_provider_id(id: &str) -> bool {
    (1..=100).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// `sam-k3x9q` from "Sam": lowercase ASCII letters and digits of the name
/// (at most 30), a dash and 5 random characters.
fn username_for(display_name: &str) -> Result<String> {
    let mut base: String = display_name
        .chars()
        .filter_map(|c| {
            let c = fold_accent(c).to_ascii_lowercase();
            c.is_ascii_alphanumeric().then_some(c)
        })
        .take(30)
        .collect();
    if base.is_empty() {
        base.push_str("user");
    }
    let suffix: String = token::random()?
        .expose()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .take(5)
        .collect();
    Ok(format!("{base}-{suffix}"))
}

fn fold_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'a',
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => 'e',
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => 'o',
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'u',
        'ç' | 'Ç' => 'c',
        'ñ' | 'Ñ' => 'n',
        'ÿ' | 'ý' | 'Ý' => 'y',
        other => other,
    }
}

fn unreachable(err: reqwest::Error) -> Error {
    tracing::warn!(error = %err, "Pocket ID admin API unreachable");
    Error::Unavailable("sign-in is not available right now; try again in a moment".into())
}

async fn parse<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    what: &str,
) -> Result<T> {
    let status = response.status();
    if !status.is_success() {
        // Error bodies hold a message, never a token.
        let body: String = response
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        tracing::warn!(%status, body, "Pocket ID refused to {what}");
        return Err(Error::Unavailable(
            "sign-in is not available right now; try again in a moment".into(),
        ));
    }
    response.json::<T>().await.map_err(|e| {
        tracing::warn!(error = %e, "Pocket ID answered something unexpected");
        Error::Unavailable("sign-in is not available right now; try again in a moment".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_are_plain_and_unique() {
        let a = username_for("Zoë Van den Berg").unwrap();
        assert!(a.starts_with("zoevandenberg-"), "{a}");
        assert_eq!(a.len(), "zoevandenberg-".len() + 5);
        assert!(username_for("李").unwrap().starts_with("user-"));
        assert_ne!(username_for("Sam").unwrap(), username_for("Sam").unwrap());
    }

    #[test]
    fn login_code_links() {
        assert_eq!(
            login_code_url(
                "https://auth.example/",
                "abc",
                Some("/authorize?client_id=x&state=y")
            ),
            "https://auth.example/lc/abc?redirect=%2Fauthorize%3Fclient_id%3Dx%26state%3Dy"
        );
        assert_eq!(
            login_code_url("https://auth.example", "abc", None),
            "https://auth.example/lc/abc"
        );
        assert_eq!(
            passkey_setup_url("https://auth.example/"),
            "https://auth.example/settings/account"
        );
        assert!(is_provider_id("6f1c2d3e-0000-4000-8000-000000000001"));
        assert!(!is_provider_id("../admin"));
    }
}
