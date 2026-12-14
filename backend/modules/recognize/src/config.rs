//! The module's settings. The binary builds them from the environment
//! ([`RecognizeConfig::load`] with the process environment as the source);
//! the module itself never looks at the environment.
//!
//! | Variable | Default | Meaning |
//! |---|---|---|
//! | `THUIS_ANTHROPIC_API_KEY_FILE` | unset: recognition off | absolute path of a file holding the API key (a Docker secret); an empty file also means off |
//! | `THUIS_RECOGNIZE_MODEL` | `claude-haiku-5-5` | the model id sent to the Messages API |
//! | `THUIS_ANTHROPIC_BASE_URL` | `https://api.anthropic.com` | where the API is; `https` except on `localhost` / `127.0.0.1` / `::1` (tests) |

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use thuis_kernel::config::{ConfigError, Source};
use url::Url;
use zeroize::Zeroizing;

use crate::limits::RateLimits;

/// The secret key variable.
pub const KEY_FILE_VAR: &str = "THUIS_ANTHROPIC_API_KEY_FILE";
/// The model variable.
pub const MODEL_VAR: &str = "THUIS_RECOGNIZE_MODEL";
/// The API location variable.
pub const BASE_URL_VAR: &str = "THUIS_ANTHROPIC_BASE_URL";

/// The model when `THUIS_RECOGNIZE_MODEL` is not set: today's default
/// (`server/src/adapters/index.ts`).
pub const DEFAULT_MODEL: &str = "claude-haiku-5-5";
/// The API when `THUIS_ANTHROPIC_BASE_URL` is not set.
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";

/// The Anthropic API key. `Debug` prints `[redacted]`; the memory is wiped
/// when it is dropped. It leaves this type only as the `x-api-key` header of
/// a request (marked sensitive).
#[derive(Clone)]
pub struct ApiKey(Zeroizing<String>);

impl ApiKey {
    /// Wraps a key (trimmed). `None` when nothing is left.
    pub fn new(raw: impl Into<String>) -> Option<Self> {
        let raw = Zeroizing::new(raw.into());
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(Self(Zeroizing::new(trimmed.to_owned())))
    }

    /// The key, for the request header only.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Timeouts and limits. The defaults are the contract's; tests shorten them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tuning {
    /// Per-person and household allowances.
    pub rate: RateLimits,
    /// Calls to the API at once (4).
    pub concurrent_calls: usize,
    /// How long a call waits for a free slot before the server says it is
    /// busy (5 s).
    pub queue_wait: Duration,
    /// The whole call, retry included (20 s).
    pub call_timeout: Duration,
    /// Pause before the one retry after a 529 or 5xx (1 s).
    pub retry_delay: Duration,
    /// Connecting to the API (5 s).
    pub connect_timeout: Duration,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            rate: RateLimits::default(),
            concurrent_calls: 4,
            queue_wait: Duration::from_secs(5),
            call_timeout: Duration::from_secs(20),
            retry_delay: Duration::from_secs(1),
            connect_timeout: Duration::from_secs(5),
        }
    }
}

/// Everything the module needs.
#[derive(Debug, Clone)]
pub struct RecognizeConfig {
    /// The API key; `None` switches recognition off (503, no call made).
    pub api_key: Option<ApiKey>,
    /// The model id.
    pub model: String,
    /// The API's origin (`https://api.anthropic.com`); requests go to
    /// `<base>/v1/messages`.
    pub base_url: Url,
    /// Timeouts and limits.
    pub tuning: Tuning,
}

impl RecognizeConfig {
    /// Recognition switched off: for the commands that never serve
    /// (`migrate`, `verify`, `openapi`) and for tests.
    pub fn off() -> Self {
        Self {
            api_key: None,
            model: DEFAULT_MODEL.to_owned(),
            base_url: default_base_url(),
            tuning: Tuning::default(),
        }
    }

    /// Recognition on, with `api_key` against `base_url`, defaults otherwise.
    pub fn new(api_key: ApiKey, base_url: Url) -> Self {
        Self {
            api_key: Some(api_key),
            base_url,
            ..Self::off()
        }
    }

    /// Whether a key is configured.
    pub fn is_enabled(&self) -> bool {
        self.api_key.is_some()
    }

