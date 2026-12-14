//! The Anthropic Messages API: one photo and the prompts in, the model's
//! structured answer out.
//!
//! `POST {base}/v1/messages` with `x-api-key`, `anthropic-version:
//! 2026-10-21` and a JSON body: the system prompt, `max_tokens` 4096,
//! `output_config` (effort `low`, a JSON-schema output format), and one user
//! turn holding the image (base64) and the question. No sampling parameters
//! and no `thinking` field (the model's adaptive default).
//!
//! * `stop_reason: "refusal"`, or an answer that is not the schema's JSON:
//!   nothing to suggest (the person fills the item in by hand).
//! * 529 and 5xx are retried once after a pause, if the time allows.
//! * The key goes only into the (sensitive) header; errors carry the status,
//!   the API's error type and request id, never its message or our input.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::Instant;
use url::Url;

use crate::config::{ApiKey, RecognizeConfig};
use crate::image::MediaType;
use crate::prompt::{self, Extraction, Language};

/// The API version this client speaks.
pub const API_VERSION: &str = "2026-10-21";
/// Room for the answer, adaptive thinking included: running out leaves
/// nothing to parse.
pub const MAX_TOKENS: u32 = 4096;
/// Naming one object gains little from deliberation.
pub const EFFORT: &str = "low";
/// `Retry-After` given to the app when the API is busy and did not say.
const DEFAULT_BUSY_SECONDS: u64 = 60;
/// Most seconds of `Retry-After` passed on.
const MAX_BUSY_SECONDS: u64 = 60;
/// 529: the API is overloaded.
const OVERLOADED: u16 = 529;

/// What the model made of the photo.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// The schema's JSON, still to be cleaned up
    /// ([`Extraction::into_suggestion`]).
    Extracted(Extraction),
    /// The model declined, or answered something unreadable.
    Unrecognized(Unrecognized),
}

/// Why there is no suggestion (logged, never shown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unrecognized {
    /// `identified: false`, or no name.
    NotIdentified,
    /// `stop_reason: "refusal"`.
    Refused,
    /// No text block, or text that is not the schema's JSON (also when the
    /// answer ran out of tokens).
    Unreadable,
}

impl Unrecognized {
    /// For logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotIdentified => "not_identified",
            Self::Refused => "refused",
            Self::Unreadable => "unreadable",
        }
    }
}

/// Token counts, for the logs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Usage {
    /// Input tokens billed.
    #[serde(default)]
    pub input_tokens: u64,
    /// Output tokens billed (thinking included).
    #[serde(default)]
    pub output_tokens: u64,
}

/// A finished call.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// The answer.
    pub answer: Answer,
    /// Tokens used.
    pub usage: Usage,
    /// Requests made (1, or 2 after a retry).
    pub attempts: u32,
}

/// Why the call gave no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// 429 or 529: wait this many seconds (1 to 60).
    #[error("the API is busy (status {status})")]
    Busy {
        /// The API's status.
        status: u16,
        /// Seconds to wait.
        retry_after: u64,
        /// The API's request id, if it sent one.
        request_id: Option<String>,
    },
    /// Any other status: a bad key (401/403), a request it refused, its own
    /// failure (5xx).
    #[error("the API answered {status} ({error_type})")]
    Failed {
        /// The API's status.
        status: u16,
        /// `error.type` from its body (`authentication_error`), or `unknown`.
        error_type: String,
        /// The API's request id, if it sent one.
        request_id: Option<String>,
    },
    /// No answer: the connection failed or the reply was cut off.
    #[error("could not reach the API: {0}")]
    Network(String),
    /// The whole call took longer than allowed.
    #[error("the API took too long")]
    Timeout,
}

/// The client: one per module, shared by every request.
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    key: ApiKey,
    model: String,
    messages_url: Url,
    call_timeout: Duration,
    retry_delay: Duration,
}

