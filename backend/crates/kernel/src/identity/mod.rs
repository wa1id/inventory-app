//! Identity: who is signing in.
//!
//! **Owner: identity workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! * [`token`]: random secrets, stored only as SHA-256; PKCE helpers.
//! * [`session`]: create sessions (with [`session::Lifetime`]), resolve a
//!   bearer token or cookie to an [`Actor`](crate::Actor), list, revoke, and
//!   the Apple push token per device ([`session::push_targets`] for the push
//!   worker).
//! * [`invites`]: QR invites (15 minutes, single use), which are how a phone
//!   gets in, and break-glass login links.
//! * [`browser_sign_in`]: the console's sign-in QR code, approved from the
//!   admin's phone.
//! * [`flow`]: joining with an invite, and sign-in with Pocket ID (OIDC code
//!   flow with PKCE, state, nonce and a browser-binding cookie; optional),
//!   for the web console and app builds up to 20.
//! * [`oidc`]: the relying party (discovery, JWKS cache with rotation, ID
//!   token validation).
//! * [`agents`]: agent credentials (print agent, thuis-backup).
//!   [`app_sessions`]: app sessions made on the command line (`thuis admin
//!   app-session`), for the app's development loop and support.
//! * [`csrf`]: per-session CSRF tokens and the origin check for cookie
//!   sessions. [`redirect`]: safe return paths. [`ratelimit`]: per-IP token
//!   bucket for the public sign-in routes. [`qr`]: QR images.
//! * [`config`]: `THUIS_OIDC_*`, `THUIS_AUTH_RATE_*`.
//!
//! The start hook loads the settings, reads the secret files, registers the
//! [`Identity`] service (`state.services().require::<Identity>()`) and
//! spawns the sweeper (expired sign-ins and codes, old sessions).

pub mod agents;
pub mod app_sessions;
pub mod browser_sign_in;
pub mod config;
pub mod csrf;
pub mod flow;
pub mod invites;
pub mod oidc;
pub mod qr;
pub mod ratelimit;
mod record;
pub mod redirect;
pub mod session;
pub mod token;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use thuis_db::Database;
use url::Url;
use uuid::Uuid;

use self::config::IdentityConfig;
use self::oidc::OidcClient;
use self::ratelimit::{RateLimiter, TrustedProxies};
use self::token::Secret;
use crate::boot::Boot;
use crate::error::{Error, Result};

/// How often the sweeper runs.
const SWEEP_EVERY: Duration = Duration::from_secs(600);
/// Ended sessions are kept this many days (the person's session list only
/// shows active ones), then deleted.
const KEEP_ENDED_SESSIONS_DAYS: i32 = 30;

/// The identity service: settings, the OIDC client, the rate limiter, the
/// codes of open invites (for their QR images) and the browsers waiting to
/// be approved.
/// Registered at start-up; handlers get it with
/// `state.services().require::<Identity>()`.
pub struct Identity {
    origin: String,
    secure_cookies: bool,
    oidc: Option<OidcClient>,
    app_redirect_uris: Vec<String>,
    limiter: RateLimiter,
    trusted_proxies: TrustedProxies,
    open_codes: Mutex<HashMap<Uuid, (Secret, DateTime<Utc>)>>,
    browser_sign_ins: browser_sign_in::Requests,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("origin", &self.origin)
            .field("oidc", &self.oidc)
            .finish_non_exhaustive()
    }
}

impl Identity {
    /// Builds the service (the start hook does this; tests may too).
    pub fn new(public_origin: &Url, config: &IdentityConfig, oidc: Option<OidcClient>) -> Self {
        Self {
            origin: public_origin.as_str().trim_end_matches('/').to_owned(),
            secure_cookies: secure_cookies_for(public_origin),
            oidc,
            app_redirect_uris: config.app_redirect_uris.clone(),
            limiter: RateLimiter::new(config.rate_limit),
            trusted_proxies: config.trusted_proxies.clone(),
            open_codes: Mutex::new(HashMap::new()),
            browser_sign_ins: browser_sign_in::Requests::default(),
        }
    }

