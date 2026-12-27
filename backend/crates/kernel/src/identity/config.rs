//! Identity settings from `boot.env`, validated at start-up.
//!
//! | Variable | Required | Meaning |
//! |---|---|---|
//! | `THUIS_AUTH_RATE_BURST` | no (30) | public sign-in requests one IP address may make at once |
//! | `THUIS_AUTH_RATE_PER_MINUTE` | no (30) | how fast that allowance refills |
//! | `THUIS_TRUSTED_PROXIES` | no (`private`) | which TCP peers may name the client in `CF-Connecting-IP`: `private` (private, loopback and link-local addresses: cloudflared on a Docker network), `none`, or comma-separated addresses and networks (`172.18.0.0/16`) |
//!
//! Sign-in needs nothing else: invites, the console's QR code and login
//! links are all Thuis' own. The settings of sign-in with Pocket ID
//! ([`RETIRED`]) are ignored; the start hook logs a warning for each one
//! that is still set, so it can be taken out of the deployment.

use super::ratelimit::TrustedProxies;
use crate::config::{ConfigError, Source};

/// Settings of sign-in with Pocket ID, which is gone. Still set: a warning
/// at start-up, nothing else.
pub const RETIRED: &[&str] = &[
    "THUIS_OIDC_ISSUER",
    "THUIS_OIDC_CLIENT_ID",
    "THUIS_OIDC_CLIENT_SECRET_FILE",
    "THUIS_OIDC_INTERNAL_URL",
    "THUIS_OIDC_APP_REDIRECT_URIS",
    "THUIS_POCKET_ID_URL",
    "THUIS_POCKET_ID_API_KEY_FILE",
];

/// Everything the identity area reads from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityConfig {
    /// Per-IP limits on the public sign-in routes.
    pub rate_limit: RateLimitSettings,
    /// Which peers' `CF-Connecting-IP` counts.
    pub trusted_proxies: TrustedProxies,
    /// The [`RETIRED`] settings that are still set.
    pub retired_set: Vec<&'static str>,
}

/// A token bucket per client IP address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitSettings {
    /// Requests allowed at once.
    pub burst: u32,
    /// Refill rate.
    pub per_minute: u32,
}

impl Default for RateLimitSettings {
    fn default() -> Self {
        Self {
            burst: 30,
            per_minute: 30,
        }
    }
}

impl IdentityConfig {
    /// Loads and checks the variables above.
    pub fn load(src: &dyn Source) -> Result<Self, ConfigError> {
        let defaults = RateLimitSettings::default();
        let rate_limit = RateLimitSettings {
            burst: number(src, "THUIS_AUTH_RATE_BURST", defaults.burst)?,
            per_minute: number(src, "THUIS_AUTH_RATE_PER_MINUTE", defaults.per_minute)?,
        };

        let trusted_proxies = match src.get("THUIS_TRUSTED_PROXIES") {
            None => TrustedProxies::default(),
            Some(raw) => TrustedProxies::parse(&raw).ok_or_else(|| {
                invalid(
                    "THUIS_TRUSTED_PROXIES",
                    "must be private, none, or comma-separated addresses and networks (172.18.0.0/16)",
                )
            })?,
        };

        let retired_set = RETIRED
            .iter()
            .copied()
            .filter(|var| src.get(var).is_some())
            .collect();

        Ok(Self {
            rate_limit,
            trusted_proxies,
            retired_set,
        })
    }
}

fn invalid(var: &'static str, reason: &str) -> ConfigError {
    ConfigError::Invalid {
        var,
        reason: reason.to_owned(),
    }
}

fn number(src: &dyn Source, var: &'static str, default: u32) -> Result<u32, ConfigError> {
    match src.get(var) {
        None => Ok(default),
        Some(raw) => match raw.trim().parse::<u32>() {
            Ok(n) if (1..=10_000).contains(&n) => Ok(n),
            _ => Err(invalid(var, "must be a number from 1 to 10000")),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn src(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name: &str| map.get(name).cloned()
    }

    #[test]
    fn nothing_set_means_the_defaults() {
        let config = IdentityConfig::load(&src(&[])).unwrap();
        assert_eq!(config.rate_limit, RateLimitSettings::default());
        assert_eq!(config.trusted_proxies, TrustedProxies::Private);
        assert!(config.retired_set.is_empty());
    }

    #[test]
    fn rejects_unusable_settings() {
        let err = |pairs: &[(&str, &str)]| IdentityConfig::load(&src(pairs)).unwrap_err();
        err(&[("THUIS_AUTH_RATE_BURST", "0")]);
        err(&[("THUIS_AUTH_RATE_PER_MINUTE", "a lot")]);
        err(&[("THUIS_TRUSTED_PROXIES", "everyone")]);
        assert_eq!(
            IdentityConfig::load(&src(&[("THUIS_TRUSTED_PROXIES", "none")]))
                .unwrap()
                .trusted_proxies,
            TrustedProxies::Nobody
        );
    }

    /// A deployment that still has Pocket ID's settings starts as usual;
    /// they are only named, so they can go. Empty counts as unset (the old
    /// compose file passes them empty when Pocket ID was not set up).
    #[test]
    fn pocket_id_settings_are_named_and_ignored() {
        let config = IdentityConfig::load(&src(&[
            ("THUIS_OIDC_ISSUER", "https://auth.wystudio.be"),
            ("THUIS_OIDC_CLIENT_ID", "thuis"),
            (
                "THUIS_OIDC_CLIENT_SECRET_FILE",
                "/run/secrets/oidc_client_secret",
            ),
            ("THUIS_OIDC_INTERNAL_URL", ""),
            ("THUIS_POCKET_ID_URL", "  "),
        ]))
        .unwrap();
        assert_eq!(
            config.retired_set,
            [
                "THUIS_OIDC_ISSUER",
                "THUIS_OIDC_CLIENT_ID",
                "THUIS_OIDC_CLIENT_SECRET_FILE"
            ]
        );
    }
}
