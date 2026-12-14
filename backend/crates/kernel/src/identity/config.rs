//! Identity settings from `boot.env`, validated at start-up.
//!
//! | Variable | Required | Meaning |
//! |---|---|---|
//! | `THUIS_OIDC_ISSUER` | for sign-in | Pocket ID's public URL, `https://auth.wystudio.be` (the ID tokens' `iss`) |
//! | `THUIS_OIDC_CLIENT_ID` | with the issuer | the OIDC client Thuis is in Pocket ID |
//! | `THUIS_OIDC_CLIENT_SECRET_FILE` | with the issuer | absolute path of a file holding the client secret |
//! | `THUIS_OIDC_INTERNAL_URL` | no | where the server itself reaches Pocket ID (`http://pocket-id:1411`) to read its discovery document; default the issuer |
//! | `THUIS_OIDC_APP_REDIRECT_URIS` | no (`thuis://auth/callback`) | comma-separated redirect URIs the iPhone app may ask for, compared exactly |
//! | `THUIS_POCKET_ID_URL` | no | Pocket ID's admin API (`http://pocket-id:1411`); with the key, invites create the newcomer's Pocket ID account |
//! | `THUIS_POCKET_ID_API_KEY_FILE` | with the URL | absolute path of a file holding a Pocket ID API key (permissions `users:write` and `users:login-codes`) |
//! | `THUIS_AUTH_RATE_BURST` | no (30) | public sign-in requests one IP address may make at once |
//! | `THUIS_AUTH_RATE_PER_MINUTE` | no (30) | how fast that allowance refills |
//! | `THUIS_TRUSTED_PROXIES` | no (`private`) | which TCP peers may name the client in `CF-Connecting-IP`: `private` (private, loopback and link-local addresses: cloudflared on a Docker network), `none`, or comma-separated addresses and networks (`172.18.0.0/16`) |
//!
//! The three `THUIS_OIDC_*` client settings come together or not at all.
//! Without them the server still runs (login links and existing sessions
//! work), and the sign-in routes answer that sign-in is not set up. The same
//! holds for the two `THUIS_POCKET_ID_*` settings: without them, the admin
//! creates the newcomer's Pocket ID account by hand (see CONVENTIONS.md).
//!
//! The issuer must be `https://`, except on a loopback address (tests). The
//! internal URL and the Pocket ID API may be plain `http://` on the app's
//! private Docker network.

use std::path::PathBuf;

use url::Url;

use super::ratelimit::TrustedProxies;
use crate::config::{ConfigError, Source};

/// Default redirect URI of the iPhone app.
pub const DEFAULT_APP_REDIRECT_URI: &str = "thuis://auth/callback";

/// Everything the identity area reads from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityConfig {
    /// Sign-in with Pocket ID, if configured.
    pub oidc: Option<OidcSettings>,
    /// Pocket ID's admin API, if configured.
    pub pocket_id: Option<PocketIdSettings>,
    /// Redirect URIs the app may use, compared exactly.
    pub app_redirect_uris: Vec<String>,
    /// Per-IP limits on the public sign-in routes.
    pub rate_limit: RateLimitSettings,
    /// Which peers' `CF-Connecting-IP` counts.
    pub trusted_proxies: TrustedProxies,
}

/// The OIDC client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcSettings {
    /// Expected `iss`, without a trailing slash.
    pub issuer: String,
    /// Our client id at Pocket ID.
    pub client_id: String,
    /// File with the client secret (read at start-up).
    pub client_secret_file: PathBuf,
    /// The discovery document's URL.
    pub discovery_url: Url,
}