    /// `THUIS_PUBLIC_ORIGIN` without the trailing slash.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Whether cookies get `Secure` (always, unless the public origin is
    /// `http://localhost`, `http://127.0.0.1` or `http://[::1]`).
    pub fn secure_cookies(&self) -> bool {
        self.secure_cookies
    }

    /// Whether sign-in with Pocket ID is configured.
    pub fn sign_in_enabled(&self) -> bool {
        self.oidc.is_some()
    }

    /// The identity provider's account page, where a person adds or removes
    /// their passkeys (`<issuer>/settings/account`). `None` when sign-in with
    /// Pocket ID is off.
    pub fn account_url(&self) -> Option<String> {
        self.oidc
            .as_ref()
            .map(|oidc| format!("{}/settings/account", oidc.issuer().trim_end_matches('/')))
    }

    /// Our OIDC redirect URI: `<origin>/auth/callback`.
    pub fn callback_url(&self) -> String {
        format!("{}/auth/callback", self.origin)
    }

    /// The rate-limit key of a request from TCP `peer` that says it is for
    /// `forwarded` (`CF-Connecting-IP`), see [`ratelimit::client_key`].
    pub fn client_key(
        &self,
        peer: Option<std::net::IpAddr>,
        forwarded: Option<std::net::IpAddr>,
    ) -> String {
        ratelimit::client_key(&self.trusted_proxies, peer, forwarded)
    }

    /// Takes one request from `client`'s allowance (public sign-in routes).
    /// `Err` says how long to wait.
    pub fn rate_limit(&self, client: &str) -> std::result::Result<(), Duration> {
        self.limiter.check(client)
    }

    /// Keeps an open invite's code in memory so its QR image can be shown
    /// while it is valid. Codes are never stored in the database, so after
    /// a restart the QR of an older invite is gone (make a new invite).
    pub fn remember_invite_code(&self, id: Uuid, code: Secret, expires_at: DateTime<Utc>) {
        self.codes().insert(id, (code, expires_at));
    }

    /// The code of an open invite, if this process made it and it has not
    /// expired.
    pub fn invite_code(&self, id: Uuid) -> Option<String> {
        let now = Utc::now();
        self.codes()
            .get(&id)
            .filter(|(_, expires_at)| *expires_at > now)
            .map(|(code, _)| code.expose().to_owned())
    }

    /// Forgets an invite's code (used or revoked).
    pub fn forget_invite_code(&self, id: Uuid) {
        self.codes().remove(&id);
    }