impl Client {
    /// A client for `config`; `None` when recognition is off (no key).
    pub fn new(config: &RecognizeConfig) -> Result<Option<Self>, reqwest::Error> {
        let Some(key) = config.api_key.clone() else {
            return Ok(None);
        };
        let http = reqwest::Client::builder()
            .connect_timeout(config.tuning.connect_timeout)
            // A backstop only: every call runs under `call_timeout` as a
            // whole, retry included (`recognize`).
            .timeout(config.tuning.call_timeout + Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("thuis/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Some(Self {
            http,
            key,
            model: config.model.clone(),
            messages_url: messages_url(&config.base_url),
            call_timeout: config.tuning.call_timeout,
            retry_delay: config.tuning.retry_delay,
        }))
    }

    /// The model asked.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Asks the model about `image`. Runs at most `call_timeout`, retrying
    /// once after a 529 or 5xx when there is time left.
    pub async fn recognize(
        &self,
        image: &[u8],
        media_type: MediaType,
        name_hint: Option<&str>,
        language: Language,
    ) -> Result<Reply, CallError> {
        let body = request_body(&self.model, image, media_type, name_hint, language)
            .map_err(|e| CallError::Network(format!("could not build the request: {e}")))?;
        let deadline = Instant::now() + self.call_timeout;
        let call = async {
            let mut attempts = 0;
            loop {
                attempts += 1;
                match self.send(&body).await {
                    Ok((answer, usage)) => {
                        return Ok(Reply {
                            answer,
                            usage,
                            attempts,
                        });
                    }
                    Err(err) if attempts == 1 && retryable(&err) => {
                        let left = deadline.saturating_duration_since(Instant::now());
                        if left <= self.retry_delay {
                            return Err(err);
                        }
                        tracing::info!(error = %err, "recognition: retrying once");
                        tokio::time::sleep(self.retry_delay).await;
                    }
                    Err(err) => return Err(err),
                }
            }
        };
        tokio::time::timeout_at(deadline, call)
            .await
            .unwrap_or(Err(CallError::Timeout))
    }

    async fn send(&self, body: &[u8]) -> Result<(Answer, Usage), CallError> {
        let mut key = HeaderValue::from_str(self.key.expose())
            .map_err(|_| CallError::Network("the API key is not a valid header value".into()))?;
        key.set_sensitive(true);
        let response = self
            .http
            .post(self.messages_url.clone())
            .header("x-api-key", key)
            .header("anthropic-version", API_VERSION)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_vec())
            .send()
            .await
            .map_err(|e| network(&e))?;
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.bytes().await.map_err(|e| network(&e))?;
        if status.is_success() {
            Ok(read_answer(&bytes))
        } else {
            Err(api_error(status, &headers, &bytes))
        }
    }
}

/// `<base>/v1/messages`, keeping a base path (a proxy) if there is one.
fn messages_url(base: &Url) -> Url {
    let mut url = base.clone();
    let path = format!("{}/v1/messages", base.path().trim_end_matches('/'));
    url.set_path(&path);
    url
}

/// A transport error in a few words, without the body or the URL.
fn network(err: &reqwest::Error) -> CallError {
    if err.is_timeout() {
        return CallError::Timeout;
    }
    let kind = if err.is_connect() {
        "could not connect"
    } else if err.is_body() || err.is_decode() {
        "the reply was cut off"
    } else {
        "the request failed"
    };
    CallError::Network(kind.to_owned())
}

fn retryable(err: &CallError) -> bool {
    match err {
        CallError::Busy { status, .. } => *status == OVERLOADED,
        CallError::Failed { status, .. } => *status >= 500,
        CallError::Network(_) | CallError::Timeout => false,
    }
}

#[derive(Serialize)]
struct MessagesRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    system: &'static str,
    output_config: OutputConfig,
    messages: [UserMessage<'a>; 1],
}

#[derive(Serialize)]
struct OutputConfig {
    effort: &'static str,
    format: OutputFormat,
}