/// Pocket ID's admin API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PocketIdSettings {
    /// Base URL, without a trailing slash.
    pub url: String,
    /// File with the API key (read at start-up).
    pub api_key_file: PathBuf,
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
        let issuer = src.get("THUIS_OIDC_ISSUER");
        let client_id = src.get("THUIS_OIDC_CLIENT_ID");
        let secret_file = src.get("THUIS_OIDC_CLIENT_SECRET_FILE");
        let oidc = match (issuer, client_id, secret_file) {
            (None, None, None) => None,
            (Some(issuer), Some(client_id), Some(secret_file)) => {
                let issuer_url = parse_url("THUIS_OIDC_ISSUER", &issuer)?;
                if issuer_url.scheme() != "https" && !is_loopback(&issuer_url) {
                    return Err(invalid(
                        "THUIS_OIDC_ISSUER",
                        "must be https:// (plain http only on a loopback address)",
                    ));
                }
                if issuer_url.query().is_some() || issuer_url.fragment().is_some() {
                    return Err(invalid(
                        "THUIS_OIDC_ISSUER",
                        "must not have a query or fragment",
                    ));
                }
                let issuer = issuer.trim().trim_end_matches('/').to_owned();
                let discovery_base = match src.get("THUIS_OIDC_INTERNAL_URL") {
                    Some(raw) => {
                        let url = parse_url("THUIS_OIDC_INTERNAL_URL", &raw)?;
                        url.as_str().trim_end_matches('/').to_owned()
                    }
                    None => issuer.clone(),
                };
                let discovery_url = Url::parse(&format!(
                    "{discovery_base}/.well-known/openid-configuration"
                ))
                .map_err(|e| invalid("THUIS_OIDC_ISSUER", &e.to_string()))?;
                let client_id = client_id.trim().to_owned();
                if client_id.len() > 200 {
                    return Err(invalid("THUIS_OIDC_CLIENT_ID", "is too long"));
                }
                Some(OidcSettings {
                    issuer,
                    client_id,
                    client_secret_file: absolute_path(
                        "THUIS_OIDC_CLIENT_SECRET_FILE",
                        &secret_file,
                    )?,
                    discovery_url,
                })
            }
            _ => {
                return Err(invalid(
                    "THUIS_OIDC_ISSUER",
                    "THUIS_OIDC_ISSUER, THUIS_OIDC_CLIENT_ID and THUIS_OIDC_CLIENT_SECRET_FILE \
                     must be set together",
                ));
            }
        };
        if oidc.is_none() && src.get("THUIS_OIDC_INTERNAL_URL").is_some() {
            return Err(invalid(
                "THUIS_OIDC_INTERNAL_URL",
                "needs THUIS_OIDC_ISSUER and the client settings",
            ));
        }

        let pocket_id = match (
            src.get("THUIS_POCKET_ID_URL"),
            src.get("THUIS_POCKET_ID_API_KEY_FILE"),
        ) {
            (None, None) => None,
            (Some(url), Some(key_file)) => {
                let parsed = parse_url("THUIS_POCKET_ID_URL", &url)?;
                Some(PocketIdSettings {
                    url: parsed.as_str().trim_end_matches('/').to_owned(),
                    api_key_file: absolute_path("THUIS_POCKET_ID_API_KEY_FILE", &key_file)?,
                })
            }
            _ => {
                return Err(invalid(
                    "THUIS_POCKET_ID_URL",
                    "THUIS_POCKET_ID_URL and THUIS_POCKET_ID_API_KEY_FILE must be set together",
                ));
            }
        };
        if pocket_id.is_some() && oidc.is_none() {
            return Err(invalid(
                "THUIS_POCKET_ID_URL",
                "needs sign-in (THUIS_OIDC_ISSUER and the client settings) as well",
            ));
        }

        let app_redirect_uris = match src.get("THUIS_OIDC_APP_REDIRECT_URIS") {
            None => vec![DEFAULT_APP_REDIRECT_URI.to_owned()],
            Some(raw) => {
                let uris: Vec<String> = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                for uri in &uris {
                    let url = parse_url("THUIS_OIDC_APP_REDIRECT_URIS", uri)?;
                    if url.fragment().is_some() || url.query().is_some() || uri.len() > 200 {
                        return Err(invalid(
                            "THUIS_OIDC_APP_REDIRECT_URIS",
                            "redirect URIs have no query or fragment and at most 200 characters",
                        ));
                    }
                }
                if uris.is_empty() {
                    return Err(invalid("THUIS_OIDC_APP_REDIRECT_URIS", "lists no URI"));
                }
                uris
            }
        };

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

        Ok(Self {
            oidc,
            pocket_id,
            app_redirect_uris,
            rate_limit,
            trusted_proxies,
        })
    }
}

