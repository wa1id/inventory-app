//! Configuration from the environment, typed and validated at start-up.
//!
//! | Variable | Required | Meaning |
//! |---|---|---|
//! | `THUIS_DATABASE_URL` | yes | API pool, logs in as `thuis_app` |
//! | `THUIS_DATABASE_URL_FILE` | instead of the above | absolute path of a file holding it (a Docker secret; the deployment uses this) |
//! | `THUIS_MIGRATION_DATABASE_URL` | for `migrate` | logs in as `thuis_owner` (or a member/superuser); unset = `serve` does not migrate |
//! | `THUIS_MIGRATION_DATABASE_URL_FILE` | instead of the above | absolute path of a file holding it |
//! | `THUIS_DB_MAX_CONNECTIONS` | no (10) | pool size, 1-100 |
//! | `THUIS_PUBLIC_ORIGIN` | for `serve` | `https://thuis.wystudio.be`: links, cookies, CSRF |
//! | `THUIS_BIND` | no (`127.0.0.1:8080`) | listen address; `0.0.0.0:8080` in the container |
//! | `THUIS_FILES_DIR` | for `serve` | absolute path of the content-addressed file store |
//! | `THUIS_MASTER_KEY_FILE` | no | absolute path of the 32-byte key that encrypts secrets at rest |
//! | `THUIS_LOG` | no (`info,sqlx::postgres::notice=warn`) | tracing filter (`info,thuis_api=debug`) |
//! | `THUIS_LOG_FORMAT` | no (`json`) | `json` or `pretty` |
//!
//! Each section loads on its own so `thuis migrate` does not need the HTTP
//! settings. The database section ([`DbConfig`]) is deliberately not part of
//! [`Config`]: `Config` is what the API state and start hooks see, and
//! database URLs (passwords, the owner's above all) stay in the binary.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use url::Url;

/// A configuration problem, naming the variable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// A required variable is not set (or empty).
    #[error("{0} is not set")]
    Missing(&'static str),
    /// A variable is set but unusable.
    #[error("{var} is invalid: {reason}")]
    Invalid {
        /// The variable.
        var: &'static str,
        /// What is wrong with it.
        reason: String,
    },
}

/// Where values come from: the process environment, or a map in tests.
pub trait Source {
    /// The value of `name`, if set and not empty.
    fn get(&self, name: &str) -> Option<String>;
}

/// The process environment.
#[derive(Debug, Clone, Copy, Default)]
pub struct Env;

impl Source for Env {
    fn get(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.trim().is_empty())
    }
}

impl<F> Source for F
where
    F: Fn(&str) -> Option<String>,
{
    fn get(&self, name: &str) -> Option<String> {
        self(name).filter(|v| !v.trim().is_empty())
    }
}

/// A string whose `Debug` hides the password of a URL.
#[derive(Clone, PartialEq, Eq)]
pub struct DatabaseUrl(String);

impl DatabaseUrl {
    fn parse(var: &'static str, raw: &str) -> Result<Self, ConfigError> {
        let url = Url::parse(raw).map_err(|e| ConfigError::Invalid {
            var,
            reason: e.to_string(),
        })?;
        if !matches!(url.scheme(), "postgres" | "postgresql") {
            return Err(ConfigError::Invalid {
                var,
                reason: "must start with postgres://".into(),
            });
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err(ConfigError::Invalid {
                var,
                reason: "has no host".into(),
            });
        }
        Ok(Self(raw.to_owned()))
    }

    /// The full URL, password included. Only for opening connections.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for DatabaseUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match Url::parse(&self.0) {
            Ok(mut url) => {
                if url.password().is_some() {
                    // Infallible for a URL that already has a host.
                    let _ = url.set_password(Some("***"));
                }
                write!(f, "{:?}", url.as_str())
            }
            Err(_) => f.write_str("\"<invalid url>\""),
        }
    }
}

/// Database settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbConfig {
    /// The API pool (`thuis_app`).
    pub url: DatabaseUrl,
    /// The migration connection (`thuis_owner`), if configured.
    pub migration_url: Option<DatabaseUrl>,
    /// Pool size.
    pub max_connections: u32,
}