#[derive(Serialize)]
struct OutputFormat {
    #[serde(rename = "type")]
    kind: &'static str,
    schema: Value,
}

#[derive(Serialize)]
struct UserMessage<'a> {
    role: &'static str,
    content: [Block<'a>; 2],
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block<'a> {
    Image { source: ImageSource<'a> },
    Text { text: String },
}

#[derive(Serialize)]
struct ImageSource<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    media_type: &'static str,
    data: &'a str,
}

/// The JSON body (built once, sent again on a retry).
pub(crate) fn request_body(
    model: &str,
    image: &[u8],
    media_type: MediaType,
    name_hint: Option<&str>,
    language: Language,
) -> Result<Vec<u8>, serde_json::Error> {
    let data = STANDARD.encode(image);
    serde_json::to_vec(&MessagesRequest {
        model,
        max_tokens: MAX_TOKENS,
        system: prompt::SYSTEM_PROMPT,
        output_config: OutputConfig {
            effort: EFFORT,
            format: OutputFormat {
                kind: "json_schema",
                schema: prompt::output_schema(),
            },
        },
        messages: [UserMessage {
            role: "user",
            content: [
                Block::Image {
                    source: ImageSource {
                        kind: "base64",
                        media_type: media_type.as_str(),
                        data: &data,
                    },
                },
                Block::Text {
                    text: prompt::user_prompt(name_hint, language),
                },
            ],
        }],
    })
}

