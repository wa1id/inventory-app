//! The Thuis print agent: runs on the computer the label printer (a Zebra
//! GK420d) is plugged into, takes the household's print jobs from the Thuis
//! server and prints them through CUPS.
//!
//! - `setup` asks for the server address, the printer and the agent token,
//!   and writes `~/.config/thuis/print-agent.toml` and
//!   `~/.config/thuis/print-agent.token` (mode 0600);
//! - `run` keeps a connection to the server: heartbeats every 20 seconds
//!   (with what `lpstat` says), the job stream, claim → `lp -d <queue> -o
//!   raw` → report;
//! - `test` prints a test label made on this computer, without the server.
//!
//! The token must be readable by its owner only, or the agent refuses to
//! start. HTTPS uses rustls (no OpenSSL). See `deploy/print-agent/`.

pub mod agent;
pub mod config;
pub mod cups;
pub mod label;
pub mod server;
pub mod setup;
pub mod sse;

pub use agent::run;
pub use config::{Config, Token};

/// Why the agent stopped or a command failed.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    /// The config or token file is missing or wrong.
    #[error("{0}")]
    Config(String),
    /// The server refused the token (revoked, expired, a person's token, or
    /// one without `printing.agent`).
    #[error(
        "the server refused the agent's token: {0}. Make a new one with `thuis admin agent-token --name print-agent --scope printing.agent` and run `thuis-print-agent setup`"
    )]
    Unauthorized(String),
    /// The server could not be reached.
    #[error("could not reach the server: {0}")]
    Http(#[from] reqwest::Error),
    /// The server answered with an error.
    #[error("the server answered {status}: {detail}")]
    Server {
        /// HTTP status.
        status: u16,
        /// The problem's detail.
        detail: String,
    },
    /// Something between the agent and Thuis answered instead of Thuis (a
    /// Cloudflare block or challenge, a proxy error page): not a verdict on
    /// the token or the job, so it is tried again later.
    #[error("something in front of the server answered {status} ({detail}); trying again later")]
    Proxy {
        /// HTTP status.
        status: u16,
        /// The status text.
        detail: String,
    },
    /// The job stream was not an event stream.
    #[error("bad job stream: {0}")]
    Stream(String),
    /// Printing failed (`test`).
    #[error("printing failed: {0}")]
    Print(String),
}

impl AgentError {
    /// The process exit code: 78 (`EX_CONFIG`) for problems a restart does
    /// not fix (the systemd unit does not restart on it), else 1.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Config(_) | Self::Unauthorized(_) => 78,
            _ => 1,
        }
    }
}

/// `thuis-print-agent test`: prints a test label made on this computer, or
/// returns it without printing when `dry_run`.
pub async fn print_test_label(config: &Config, dry_run: bool) -> Result<String, AgentError> {
    let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    let label = label::local_test_label(&chrono::Local::now(), host.trim());
    label::validate(&label).map_err(AgentError::Print)?;
    if !dry_run {
        cups::Cups::new(config)
            .print(&label, "thuis-test-label", None)
            .await
            .map_err(AgentError::Print)?;
    }
    Ok(label)
}