impl DbConfig {
    /// Loads `THUIS_DATABASE_URL`, `THUIS_MIGRATION_DATABASE_URL` (each
    /// also as a `..._FILE`), `THUIS_DB_MAX_CONNECTIONS`.
    pub fn load(src: &dyn Source) -> Result<Self, ConfigError> {
        let url = database_url(src, "THUIS_DATABASE_URL", "THUIS_DATABASE_URL_FILE")?
            .ok_or(ConfigError::Missing("THUIS_DATABASE_URL"))?;
        let migration_url = database_url(
            src,
            "THUIS_MIGRATION_DATABASE_URL",
            "THUIS_MIGRATION_DATABASE_URL_FILE",
        )?;
        let max_connections = match src.get("THUIS_DB_MAX_CONNECTIONS") {
            None => 10,
            Some(raw) => {
                let n: u32 = raw.trim().parse().map_err(|_| ConfigError::Invalid {
                    var: "THUIS_DB_MAX_CONNECTIONS",
                    reason: format!("{raw:?} is not a number"),
                })?;
                if !(1..=100).contains(&n) {
                    return Err(ConfigError::Invalid {
                        var: "THUIS_DB_MAX_CONNECTIONS",
                        reason: "must be between 1 and 100".into(),
                    });
                }
                n
            }
        };
        Ok(Self {
            url,
            migration_url,
            max_connections,
        })
    }
}

/// HTTP settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpConfig {
    /// Scheme + host (+ port), no trailing slash: `https://thuis.wystudio.be`.
    pub public_origin: Url,
    /// Listen address.
    pub bind: SocketAddr,
}

impl HttpConfig {
    /// Loads `THUIS_PUBLIC_ORIGIN`, `THUIS_BIND`.
    pub fn load(src: &dyn Source) -> Result<Self, ConfigError> {
        const VAR: &str = "THUIS_PUBLIC_ORIGIN";
        let raw = required(src, VAR)?;
        let public_origin = Url::parse(raw.trim()).map_err(|e| ConfigError::Invalid {
            var: VAR,
            reason: e.to_string(),
        })?;
        if !matches!(public_origin.scheme(), "http" | "https") {
            return Err(ConfigError::Invalid {
                var: VAR,
                reason: "must be http:// or https://".into(),
            });
        }
        if public_origin.host_str().is_none()
            || public_origin.path() != "/"
            || public_origin.query().is_some()
            || public_origin.fragment().is_some()
            || !public_origin.username().is_empty()
        {
            return Err(ConfigError::Invalid {
                var: VAR,
                reason: "must be an origin only, like https://thuis.wystudio.be".into(),
            });
        }

        let bind = match src.get("THUIS_BIND") {
            None => SocketAddr::from(([127, 0, 0, 1], 8080)),
            Some(raw) => raw.trim().parse().map_err(|_| ConfigError::Invalid {
                var: "THUIS_BIND",
                reason: format!("{raw:?} is not an address like 0.0.0.0:8080"),
            })?,
        };
        Ok(Self {
            public_origin,
            bind,
        })
    }

    /// The public origin without the trailing slash, for building links.
    pub fn origin(&self) -> String {
        self.public_origin.as_str().trim_end_matches('/').to_owned()
    }
}

/// File storage and secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageConfig {
    /// Root of the content-addressed file store.
    pub files_dir: PathBuf,
    /// Key file for secrets at rest (XChaCha20-Poly1305); read when needed.
    pub master_key_file: Option<PathBuf>,
}

impl StorageConfig {
    /// Loads `THUIS_FILES_DIR`, `THUIS_MASTER_KEY_FILE`.
    pub fn load(src: &dyn Source) -> Result<Self, ConfigError> {
        let files_dir = absolute_path("THUIS_FILES_DIR", &required(src, "THUIS_FILES_DIR")?)?;
        let master_key_file = src
            .get("THUIS_MASTER_KEY_FILE")
            .map(|raw| absolute_path("THUIS_MASTER_KEY_FILE", &raw))
            .transpose()?;
        Ok(Self {
            files_dir,
            master_key_file,
        })
    }
}

/// Log output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// One JSON object per line (production, TrueNAS app logs).
    Json,
    /// Human-readable (development).
    Pretty,
}