fn invalid(var: &'static str, reason: &str) -> ConfigError {
    ConfigError::Invalid {
        var,
        reason: reason.to_owned(),
    }
}

fn parse_url(var: &'static str, raw: &str) -> Result<Url, ConfigError> {
    let url = Url::parse(raw.trim()).map_err(|e| invalid(var, &e.to_string()))?;
    if url.cannot_be_a_base() || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid(var, "must be a plain URL without credentials"));
    }
    Ok(url)
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn absolute_path(var: &'static str, raw: &str) -> Result<PathBuf, ConfigError> {
    let path = PathBuf::from(raw.trim());
    if !path.is_absolute() {
        return Err(invalid(var, "must be an absolute path"));
    }
    Ok(path)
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

    const OIDC: &[(&str, &str)] = &[
        ("THUIS_OIDC_ISSUER", "https://auth.wystudio.be/"),
        ("THUIS_OIDC_CLIENT_ID", "thuis"),
        ("THUIS_OIDC_CLIENT_SECRET_FILE", "/run/secrets/oidc"),
    ];

    #[test]
    fn nothing_set_means_sign_in_is_off() {
        let config = IdentityConfig::load(&src(&[])).unwrap();
        assert_eq!(config.oidc, None);
        assert_eq!(config.pocket_id, None);
        assert_eq!(config.app_redirect_uris, vec![DEFAULT_APP_REDIRECT_URI]);
        assert_eq!(config.rate_limit, RateLimitSettings::default());
        assert_eq!(config.trusted_proxies, TrustedProxies::Private);
    }

    #[test]
    fn loads_the_oidc_client() {
        let mut pairs = OIDC.to_vec();
        pairs.push(("THUIS_OIDC_INTERNAL_URL", "http://pocket-id:1411"));
        pairs.push(("THUIS_POCKET_ID_URL", "http://pocket-id:1411/"));
        pairs.push(("THUIS_POCKET_ID_API_KEY_FILE", "/run/secrets/pocket-id"));
        pairs.push((
            "THUIS_OIDC_APP_REDIRECT_URIS",
            "thuis://auth/callback, thuis-dev://auth/callback",
        ));
        let config = IdentityConfig::load(&src(&pairs)).unwrap();
        let oidc = config.oidc.unwrap();
        assert_eq!(oidc.issuer, "https://auth.wystudio.be");
        assert_eq!(
            oidc.discovery_url.as_str(),
            "http://pocket-id:1411/.well-known/openid-configuration"
        );
        assert_eq!(config.pocket_id.unwrap().url, "http://pocket-id:1411");
        assert_eq!(config.app_redirect_uris.len(), 2);
    }

    #[test]
    fn rejects_partial_or_unsafe_settings() {
        let err = |pairs: &[(&str, &str)]| IdentityConfig::load(&src(pairs)).unwrap_err();
        err(&OIDC[..2]);
        let mut http = OIDC.to_vec();
        http[0] = ("THUIS_OIDC_ISSUER", "http://auth.wystudio.be");
        err(&http);
        let mut relative = OIDC.to_vec();
        relative[2] = ("THUIS_OIDC_CLIENT_SECRET_FILE", "secret.txt");
        err(&relative);
        err(&[("THUIS_POCKET_ID_URL", "http://pocket-id:1411")]);
        err(&[
            ("THUIS_POCKET_ID_URL", "http://pocket-id:1411"),
            ("THUIS_POCKET_ID_API_KEY_FILE", "/k"),
        ]);
        err(&[("THUIS_AUTH_RATE_BURST", "0")]);
        err(&[("THUIS_OIDC_APP_REDIRECT_URIS", "thuis://cb#x")]);
        err(&[("THUIS_TRUSTED_PROXIES", "everyone")]);
        assert_eq!(
            IdentityConfig::load(&src(&[("THUIS_TRUSTED_PROXIES", "none")]))
                .unwrap()
                .trusted_proxies,
            TrustedProxies::Nobody
        );

        let mut loopback = OIDC.to_vec();
        loopback[0] = ("THUIS_OIDC_ISSUER", "http://127.0.0.1:4000");
        assert!(IdentityConfig::load(&src(&loopback)).is_ok());
    }
}