    /// Reads the three variables from `src` and the key from its file (read
    /// once, here). A variable that is set but unusable (a relative path, a
    /// file that cannot be read, a bad URL) is an error naming it, so
    /// `thuis serve` stops at start.
    pub fn load(src: &dyn Source) -> Result<Self, ConfigError> {
        let api_key = match src.get(KEY_FILE_VAR) {
            None => None,
            Some(raw) => {
                let path = PathBuf::from(raw.trim());
                if !path.is_absolute() {
                    return Err(ConfigError::Invalid {
                        var: KEY_FILE_VAR,
                        reason: "must be an absolute path".into(),
                    });
                }
                let contents = Zeroizing::new(std::fs::read_to_string(&path).map_err(|e| {
                    ConfigError::Invalid {
                        var: KEY_FILE_VAR,
                        reason: format!("cannot read {}: {}", path.display(), e.kind()),
                    }
                })?);
                // An empty file is the deployment's way of saying "off".
                ApiKey::new(contents.as_str())
            }
        };
        let model = match src.get(MODEL_VAR) {
            None => DEFAULT_MODEL.to_owned(),
            Some(raw) => {
                let model = raw.trim().to_owned();
                if model.len() > 100
                    || !model.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '@')
                    })
                {
                    return Err(ConfigError::Invalid {
                        var: MODEL_VAR,
                        reason: "must be a model id such as claude-haiku-5-5".into(),
                    });
                }
                model
            }
        };
        let base_url = match src.get(BASE_URL_VAR) {
            None => default_base_url(),
            Some(raw) => parse_base_url(raw.trim()).map_err(|reason| ConfigError::Invalid {
                var: BASE_URL_VAR,
                reason,
            })?,
        };
        Ok(Self {
            api_key,
            model,
            base_url,
            tuning: Tuning::default(),
        })
    }
}

#[allow(clippy::expect_used)] // A constant that parses (a test checks it).
fn default_base_url() -> Url {
    Url::parse(DEFAULT_BASE_URL).expect("DEFAULT_BASE_URL parses")
}

/// An origin (scheme, host, port; an optional base path), `https` unless
/// the host is the loopback.
fn parse_base_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|e| e.to_string())?;
    if url.query().is_some() || url.fragment().is_some() {
        return Err("must not have a query or fragment".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not contain a user name or password".into());
    }
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match url.scheme() {
        "https" => Ok(url),
        "http" if loopback => Ok(url),
        "http" => Err("must use https (http only for localhost)".into()),
        _ => Err("must be an https:// URL".into()),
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
    fn off_by_default() {
        let config = RecognizeConfig::load(&src(&[])).unwrap();
        assert!(!config.is_enabled());
        assert_eq!(config.model, "claude-haiku-5-5");
        assert_eq!(config.base_url.as_str(), "https://api.anthropic.com/");
        assert_eq!(config.tuning, Tuning::default());
    }

    #[test]
    fn the_key_is_trimmed_and_never_printed() {
        let key = ApiKey::new("  sk-ant-test-123\n").unwrap();
        assert_eq!(key.expose(), "sk-ant-test-123");
        let config = RecognizeConfig::new(key.clone(), default_base_url());
        let printed = format!("{config:?} {key:?}");
        assert!(!printed.contains("sk-ant"), "{printed}");
        assert!(printed.contains("[redacted]"));
        assert!(ApiKey::new(" \n\t").is_none());
    }

    #[test]
    fn names_the_variable_that_is_wrong() {
        let var = |pairs: &[(&str, &str)]| match RecognizeConfig::load(&src(pairs)) {
            Err(ConfigError::Invalid { var, .. }) => var,
            other => panic!("expected an error, got {other:?}"),
        };
        assert_eq!(var(&[(KEY_FILE_VAR, "secrets/key")]), KEY_FILE_VAR);
        assert_eq!(
            var(&[(KEY_FILE_VAR, "/nonexistent/thuis/key")]),
            KEY_FILE_VAR
        );
        assert_eq!(var(&[(MODEL_VAR, "claude haiku")]), MODEL_VAR);
        assert_eq!(
            var(&[(BASE_URL_VAR, "http://api.anthropic.com")]),
            BASE_URL_VAR
        );
        assert_eq!(var(&[(BASE_URL_VAR, "ftp://localhost")]), BASE_URL_VAR);
        assert_eq!(
            var(&[(BASE_URL_VAR, "https://u:p@api.anthropic.com")]),
            BASE_URL_VAR
        );
        assert_eq!(var(&[(BASE_URL_VAR, "not a url")]), BASE_URL_VAR);
    }

    #[test]
    fn accepts_a_model_and_a_local_api() {
        let config = RecognizeConfig::load(&src(&[
            (MODEL_VAR, "claude-sonnet-5-5"),
            (BASE_URL_VAR, "http://127.0.0.1:18123"),
        ]))
        .unwrap();
        assert_eq!(config.model, "claude-sonnet-5-5");
        assert_eq!(config.base_url.as_str(), "http://127.0.0.1:18123/");
        for ok in [
            "http://localhost:9",
            "https://proxy.example/anthropic",
            "http://[::1]:80",
        ] {
            assert!(parse_base_url(ok).is_ok(), "{ok}");
        }
    }
}