/// `THUIS_LOG` when unset: info, without Postgres NOTICEs ("already exists,
/// skipping") that sqlx logs at info.
pub const DEFAULT_LOG_FILTER: &str = "info,sqlx::postgres::notice=warn";

/// Logging settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogConfig {
    /// `tracing_subscriber::EnvFilter` directives.
    pub filter: String,
    /// Output format.
    pub format: LogFormat,
}

impl LogConfig {
    /// Loads `THUIS_LOG`, `THUIS_LOG_FORMAT`.
    pub fn load(src: &dyn Source) -> Result<Self, ConfigError> {
        let filter = src
            .get("THUIS_LOG")
            .unwrap_or_else(|| DEFAULT_LOG_FILTER.to_owned());
        let format = match src.get("THUIS_LOG_FORMAT").as_deref().map(str::trim) {
            None | Some("json") => LogFormat::Json,
            Some("pretty") => LogFormat::Pretty,
            Some(other) => {
                return Err(ConfigError::Invalid {
                    var: "THUIS_LOG_FORMAT",
                    reason: format!("{other:?} is not json or pretty"),
                });
            }
        };
        Ok(Self { filter, format })
    }
}

/// Everything `thuis serve` needs besides the database URLs ([`DbConfig`],
/// loaded separately and never stored in the API state).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// HTTP.
    pub http: HttpConfig,
    /// Files and secrets.
    pub storage: StorageConfig,
    /// Logging.
    pub log: LogConfig,
}

impl Config {
    /// Loads every section from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load(&Env)
    }

    /// Loads every section from `src`.
    pub fn load(src: &dyn Source) -> Result<Self, ConfigError> {
        Ok(Self {
            http: HttpConfig::load(src)?,
            storage: StorageConfig::load(src)?,
            log: LogConfig::load(src)?,
        })
    }
}

/// A database URL from `var`, or read from the file `file_var` names. The
/// file is how the deployment passes it: a URL holds a password, and
/// environment variables show in `docker inspect` and `/proc/<pid>/environ`.
/// Setting both is refused (which one wins would be a guess).
fn database_url(
    src: &dyn Source,
    var: &'static str,
    file_var: &'static str,
) -> Result<Option<DatabaseUrl>, ConfigError> {
    match (src.get(var), src.get(file_var)) {
        (Some(_), Some(_)) => Err(ConfigError::Invalid {
            var: file_var,
            reason: format!("set {var} or {file_var}, not both"),
        }),
        (Some(raw), None) => DatabaseUrl::parse(var, &raw).map(Some),
        (None, Some(path)) => {
            let path = absolute_path(file_var, &path)?;
            let raw = std::fs::read_to_string(&path).map_err(|e| ConfigError::Invalid {
                var: file_var,
                reason: format!("cannot read {}: {e}", path.display()),
            })?;
            let raw = raw.trim();
            if raw.is_empty() {
                return Err(ConfigError::Invalid {
                    var: file_var,
                    reason: format!("{} is empty", path.display()),
                });
            }
            DatabaseUrl::parse(file_var, raw).map(Some)
        }
        (None, None) => Ok(None),
    }
}

fn required(src: &dyn Source, var: &'static str) -> Result<String, ConfigError> {
    src.get(var).ok_or(ConfigError::Missing(var))
}