    fn codes(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, (Secret, DateTime<Utc>)>> {
        self.open_codes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn prune(&self) {
        let now = Utc::now();
        self.codes().retain(|_, (_, expires_at)| *expires_at > now);
        self.limiter.prune();
        self.browser_sign_ins.prune();
    }
}

/// Whether cookies for `origin` get `Secure` (and, in the API, the
/// `__Host-` prefix): always, unless it is `http://localhost`,
/// `http://127.0.0.1` or `http://[::1]`.
pub fn secure_cookies_for(origin: &Url) -> bool {
    !is_local_http(origin)
}

fn is_local_http(origin: &Url) -> bool {
    origin.scheme() == "http"
        && match origin.host() {
            Some(url::Host::Domain(d)) => d == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        }
}

async fn read_secret(var: &str, path: &Path) -> Result<Secret> {
    let raw = tokio::fs::read_to_string(path)
        .await
        .map_err(|e| Error::internal(format!("cannot read the file named by {var}: {e}")))?;
    let value = raw.trim();
    if value.is_empty() {
        return Err(Error::internal(format!("the file named by {var} is empty")));
    }
    Ok(Secret::from_string(value.to_owned()))
}

/// Start-up hook: load the settings, read the secrets, register
/// [`Identity`], spawn the sweeper.
pub(crate) async fn start(boot: &mut Boot<'_>) -> Result<()> {
    let config = IdentityConfig::load(boot.env).map_err(|e| Error::internal(e.to_string()))?;
    let public_origin = &boot.config.http.public_origin;
    let oidc = match &config.oidc {
        Some(settings) => {
            let secret = read_secret(
                "THUIS_OIDC_CLIENT_SECRET_FILE",
                &settings.client_secret_file,
            )
            .await?;
            let callback = format!(
                "{}/auth/callback",
                public_origin.as_str().trim_end_matches('/')
            );
            let http = oidc::http_client().map_err(|e| Error::internal(e.to_string()))?;
            tracing::info!(issuer = %settings.issuer, "sign-in with Pocket ID is on");
            Some(OidcClient::new(
                &settings.issuer,
                &settings.client_id,
                secret,
                settings.discovery_url.clone(),
                callback,
                http,
                Arc::clone(boot.clock),
            ))
        }
        None => {
            tracing::info!(
                "THUIS_OIDC_ISSUER is not set: people get in with invites, the console with the app"
            );
            None
        }
    };
    boot.services
        .insert(Identity::new(public_origin, &config, oidc));
    let identity = boot
        .services
        .get::<Identity>()
        .ok_or_else(|| Error::internal("identity service missing right after insert"))?;

    let db = boot.db.clone();
    let cancel = boot.tasks.cancellation();
    boot.tasks.spawn("identity.sweeper", async move {
        let mut tick = tokio::time::interval(SWEEP_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = cancel.cancelled() => break,
                _ = tick.tick() => {
                    identity.prune();
                    if let Err(err) = sweep(&db).await {
                        tracing::warn!(error = %err, "identity sweep failed");
                    }
                }
            }
        }
    });
    Ok(())
}

/// Deletes finished or expired sign-ins and app codes, and sessions that
/// ended long ago. Returns the number of rows removed.
pub async fn sweep(db: &Database) -> Result<u64> {
    let mut tx = db.system().begin().await?;
    let flows =
        sqlx::query!("DELETE FROM core.auth_flows WHERE expires_at < now() - interval '1 hour'")
            .execute(&mut *tx)
            .await?
            .rows_affected();
    let codes = sqlx::query!(
        "DELETE FROM core.app_auth_codes WHERE expires_at < now() - interval '1 hour'"
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let sessions = session::purge_ended(&mut tx, KEEP_ENDED_SESSIONS_DAYS).await?;
    tx.commit().await?;
    Ok(flows + codes + sessions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn cookies_are_secure_except_on_local_http() {
        let config = IdentityConfig::load(&no_env).unwrap();
        let make = |origin: &str| Identity::new(&Url::parse(origin).unwrap(), &config, None);
        assert!(make("https://thuis.example").secure_cookies());
        assert!(make("http://thuis.test").secure_cookies());
        assert!(!make("http://localhost:8080").secure_cookies());
        assert!(!make("http://127.0.0.1:8080").secure_cookies());
        assert_eq!(
            make("https://thuis.example/").callback_url(),
            "https://thuis.example/auth/callback"
        );
    }

    #[test]
    fn invite_codes_are_kept_until_they_expire() {
        let config = IdentityConfig::load(&no_env).unwrap();
        let identity = Identity::new(&Url::parse("https://t.example").unwrap(), &config, None);
        let id = Uuid::now_v7();
        let code = token::generate(token::INVITE_PREFIX).unwrap();
        let value = code.expose().to_owned();
        identity.remember_invite_code(id, code, Utc::now() + chrono::Duration::minutes(15));
        assert_eq!(identity.invite_code(id), Some(value));
        identity.forget_invite_code(id);
        assert_eq!(identity.invite_code(id), None);

        let old = Uuid::now_v7();
        identity.remember_invite_code(
            old,
            token::generate(token::INVITE_PREFIX).unwrap(),
            Utc::now() - chrono::Duration::minutes(1),
        );
        assert_eq!(identity.invite_code(old), None);
    }
}
