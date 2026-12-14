//! The agent's two files: `print-agent.toml` (where the server is, which
//! CUPS queue to print to) and `print-agent.token` (its credential, readable
//! by its owner only).

use std::fmt;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::AgentError;

/// The config file's name in the config directory.
pub const CONFIG_FILE: &str = "print-agent.toml";
/// The token file's name in the config directory.
pub const TOKEN_FILE: &str = "print-agent.token";
/// The printer name used when the config has none.
pub const DEFAULT_PRINTER_NAME: &str = "Label printer";
/// The CUPS queue suggested by `setup`.
pub const DEFAULT_QUEUE: &str = "ZTC-GK420d";

/// `~/.config/thuis` (or `$XDG_CONFIG_HOME/thuis`).
pub fn config_dir() -> Result<PathBuf, AgentError> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        && dir.is_absolute()
    {
        return Ok(dir.join("thuis"));
    }
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) if home.is_absolute() => Ok(home.join(".config").join("thuis")),
        _ => Err(AgentError::Config(
            "cannot find the config directory: HOME is not set (use --config)".to_owned(),
        )),
    }
}

/// `print-agent.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The Thuis server, `https://...` (plain `http://` only to this
    /// computer, for development).
    pub server_url: String,
    /// The CUPS queue of the label printer (`lpstat -e` lists them).
    pub queue: String,
    /// The printer's name in the app; one agent per name.
    #[serde(default = "default_printer_name")]
    pub printer_name: String,
    /// The printer model (`gk420d`).
    #[serde(default = "default_model")]
    pub model: String,
    /// The program that prints (`lp`).
    #[serde(default = "default_lp", skip_serializing_if = "is_default_lp")]
    pub lp_command: PathBuf,
    /// The program that reports the queue state (`lpstat`).
    #[serde(default = "default_lpstat", skip_serializing_if = "is_default_lpstat")]
    pub lpstat_command: PathBuf,
}

fn default_printer_name() -> String {
    DEFAULT_PRINTER_NAME.to_owned()
}

fn default_model() -> String {
    "gk420d".to_owned()
}

fn default_lp() -> PathBuf {
    PathBuf::from("lp")
}

fn default_lpstat() -> PathBuf {
    PathBuf::from("lpstat")
}

#[allow(clippy::ptr_arg)] // serde's skip_serializing_if passes &PathBuf
fn is_default_lp(path: &PathBuf) -> bool {
    *path == default_lp()
}

#[allow(clippy::ptr_arg)]
fn is_default_lpstat(path: &PathBuf) -> bool {
    *path == default_lpstat()
}

impl Config {
    /// A config with the default printer name, model and CUPS programs.
    pub fn new(server_url: &str, queue: &str) -> Self {
        Self {
            server_url: server_url.to_owned(),
            queue: queue.to_owned(),
            printer_name: default_printer_name(),
            model: default_model(),
            lp_command: default_lp(),
            lpstat_command: default_lpstat(),
        }
    }

    /// Reads and checks `path`.
    pub fn load(path: &Path) -> Result<Self, AgentError> {
        let text = fs::read_to_string(path).map_err(|e| {
            AgentError::Config(format!(
                "cannot read {}: {e} (run `thuis-print-agent setup` first)",
                path.display()
            ))
        })?;
        let config: Self = toml::from_str(&text)
            .map_err(|e| AgentError::Config(format!("{}: {e}", path.display())))?;
        config.check()?;
        Ok(config)
    }

    /// Checks every field; the message says what to fix.
    pub fn check(&self) -> Result<(), AgentError> {
        server_url(&self.server_url).map_err(AgentError::Config)?;
        check_queue(&self.queue).map_err(AgentError::Config)?;
        check_printer_name(&self.printer_name).map_err(AgentError::Config)?;
        let model_ok = self.model.len() <= 40
            && self
                .model
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && self
                .model
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if !model_ok {
            return Err(AgentError::Config(
                "model must be lower-case letters, digits, _ and - (gk420d)".to_owned(),
            ));
        }
        if self.lp_command.as_os_str().is_empty() || self.lpstat_command.as_os_str().is_empty() {
            return Err(AgentError::Config(
                "lp_command and lpstat_command cannot be empty".to_owned(),
            ));
        }
        Ok(())
    }

    /// The server's base URL without a trailing slash.
    pub fn base_url(&self) -> String {
        self.server_url.trim_end_matches('/').to_owned()
    }

    /// Writes the config (mode 0600, directory 0700).
    pub fn save(&self, path: &Path) -> Result<(), AgentError> {
        self.check()?;
        let body = toml::to_string(self)
            .map_err(|e| AgentError::Config(format!("cannot write the config: {e}")))?;
        let text = format!(
            "# The Thuis print agent. `thuis-print-agent setup` wrote this file.\n\
             # The agent's token is in {TOKEN_FILE} next to it (mode 0600).\n{body}"
        );
        write_private(path, text.as_bytes())
    }
}

/// Checks a server URL: `https://host[:port][/prefix]`, or `http://` to
/// this computer only. Returns it parsed.
pub fn server_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw.trim())
        .map_err(|e| format!("server_url {raw:?} is not a web address: {e}"))?;
    let loopback = match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        _ => {
            return Err(format!(
                "server_url must start with https:// (got {raw:?}); plain http is for this computer only"
            ));
        }
    }
    if url.host().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err("server_url needs a host and no user name or password".to_owned());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("server_url cannot have ?query or #fragment".to_owned());
    }
    Ok(url)
}

