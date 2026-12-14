//! The Thuis server's printing agent API (`/api/v1/printing/agent/...`).

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::AgentError;
use crate::config::{Config, Token, server_url};
use crate::cups::QueueState;

/// Ordinary requests give up after this long.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The stream sends a keep-alive every 20 seconds; silence this long means
/// the connection is dead.
const STREAM_SILENCE: Duration = Duration::from_secs(60);

/// `POST /printing/agent/heartbeat`.
#[derive(Debug, Clone, Serialize)]
pub struct Heartbeat {
    /// This agent's printer.
    pub printer: Registration,
    /// What `lpstat` says.
    pub queue_state: QueueState,
    /// `lpstat`'s line, for the console.
    pub detail: Option<String>,
}

/// The printer the agent serves.
#[derive(Debug, Clone, Serialize)]
pub struct Registration {
    /// Its name in the app.
    pub name: String,
    /// The CUPS queue.
    pub queue: String,
    /// The model.
    pub model: String,
}

/// The heartbeat's answer.
#[derive(Debug, Clone, Deserialize)]
pub struct HeartbeatReply {
    /// The printer's id on the server.
    pub printer_id: Uuid,
    /// The server's clock.
    pub server_time: DateTime<Utc>,
}

/// A `job` event on the stream (no label: claim it to get one).
#[derive(Debug, Clone, Deserialize)]
pub struct OfferedJob {
    /// Job id.
    pub id: Uuid,
    /// When it may no longer be printed (server clock).
    pub expires_at: DateTime<Utc>,
}

/// A job this agent claimed.
#[derive(Debug, Clone, Deserialize)]
pub struct ClaimedJob {
    /// Job id.
    pub id: Uuid,
    /// Copies (already in the label as `^PQ`).
    pub copies: i64,
    /// When it may no longer be printed (server clock).
    pub expires_at: DateTime<Utc>,
    /// The server's clock at the claim.
    pub server_time: DateTime<Utc>,
    /// The label.
    pub zpl: String,
}

/// How a claim went.
#[derive(Debug)]
pub enum Claim {
    /// Ours to print, received at that instant.
    Mine(Box<ClaimedJob>, Instant),
    /// Not ours (expired, cancelled, taken, another agent's printer): do not
    /// print. The server's reason.
    Refused(String),
}

/// `POST /printing/agent/jobs/{id}/result`.
#[derive(Debug, Clone, Serialize)]
struct JobResult<'a> {
    status: &'static str,
    error: Option<&'a str>,
}

/// Talks to the server as the agent.
#[derive(Debug, Clone)]
pub struct Server {
    http: Client,
    base: String,
    token: Token,
}

impl Server {
    /// A client for the configured server: rustls, HTTPS only unless the
    /// server is on this computer.
    pub fn new(config: &Config, token: Token) -> Result<Self, AgentError> {
        let url = server_url(&config.server_url).map_err(AgentError::Config)?;
        let http = Client::builder()
            .user_agent(concat!("thuis-print-agent/", env!("CARGO_PKG_VERSION")))
            .https_only(url.scheme() == "https")
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(STREAM_SILENCE)
            .build()
            .map_err(|e| AgentError::Config(format!("cannot set up HTTPS: {e}")))?;
        Ok(Self {
            http,
            base: format!("{}/api/v1/printing/agent", config.base_url()),
            token,
        })
    }

    /// Registers the printer and reports the queue.
    pub async fn heartbeat(&self, beat: &Heartbeat) -> Result<HeartbeatReply, AgentError> {
        let response = self
            .http
            .post(format!("{}/heartbeat", self.base))
            .bearer_auth(self.token.secret())
            .timeout(REQUEST_TIMEOUT)
            .json(beat)
            .send()
            .await?;
        let response = refuse_credentials(response).await?;
        Ok(expect_ok(response).await?.json().await?)
    }

    /// Opens the job stream.
    pub async fn stream(&self) -> Result<Response, AgentError> {
        let response = self
            .http
            .get(format!("{}/stream", self.base))
            .bearer_auth(self.token.secret())
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .send()
            .await?;
        let response = refuse_credentials(response).await?;
        expect_ok(response).await
    }