fn absolute_path(var: &'static str, raw: &str) -> Result<PathBuf, ConfigError> {
    let path = PathBuf::from(raw.trim());
    if !path.is_absolute() {
        return Err(ConfigError::Invalid {
            var,
            reason: "must be an absolute path".into(),
        });
    }
    Ok(path)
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

    const BASE: &[(&str, &str)] = &[
        (
            "THUIS_DATABASE_URL",
            "postgres://thuis_app:secret@db:5432/thuis",
        ),
        ("THUIS_PUBLIC_ORIGIN", "https://thuis.wystudio.be"),
        ("THUIS_FILES_DIR", "/data/files"),
    ];

    #[test]
    fn loads_defaults() {
        let config = Config::load(&src(BASE)).unwrap();
        let db = DbConfig::load(&src(BASE)).unwrap();
        assert_eq!(config.http.bind.to_string(), "127.0.0.1:8080");
        assert_eq!(config.http.origin(), "https://thuis.wystudio.be");
        assert_eq!(db.max_connections, 10);
        assert_eq!(db.migration_url, None);
        assert_eq!(config.log.format, LogFormat::Json);
        assert_eq!(config.storage.master_key_file, None);
    }

    #[test]
    fn names_the_missing_variable() {
        let err = DbConfig::load(&src(&BASE[1..])).unwrap_err();
        assert_eq!(err, ConfigError::Missing("THUIS_DATABASE_URL"));
        let err = Config::load(&src(&BASE[..1])).unwrap_err();
        assert_eq!(err, ConfigError::Missing("THUIS_PUBLIC_ORIGIN"));
    }

    #[test]
    fn rejects_bad_values() {
        let with = |k: &'static str, v: &'static str| {
            let mut pairs = BASE.to_vec();
            pairs.push((k, v));
            Config::load(&src(&pairs)).and(DbConfig::load(&src(&pairs)))
        };
        assert!(with("THUIS_PUBLIC_ORIGIN", "https://thuis.wystudio.be/app").is_err());
        assert!(with("THUIS_PUBLIC_ORIGIN", "ftp://thuis").is_err());
        assert!(with("THUIS_BIND", "8080").is_err());
        assert!(with("THUIS_FILES_DIR", "relative/files").is_err());
        assert!(with("THUIS_DB_MAX_CONNECTIONS", "0").is_err());
        assert!(with("THUIS_LOG_FORMAT", "xml").is_err());
        assert!(with("THUIS_MIGRATION_DATABASE_URL", "mysql://x@y/z").is_err());
    }

    #[test]
    fn database_urls_can_come_from_secret_files() {
        let dir = std::env::temp_dir().join(format!("thuis-config-{}", crate::ids::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = dir.join("thuis_database_url");
        let owner = dir.join("thuis_migration_database_url");
        std::fs::write(&app, "postgres://thuis_app:s3cret@thuis-db:5432/thuis\n").unwrap();
        std::fs::write(&owner, "postgres://thuis_owner:0wner@thuis-db:5432/thuis\n").unwrap();
        let (app_s, owner_s) = (app.display().to_string(), owner.display().to_string());
        let files = [
            ("THUIS_DATABASE_URL_FILE", app_s.as_str()),
            ("THUIS_MIGRATION_DATABASE_URL_FILE", owner_s.as_str()),
        ];
        let db = DbConfig::load(&src(&files)).unwrap();
        assert_eq!(
            db.url.expose(),
            "postgres://thuis_app:s3cret@thuis-db:5432/thuis"
        );
        assert_eq!(
            db.migration_url.unwrap().expose(),
            "postgres://thuis_owner:0wner@thuis-db:5432/thuis"
        );

        // Both ways at once, a missing or empty file, a relative path: no.
        let mut both = BASE.to_vec();
        both.push(files[0]);
        let err = DbConfig::load(&src(&both)).unwrap_err();
        assert!(err.to_string().contains("not both"), "{err}");
        let missing = dir.join("nothing").display().to_string();
        assert!(DbConfig::load(&src(&[("THUIS_DATABASE_URL_FILE", missing.as_str())])).is_err());
        let empty = dir.join("empty");
        std::fs::write(&empty, "\n").unwrap();
        let empty = empty.display().to_string();
        let err = DbConfig::load(&src(&[("THUIS_DATABASE_URL_FILE", empty.as_str())])).unwrap_err();
        assert!(err.to_string().contains("is empty"), "{err}");
        assert!(DbConfig::load(&src(&[("THUIS_DATABASE_URL_FILE", "secrets/url")])).is_err());
        // A bad URL in the file is reported without echoing it.
        std::fs::write(&app, "mysql://root:pw@db/x").unwrap();
        let err = DbConfig::load(&src(&files[..1])).unwrap_err();
        assert!(!err.to_string().contains("pw"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn debug_hides_database_passwords() {
        let config = DbConfig::load(&src(BASE)).unwrap();
        let debug = format!("{config:?}");
        assert!(!debug.contains("secret"), "{debug}");
        assert!(debug.contains("***"), "{debug}");
    }
}