#[derive(Deserialize)]
struct MessagesResponse {
    #[serde(default)]
    content: Vec<ContentBlock>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Usage,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum ContentBlock {
    #[serde(rename = "text")]
    Text { text: String },
    /// `thinking` and anything newer.
    #[serde(other)]
    Other,
}

/// Reads a 200 reply. Hint handling happens in the caller
/// ([`Extraction::into_suggestion`]); this only finds the extraction.
fn read_answer(bytes: &[u8]) -> (Answer, Usage) {
    let Ok(reply) = serde_json::from_slice::<MessagesResponse>(bytes) else {
        tracing::warn!("recognition: the API's reply is not a message");
        return (
            Answer::Unrecognized(Unrecognized::Unreadable),
            Usage::default(),
        );
    };
    let usage = reply.usage;
    if reply.stop_reason.as_deref() == Some("refusal") {
        return (Answer::Unrecognized(Unrecognized::Refused), usage);
    }
    let text = reply.content.into_iter().find_map(|block| match block {
        ContentBlock::Text { text } => Some(text),
        ContentBlock::Other => None,
    });
    let extraction = text.and_then(|t| serde_json::from_str::<Extraction>(&t).ok());
    match extraction {
        Some(extraction) => (Answer::Extracted(extraction), usage),
        None => {
            tracing::warn!(
                stop_reason = reply.stop_reason.as_deref().unwrap_or("none"),
                "recognition: the answer is not the expected JSON"
            );
            (Answer::Unrecognized(Unrecognized::Unreadable), usage)
        }
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: Option<ErrorDetail>,
    #[serde(default)]
    request_id: Option<String>,
}

#[derive(Deserialize)]
struct ErrorDetail {
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

/// A non-2xx reply as a [`CallError`]. The error message is not kept: only
/// the status, `error.type` and the request id.
fn api_error(status: StatusCode, headers: &HeaderMap, bytes: &[u8]) -> CallError {
    let body: Option<ErrorBody> = serde_json::from_slice(bytes).ok();
    let request_id = headers
        .get("request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| body.as_ref().and_then(|b| b.request_id.clone()))
        .map(|id| {
            id.chars()
                .filter(char::is_ascii_graphic)
                .take(100)
                .collect()
        });
    let status = status.as_u16();
    if status == 429 || status == OVERLOADED {
        return CallError::Busy {
            status,
            retry_after: retry_after(headers),
            request_id,
        };
    }
    let error_type = body
        .and_then(|b| b.error)
        .and_then(|e| e.kind)
        .filter(|k| k.len() <= 64 && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or_else(|| "unknown".to_owned());
    CallError::Failed {
        status,
        error_type,
        request_id,
    }
}

/// `Retry-After` in seconds (a number, possibly with a fraction), 1 to 60;
/// 60 when absent or unreadable.
fn retry_after(headers: &HeaderMap) -> u64 {
    headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map_or(DEFAULT_BUSY_SECONDS, |s| {
            // Bounded to 0..=60 first, so the cast cannot truncate.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let whole = s.min(MAX_BUSY_SECONDS as f64).ceil() as u64;
            whole
        })
        .clamp(1, MAX_BUSY_SECONDS)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_request_is_the_contracts() {
        let body = request_body(
            "claude-haiku-5-5",
            b"\xFF\xD8\xFFabc",
            MediaType::Jpeg,
            None,
            Language::En,
        )
        .unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["model"], "claude-haiku-5-5");
        assert_eq!(v["max_tokens"], 4096);
        assert_eq!(v["system"], prompt::SYSTEM_PROMPT);
        assert_eq!(v["output_config"]["effort"], "low");
        assert_eq!(v["output_config"]["format"]["type"], "json_schema");
        assert_eq!(
            v["output_config"]["format"]["schema"],
            prompt::output_schema()
        );
        let content = &v["messages"][0]["content"];
        assert_eq!(v["messages"][0]["role"], "user");
        assert_eq!(
            content[0],
            json!({"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "/9j/YWJj"}})
        );
        assert_eq!(
            content[1],
            json!({"type": "text", "text": prompt::USER_PROMPT})
        );
        // Nothing the 2026-10-21 version or the model refuses.
        for absent in [
            "temperature",
            "top_p",
            "top_k",
            "thinking",
            "stream",
            "fallbacks",
        ] {
            assert!(v.get(absent).is_none(), "{absent}");
        }
        let hinted =
            request_body("m", b"GIF89a", MediaType::Gif, Some("Drill"), Language::En).unwrap();
        let v: Value = serde_json::from_slice(&hinted).unwrap();
        assert_eq!(
            v["messages"][0]["content"][1]["text"],
            prompt::user_prompt(Some("Drill"), Language::En)
        );
        assert_eq!(
            v["messages"][0]["content"][0]["source"]["media_type"],
            "image/gif"
        );
    }

    #[test]
    fn dutch_asks_for_dutch_words() {
        let body = request_body("m", b"GIF89a", MediaType::Gif, None, Language::Nl).unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        let text = v["messages"][0]["content"][1]["text"].as_str().unwrap();
        assert!(text.starts_with(prompt::USER_PROMPT), "{text}");
        assert!(text.ends_with(prompt::DUTCH), "{text}");
        // The system prompt stays word for word.
        assert_eq!(v["system"], prompt::SYSTEM_PROMPT);
        let hinted = prompt::user_prompt(Some("Boormachine"), Language::Nl);
        assert!(hinted.contains("\"Boormachine\""));
        assert!(hinted.ends_with(prompt::DUTCH));
        assert_eq!(Language::from_locale("nl"), Language::Nl);
        assert_eq!(Language::from_locale("nl-BE"), Language::Nl);
        assert_eq!(Language::from_locale("en"), Language::En);
        assert_eq!(Language::from_locale("fr"), Language::En);
    }

    #[test]
    fn messages_url_keeps_a_base_path() {
        let url = |base: &str| messages_url(&Url::parse(base).unwrap()).to_string();
        assert_eq!(
            url("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(url("http://127.0.0.1:9/"), "http://127.0.0.1:9/v1/messages");
        assert_eq!(
            url("https://proxy.example/anthropic/"),
            "https://proxy.example/anthropic/v1/messages"
        );
    }

    fn reply(v: &Value) -> Answer {
        read_answer(&serde_json::to_vec(v).unwrap()).0
    }

    #[test]
    fn reads_the_first_text_block_after_thinking() {
        let v = json!({
            "content": [
                {"type": "thinking", "thinking": "", "signature": "x"},
                {"type": "text", "text": "{\"identified\":true,\"name\":\"Mug\",\"category\":\"Kitchenware\",\"tags\":[\"cup\"],\"confidence\":0.9}"}
            ],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 1200, "output_tokens": 80}
        });
        let (answer, usage) = read_answer(&serde_json::to_vec(&v).unwrap());
        let Answer::Extracted(e) = answer else {
            panic!("{answer:?}")
        };
        assert_eq!(e.name.as_deref(), Some("Mug"));
        assert_eq!(
            usage,
            Usage {
                input_tokens: 1200,
                output_tokens: 80
            }
        );
    }

    #[test]
    fn refusals_and_garbage_are_unrecognized() {
        assert_eq!(
            reply(
                &json!({"content": [], "stop_reason": "refusal", "stop_details": {"type": "refusal", "category": "cyber"}})
            ),
            Answer::Unrecognized(Unrecognized::Refused)
        );
        assert_eq!(
            reply(
                &json!({"content": [{"type": "text", "text": "a mug"}], "stop_reason": "end_turn"})
            ),
            Answer::Unrecognized(Unrecognized::Unreadable)
        );
        assert_eq!(
            reply(
                &json!({"content": [{"type": "thinking", "thinking": ""}], "stop_reason": "max_tokens"})
            ),
            Answer::Unrecognized(Unrecognized::Unreadable)
        );
        assert_eq!(
            read_answer(b"<html>").0,
            Answer::Unrecognized(Unrecognized::Unreadable)
        );
    }

    #[test]
    fn classifies_api_errors() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.insert(*k, HeaderValue::from_static(v));
            }
            h
        };
        let body = br#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"},"request_id":"req_1"}"#;
        assert_eq!(
            api_error(StatusCode::from_u16(529).unwrap(), &headers(&[]), body),
            CallError::Busy {
                status: 529,
                retry_after: 60,
                request_id: Some("req_1".into())
            }
        );
        assert_eq!(
            api_error(
                StatusCode::TOO_MANY_REQUESTS,
                &headers(&[("retry-after", "12"), ("request-id", "req_h")]),
                b"{}"
            ),
            CallError::Busy {
                status: 429,
                retry_after: 12,
                request_id: Some("req_h".into())
            }
        );
        let body = br#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        assert_eq!(
            api_error(StatusCode::UNAUTHORIZED, &headers(&[]), body),
            CallError::Failed {
                status: 401,
                error_type: "authentication_error".into(),
                request_id: None
            }
        );
        assert!(retryable(&api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &headers(&[]),
            b""
        )));
        assert!(retryable(&api_error(
            StatusCode::from_u16(529).unwrap(),
            &headers(&[]),
            b""
        )));
        assert!(!retryable(&api_error(
            StatusCode::TOO_MANY_REQUESTS,
            &headers(&[]),
            b""
        )));
        assert!(!retryable(&api_error(
            StatusCode::BAD_REQUEST,
            &headers(&[]),
            b""
        )));
    }

    #[test]
    fn retry_after_is_one_to_sixty_seconds() {
        let with = |v: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(RETRY_AFTER, HeaderValue::from_static(v));
            retry_after(&h)
        };
        assert_eq!(retry_after(&HeaderMap::new()), 60);
        assert_eq!(with("5"), 5);
        assert_eq!(with("0.2"), 1);
        assert_eq!(with("0"), 1);
        assert_eq!(with("3600"), 60);
        assert_eq!(with("Wed, 21 Oct 2026 07:28:00 GMT"), 60);
        assert_eq!(with("-4"), 60);
    }
}