    /// Claims a job before printing it.
    pub async fn claim(&self, id: Uuid) -> Result<Claim, AgentError> {
        let response = self
            .http
            .post(format!("{}/jobs/{id}/claim", self.base))
            .bearer_auth(self.token.secret())
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() && !from_thuis(&response) {
            return Err(proxy_error(&response));
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(AgentError::Unauthorized(problem_detail(response).await));
        }
        if matches!(
            status,
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::CONFLICT
        ) {
            return Ok(Claim::Refused(problem_detail(response).await));
        }
        let response = expect_ok(response).await?;
        let job: ClaimedJob = response.json().await?;
        Ok(Claim::Mine(Box::new(job), Instant::now()))
    }

    /// Reports a claimed job's outcome.
    pub async fn report(&self, id: Uuid, error: Option<&str>) -> Result<(), AgentError> {
        let result = JobResult {
            status: if error.is_none() { "printed" } else { "failed" },
            error,
        };
        let response = self
            .http
            .post(format!("{}/jobs/{id}/result", self.base))
            .bearer_auth(self.token.secret())
            .timeout(REQUEST_TIMEOUT)
            .json(&result)
            .send()
            .await?;
        let response = refuse_credentials(response).await?;
        expect_ok(response).await.map(drop)
    }
}

/// 401 and 403 from Thuis on the agent's own routes mean the token is wrong
/// (revoked, expired, a person's, or without `printing.agent`): stop and say
/// so. The same statuses from anything in front of Thuis (a Cloudflare rule
/// or challenge, a proxy) say nothing about the token: tried again later.
async fn refuse_credentials(response: Response) -> Result<Response, AgentError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    if !from_thuis(&response) {
        return Err(proxy_error(&response));
    }
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(AgentError::Unauthorized(problem_detail(response).await));
    }
    Ok(response)
}

/// Whether Thuis itself answered: its errors are always problem documents
/// (`application/problem+json`); Cloudflare's and proxies' are HTML or text.
fn from_thuis(response: &Response) -> bool {
    response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/problem+json"))
}

fn proxy_error(response: &Response) -> AgentError {
    let status = response.status();
    AgentError::Proxy {
        status: status.as_u16(),
        detail: status
            .canonical_reason()
            .unwrap_or("unexpected answer")
            .to_owned(),
    }
}

async fn expect_ok(response: Response) -> Result<Response, AgentError> {
    let status = response.status();
    if status.is_success() {
        Ok(response)
    } else {
        Err(AgentError::Server {
            status: status.as_u16(),
            detail: problem_detail(response).await,
        })
    }
}

/// The `detail` of a problem response, else the status text.
async fn problem_detail(response: Response) -> String {
    let status = response.status();
    let fallback = status
        .canonical_reason()
        .unwrap_or("unexpected answer")
        .to_owned();
    match response.json::<serde_json::Value>().await {
        Ok(body) => body
            .get("detail")
            .and_then(serde_json::Value::as_str)
            .map_or(fallback, str::to_owned),
        Err(_) => fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16, content_type: Option<&str>) -> Response {
        let mut builder = http::Response::builder().status(status);
        if let Some(kind) = content_type {
            builder = builder.header("content-type", kind);
        }
        Response::from(builder.body("{\"detail\":\"session revoked\"}").unwrap())
    }

    #[tokio::test]
    async fn only_thuis_itself_can_refuse_the_token() {
        // Thuis: a problem document. The token is wrong; stop.
        for status in [401, 403] {
            let refused = refuse_credentials(answer(
                status,
                Some("application/problem+json; charset=utf-8"),
            ))
            .await
            .unwrap_err();
            assert!(
                matches!(&refused, AgentError::Unauthorized(d) if d == "session revoked"),
                "{refused:?}"
            );
            assert_eq!(refused.exit_code(), 78);
        }
        // A Cloudflare block or challenge page: not about the token.
        for (status, kind) in [
            (403, Some("text/html; charset=UTF-8")),
            (401, None),
            (502, Some("text/html")),
        ] {
            let other = refuse_credentials(answer(status, kind)).await.unwrap_err();
            assert!(
                matches!(other, AgentError::Proxy { status: s, .. } if s == status),
                "{other:?}"
            );
            assert_eq!(other.exit_code(), 1);
        }
        // Other answers from Thuis go on to the caller.
        assert!(
            refuse_credentials(answer(409, Some("application/problem+json")))
                .await
                .is_ok()
        );
        assert!(
            refuse_credentials(answer(200, Some("application/json")))
                .await
                .is_ok()
        );
    }
}