/// A CUPS queue name as the server accepts it, never starting with `-` (it
/// is passed to `lp -d` and `lpstat -p`).
pub fn check_queue(queue: &str) -> Result<(), String> {
    let ok = (1..=127).contains(&queue.len())
        && !queue.starts_with('-')
        && queue
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'@' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "queue {queue:?} is not a CUPS queue name (letters, digits, _ . @ -; see `lpstat -e`)"
        ))
    }
}

/// A printer name: 1 to 60 characters, no control characters.
pub fn check_printer_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        Err("the printer name must be 1 to 60 characters on one line".to_owned())
    } else {
        Ok(())
    }
}

/// The agent's bearer token. Never printed: `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    /// Checks a pasted token: one line of visible ASCII.
    pub fn parse(raw: &str) -> Result<Self, AgentError> {
        let token = raw.trim();
        let ok = (16..=512).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic());
        if ok {
            Ok(Self(token.to_owned()))
        } else {
            Err(AgentError::Config(
                "that is not an agent token (make one with `thuis admin agent-token --name <name> --scope printing.agent`)"
                    .to_owned(),
            ))
        }
    }

    /// Reads the token file, refusing it unless only its owner can read it.
    pub fn load(path: &Path) -> Result<Self, AgentError> {
        let meta = fs::metadata(path).map_err(|e| {
            AgentError::Config(format!(
                "cannot read {}: {e} (run `thuis-print-agent setup` first)",
                path.display()
            ))
        })?;
        if !meta.is_file() {
            return Err(AgentError::Config(format!(
                "{} is not a file",
                path.display()
            )));
        }
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(AgentError::Config(format!(
                "{} can be read by others (mode {mode:o}); run `chmod 600 {}` and start again",
                path.display(),
                path.display()
            )));
        }
        let text = fs::read_to_string(path)
            .map_err(|e| AgentError::Config(format!("cannot read {}: {e}", path.display())))?;
        Self::parse(&text)
    }

    /// Writes the token file (mode 0600, directory 0700).
    pub fn save(&self, path: &Path) -> Result<(), AgentError> {
        write_private(path, format!("{}\n", self.0).as_bytes())
    }

    pub(crate) fn secret(&self) -> &str {
        &self.0
    }
}

/// Writes `bytes` to `path` readable by the owner only, replacing it.
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), AgentError> {
    let fail =
        |e: std::io::Error| AgentError::Config(format!("cannot write {}: {e}", path.display()));
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(fail)?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(fail)?;
    // An existing file keeps its mode on open; tighten it.
    file.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(fail)?;
    file.write_all(bytes).map_err(fail)?;
    file.sync_all().map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("thuis-print-agent-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn server_urls_must_be_https_except_on_this_computer() {
        assert!(server_url("https://thuis.example.org").is_ok());
        assert!(server_url("https://thuis.example.org:8443/prefix/").is_ok());
        assert!(server_url("http://127.0.0.1:18100").is_ok());
        assert!(server_url("http://localhost:3000").is_ok());
        assert!(server_url("http://[::1]:3000").is_ok());
        assert!(server_url("http://thuis.example.org").is_err());
        assert!(server_url("http://192.168.1.10").is_err());
        assert!(server_url("ftp://thuis.example.org").is_err());
        assert!(server_url("https://user:pw@thuis.example.org").is_err());
        assert!(server_url("https://thuis.example.org/?x=1").is_err());
        assert!(server_url("thuis.example.org").is_err());
    }

    #[test]
    fn queues_are_plain_names() {
        assert!(check_queue("ZTC-GK420d").is_ok());
        assert!(check_queue("zebra@host.local").is_ok());
        for bad in ["", "-d", "two words", "a;b", "a/b", "ä"] {
            assert!(check_queue(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_config_round_trips_with_defaults() {
        let dir = scratch();
        let path = dir.join("sub").join(CONFIG_FILE);
        let config = Config::new("https://thuis.example.org", "ZTC-GK420d");
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), config);
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("lp_command"), "{text}");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        fs::write(
            &path,
            "server_url = \"https://x.example\"\nqueue = \"q\"\nbogus = 1\n",
        )
        .unwrap();
        assert!(matches!(Config::load(&path), Err(AgentError::Config(_))));
        fs::write(&path, "server_url = \"http://x.example\"\nqueue = \"q\"\n").unwrap();
        assert!(matches!(Config::load(&path), Err(AgentError::Config(_))));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_token_file_must_be_private() {
        let dir = scratch();
        let path = dir.join(TOKEN_FILE);
        let token = Token::parse("thuis_agent_0123456789abcdef").unwrap();
        token.save(&path).unwrap();
        assert_eq!(Token::load(&path).unwrap(), token);
        assert_eq!(format!("{token:?}"), "Token(..)");

        for mode in [0o644, 0o640, 0o604, 0o660] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            let err = Token::load(&path).unwrap_err();
            assert!(err.to_string().contains("chmod 600"), "{err}");
        }
        // Saving again tightens a loose file.
        token.save(&path).unwrap();
        assert!(Token::load(&path).is_ok());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(Token::load(&path).is_ok());

        assert!(Token::parse("short").is_err());
        assert!(Token::parse("has a space inside it, really").is_err());
        assert!(Token::load(&dir.join("missing")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
