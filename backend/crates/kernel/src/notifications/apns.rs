//! Apple push (APNs): token-based provider authentication (an ES256 JWT
//! signed with the `.p8` key, reused for 50 minutes) over HTTP/2.
//!
//! | Variable | Meaning |
//! |---|---|
//! | `THUIS_APNS_KEY_FILE` | absolute path of the `.p8` key from the Apple developer account |
//! | `THUIS_APNS_KEY_ID` | its 10-character key id |
//! | `THUIS_APNS_TEAM_ID` | the 10-character team id |
//! | `THUIS_APNS_TOPIC` | the app's bundle id (`apns-topic`) |
//!
//! All four or none: without them push is off (one warning at start-up) and
//! notifications are only shown in the app. The key never appears in logs.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::DecodePrivateKey;
use serde_json::{Value, json};

use crate::config::{ConfigError, Source};
use crate::error::{Error, Result};

/// Apple's payload limit for alerts.
pub const MAX_PAYLOAD_BYTES: usize = 4096;
/// The provider token is reused this long (Apple accepts 20-60 minutes).
const TOKEN_LIFETIME: Duration = Duration::from_secs(50 * 60);
/// Apple refuses a new provider token more often than this
/// (`TooManyProviderTokenUpdates`).
const TOKEN_MIN_AGE: Duration = Duration::from_secs(20 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// APNs settings.
#[derive(Clone, PartialEq, Eq)]
pub struct ApnsConfig {
    /// The `.p8` key file.
    pub key_file: PathBuf,
    /// Key id (10 characters).
    pub key_id: String,
    /// Team id (10 characters).
    pub team_id: String,
    /// The app's bundle id.
    pub topic: String,
}

impl fmt::Debug for ApnsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApnsConfig")
            .field("key_id", &self.key_id)
            .field("team_id", &self.team_id)
            .field("topic", &self.topic)
            .finish_non_exhaustive()
    }
}

impl ApnsConfig {
    /// `THUIS_APNS_KEY_FILE`, `THUIS_APNS_KEY_ID`, `THUIS_APNS_TEAM_ID`,
    /// `THUIS_APNS_TOPIC`: all four, or none (`Ok(None)`: push is off).
    pub fn load(src: &dyn Source) -> Result<Option<Self>, ConfigError> {
        const VARS: [&str; 4] = [
            "THUIS_APNS_KEY_FILE",
            "THUIS_APNS_KEY_ID",
            "THUIS_APNS_TEAM_ID",
            "THUIS_APNS_TOPIC",
        ];
        let values: Vec<Option<String>> = VARS.iter().map(|v| src.get(v)).collect();
        if values.iter().all(Option::is_none) {
            return Ok(None);
        }
        let mut found = Vec::with_capacity(4);
        for (var, value) in VARS.iter().zip(values) {
            found.push(
                value
                    .map(|v| v.trim().to_owned())
                    .ok_or(ConfigError::Missing(var))?,
            );
        }
        let [key_file, key_id, team_id, topic] = <[String; 4]>::try_from(found)
            .map_err(|_| ConfigError::Missing("THUIS_APNS_KEY_FILE"))?;
        let key_file = PathBuf::from(key_file);
        if !key_file.is_absolute() {
            return Err(ConfigError::Invalid {
                var: "THUIS_APNS_KEY_FILE",
                reason: "must be an absolute path".into(),
            });
        }
        for (var, value) in [
            ("THUIS_APNS_KEY_ID", &key_id),
            ("THUIS_APNS_TEAM_ID", &team_id),
        ] {
            if value.len() != 10 || !value.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(ConfigError::Invalid {
                    var,
                    reason: "must be 10 letters and digits".into(),
                });
            }
        }
        if topic.is_empty()
            || !topic
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        {
            return Err(ConfigError::Invalid {
                var: "THUIS_APNS_TOPIC",
                reason: "must be the app's bundle id".into(),
            });
        }
        Ok(Some(Self {
            key_file,
            key_id,
            team_id,
            topic,
        }))
    }
}

/// Which APNs a device token belongs to (debug builds use the sandbox): the
/// identity area's type, stored with the token on the session.
pub use crate::identity::session::ApnsEnvironment;

/// The APNs host for `environment`.
fn apns_host(environment: ApnsEnvironment) -> &'static str {
    match environment {
        ApnsEnvironment::Production => "api.push.apple.com",
        ApnsEnvironment::Sandbox => "api.sandbox.push.apple.com",
    }
}

/// One push to one device.
#[derive(Clone, PartialEq)]
pub struct Push {
    /// The device token (hex).
    pub device_token: String,
    /// Production or sandbox.
    pub environment: ApnsEnvironment,
    /// Replaces an earlier push with the same id on the device (the
    /// notification id, so a retried push is shown once).
    pub collapse_id: String,
    /// Apple stops trying after this (Unix seconds).
    pub expiration: i64,
    /// The JSON payload ([`build_payload`]).
    pub payload: Value,
}

impl fmt::Debug for Push {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shown: String = self.device_token.chars().take(6).collect();
        f.debug_struct("Push")
            .field("device_token", &format_args!("{shown}…"))
            .field("environment", &self.environment)
            .field("collapse_id", &self.collapse_id)
            .finish_non_exhaustive()
    }
}

/// What Apple said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushOutcome {
    /// Accepted.
    Sent,
    /// The token is no longer valid (410): forget it.
    Unregistered,
    /// Refused for good (bad token, payload too large): do not retry.
    Rejected(String),
    /// Try again later (throttled, Apple unavailable, network).
    Retry(String),
}

/// A boxed send future.
pub type PushFuture<'a> = Pin<Box<dyn Future<Output = PushOutcome> + Send + 'a>>;

/// Sends pushes: [`ApnsClient`], or [`FakePushSender`] in tests.
pub trait PushSender: Send + Sync + 'static {
    /// Sends one push.
    fn send<'a>(&'a self, push: &'a Push) -> PushFuture<'a>;
}

/// What a push says ([`build_payload`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PushContent<'a> {
    /// The notification id.
    pub id: uuid::Uuid,
    /// Its kind (the app's string key).
    pub kind: &'a str,
    /// English fallback title.
    pub title: &'a str,
    /// English fallback text.
    pub body: &'a str,
    /// Arguments for the localised strings.
    pub loc_args: &'a [String],
    /// Data for the app.
    pub data: &'a Value,
    /// The space it is about.
    pub space_id: Option<uuid::Uuid>,
    /// The app icon's badge (unread count).
    pub badge: Option<i64>,
}

/// The alert payload: localisable (`title-loc-key` `"<kind>.title"`,
/// `loc-key` `"<kind>.body"`, both with `loc_args`) with English fallback
/// text, the unread count as badge, and the app's data under `"thuis"`.
/// Never larger than [`MAX_PAYLOAD_BYTES`]: data is dropped, then the text
/// shortened.
pub fn build_payload(content: &PushContent<'_>) -> Value {
    let PushContent {
        id,
        kind,
        title,
        body,
        loc_args,
        data,
        space_id,
        badge,
    } = *content;
    let make = |body: &str, data: &Value| {
        let mut alert = json!({
            "title": title,
            "title-loc-key": format!("{kind}.title"),
            "title-loc-args": loc_args,
        });
        if !body.is_empty() {
            alert["body"] = json!(body);
            alert["loc-key"] = json!(format!("{kind}.body"));
            alert["loc-args"] = json!(loc_args);
        }
        let mut aps = json!({
            "alert": alert,
            "sound": "default",
            "thread-id": kind,
        });
        if let Some(badge) = badge {
            aps["badge"] = json!(badge);
        }
        json!({
            "aps": aps,
            "thuis": { "id": id, "kind": kind, "space_id": space_id, "data": data },
        })
    };
    let fits = |v: &Value| v.to_string().len() <= MAX_PAYLOAD_BYTES;
    let full = make(body, data);
    if fits(&full) {
        return full;
    }
    let empty = json!({});
    for max in [1000, 300, 100, 0] {
        let short: String = body.chars().take(max).collect();
        let smaller = make(&short, &empty);
        if fits(&smaller) {
            return smaller;
        }
    }
    make("", &empty)
}

/// Apple's answer as an outcome (status code and `{"reason": ...}` body).
pub fn classify(status: u16, body: &[u8]) -> PushOutcome {
    let reason = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.get("reason").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| format!("HTTP {status}"));
    match status {
        200 => PushOutcome::Sent,
        410 => PushOutcome::Unregistered,
        // Our provider token or key: a configuration problem, or a token that
        // needs refreshing; nothing wrong with the notification.
        403 | 429 | 500..=599 => PushOutcome::Retry(reason),
        400..=499 => PushOutcome::Rejected(reason),
        _ => PushOutcome::Retry(reason),
    }
}

type HttpClient = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// Which provider token [`ApnsClient::token_at`] should hand out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// The cached one while it is younger than [`TOKEN_LIFETIME`].
    Current,
    /// A new one, if the cached one is at least [`TOKEN_MIN_AGE`] old.
    Fresh,
}

/// The real APNs client.
pub struct ApnsClient {
    http: HttpClient,
    key: SigningKey,
    key_id: String,
    team_id: String,
    topic: String,
    token: Mutex<Option<(String, Instant)>>,
}

impl fmt::Debug for ApnsClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApnsClient")
            .field("key_id", &self.key_id)
            .field("team_id", &self.team_id)
            .field("topic", &self.topic)
            .finish_non_exhaustive()
    }
}

impl ApnsClient {
    /// Loads the key named in `config`.
    pub fn new(config: &ApnsConfig) -> Result<Self> {
        let pem = std::fs::read_to_string(&config.key_file).map_err(|e| {
            Error::invalid(format!(
                "THUIS_APNS_KEY_FILE cannot be read ({}): {e}",
                config.key_file.display()
            ))
        })?;
        Self::from_pem(&pem, &config.key_id, &config.team_id, &config.topic)
    }

    /// From the `.p8` contents.
    pub fn from_pem(pem: &str, key_id: &str, team_id: &str, topic: &str) -> Result<Self> {
        let key = SigningKey::from_pkcs8_pem(pem).map_err(|_| {
            Error::invalid("THUIS_APNS_KEY_FILE is not an Apple .p8 (PKCS#8 P-256) key")
        })?;
        // ring keeps the build free of C toolchains; one outbound connection
        // to Apple does not need post-quantum key exchange.
        #[allow(deprecated, reason = "rustls 0.23.48 nudges towards aws-lc-rs")]
        let provider = rustls::crypto::ring::default_provider();
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(provider)
            .map_err(|e| Error::internal(format!("TLS set-up: {e}")))?
            .https_only()
            .enable_http2()
            .build();
        let http = Client::builder(TokioExecutor::new())
            .http2_only(true)
            .build(https);
        Ok(Self {
            http,
            key,
            key_id: key_id.to_owned(),
            team_id: team_id.to_owned(),
            topic: topic.to_owned(),
            token: Mutex::new(None),
        })
    }

    /// The provider token for `issued_at` (Unix seconds).
    pub fn provider_token(&self, issued_at: i64) -> String {
        sign_jwt(&self.key, &self.key_id, &self.team_id, issued_at)
    }

    /// The cached provider token, or a new one once it is
    /// [`TOKEN_LIFETIME`] old.
    fn current_token(&self) -> String {
        match self.token_at(Instant::now(), Want::Current) {
            Some(token) => token,
            // Unreachable: a current token is always handed out.
            None => self.provider_token(chrono::Utc::now().timestamp()),
        }
    }

    /// A new token in place of one Apple called expired, unless the cached
    /// one is younger than [`TOKEN_MIN_AGE`] (then `None`: Apple would
    /// refuse the change, and the push is retried later anyway).
    fn refreshed_token(&self) -> Option<String> {
        self.token_at(Instant::now(), Want::Fresh)
    }

    fn token_at(&self, now: Instant, want: Want) -> Option<String> {
        let mut cached = self.token.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((token, made)) = cached.as_ref() {
            let age = now.saturating_duration_since(*made);
            match want {
                Want::Current if age < TOKEN_LIFETIME => return Some(token.clone()),
                Want::Fresh if age < TOKEN_MIN_AGE => return None,
                Want::Current | Want::Fresh => {}
            }
        }
        let token = self.provider_token(chrono::Utc::now().timestamp());
        *cached = Some((token.clone(), now));
        Some(token)
    }

    async fn post(&self, push: &Push, token: &str) -> PushOutcome {
        let body = match serde_json::to_vec(&push.payload) {
            Ok(body) => body,
            Err(e) => return PushOutcome::Rejected(format!("payload: {e}")),
        };
        let request = http::Request::post(format!(
            "https://{}/3/device/{}",
            apns_host(push.environment),
            push.device_token
        ))
        .header("authorization", format!("bearer {token}"))
        .header("apns-topic", &self.topic)
        .header("apns-push-type", "alert")
        .header("apns-priority", "10")
        .header("apns-expiration", push.expiration.to_string())
        .header("apns-collapse-id", &push.collapse_id)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body)));
        let request = match request {
            Ok(request) => request,
            Err(e) => return PushOutcome::Rejected(format!("request: {e}")),
        };
        let response = match tokio::time::timeout(REQUEST_TIMEOUT, self.http.request(request)).await
        {
            Err(_) => return PushOutcome::Retry("timed out".into()),
            Ok(Err(e)) => return PushOutcome::Retry(format!("connection: {e}")),
            Ok(Ok(response)) => response,
        };
        let status = response.status().as_u16();
        let body = response
            .into_body()
            .collect()
            .await
            .map(http_body_util::Collected::to_bytes)
            .unwrap_or_default();
        classify(status, &body)
    }
}

impl PushSender for ApnsClient {
    fn send<'a>(&'a self, push: &'a Push) -> PushFuture<'a> {
        Box::pin(async move {
            let outcome = self.post(push, &self.current_token()).await;
            match &outcome {
                // Apple says our token is too old (or our clock is off):
                // once more with a new one, if Apple allows a new one yet.
                PushOutcome::Retry(reason) if reason == "ExpiredProviderToken" => {
                    match self.refreshed_token() {
                        Some(token) => self.post(push, &token).await,
                        None => outcome,
                    }
                }
                // The key id, team id or key is wrong: a new token signed
                // with the same settings changes nothing (and signing one per
                // push would end in TooManyProviderTokenUpdates). The push is
                // retried later; fix THUIS_APNS_* and restart.
                PushOutcome::Retry(reason) if reason == "InvalidProviderToken" => {
                    tracing::error!(
                        key_id = %self.key_id,
                        team_id = %self.team_id,
                        "Apple refused the APNs provider token: check THUIS_APNS_KEY_ID, \
                         THUIS_APNS_TEAM_ID and the key file"
                    );
                    outcome
                }
                _ => outcome,
            }
        })
    }
}

/// `header.claims.signature`, ES256 (JOSE: raw r||s, base64url).
fn sign_jwt(key: &SigningKey, key_id: &str, team_id: &str, issued_at: i64) -> String {
    let header = URL_SAFE_NO_PAD.encode(json!({ "alg": "ES256", "kid": key_id }).to_string());
    let claims = URL_SAFE_NO_PAD.encode(json!({ "iss": team_id, "iat": issued_at }).to_string());
    let input = format!("{header}.{claims}");
    let signature: Signature = key.sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
}

/// A push sender for tests: records pushes, answers [`PushOutcome::Sent`]
/// unless told otherwise per device token.
#[derive(Debug, Default)]
pub struct FakePushSender {
    sent: Mutex<Vec<Push>>,
    answers: Mutex<HashMap<String, PushOutcome>>,
}

impl FakePushSender {
    /// Sends everything.
    pub fn new() -> Self {
        Self::default()
    }

    /// Answers `outcome` for `device_token` from now on.
    pub fn answer(&self, device_token: &str, outcome: PushOutcome) {
        self.answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(device_token.to_owned(), outcome);
    }

    /// Every push it was given.
    pub fn sent(&self) -> Vec<Push> {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl PushSender for FakePushSender {
    fn send<'a>(&'a self, push: &'a Push) -> PushFuture<'a> {
        self.sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(push.clone());
        let outcome = self
            .answers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&push.device_token)
            .cloned()
            .unwrap_or(PushOutcome::Sent);
        Box::pin(async move { outcome })
    }
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::Verifier;

    use super::*;

    /// A throwaway P-256 key as PKCS#8 PEM (the format of Apple's .p8).
    fn test_key() -> String {
        use p256::pkcs8::{EncodePrivateKey, LineEnding};
        SigningKey::from_slice(&[7u8; 32])
            .unwrap()
            .to_pkcs8_pem(LineEnding::LF)
            .unwrap()
            .to_string()
    }

    #[test]
    fn the_provider_token_is_an_es256_jwt() {
        let client =
            ApnsClient::from_pem(&test_key(), "ABC123DEFG", "TEAM123456", "be.test").unwrap();
        let token = client.provider_token(1_765_000_000);
        let parts: Vec<&str> = token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header, json!({ "alg": "ES256", "kid": "ABC123DEFG" }));
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims, json!({ "iss": "TEAM123456", "iat": 1_765_000_000 }));
        let signature = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        assert_eq!(signature.len(), 64, "JOSE signatures are raw r||s");
        let signature = Signature::from_slice(&signature).unwrap();
        let verifying = VerifyingKey::from(&client.key);
        verifying
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .unwrap();
        // Cached between calls.
        assert_eq!(client.current_token(), client.current_token());
        assert!(format!("{client:?}").contains("ABC123DEFG"));
        assert!(!format!("{client:?}").contains("PRIVATE"));
    }

    #[test]
    fn a_new_token_at_most_every_twenty_minutes() {
        let client =
            ApnsClient::from_pem(&test_key(), "ABC123DEFG", "TEAM123456", "be.test").unwrap();
        let t0 = Instant::now();
        let first = client.token_at(t0, Want::Current).unwrap();
        // Reused while young.
        let later = t0 + Duration::from_secs(10 * 60);
        assert_eq!(client.token_at(later, Want::Current).unwrap(), first);
        // Apple says "expired" ten minutes in: too soon for a new one.
        assert_eq!(client.token_at(later, Want::Fresh), None);
        assert_eq!(client.token.lock().unwrap().as_ref().unwrap().0, first);
        // Twenty minutes in, a refresh is allowed and replaces it.
        let allowed = t0 + TOKEN_MIN_AGE;
        assert!(client.token_at(allowed, Want::Fresh).is_some());
        assert_eq!(client.token.lock().unwrap().as_ref().unwrap().1, allowed);
        // An old token is replaced by the normal path.
        let old = allowed + TOKEN_LIFETIME;
        assert!(client.token_at(old, Want::Current).is_some());
        assert_eq!(client.token.lock().unwrap().as_ref().unwrap().1, old);
    }

    #[test]
    fn a_bad_key_is_refused() {
        assert!(ApnsClient::from_pem("not a key", "ABC123DEFG", "TEAM123456", "be.test").is_err());
    }

    #[test]
    fn apple_answers_are_classified() {
        assert_eq!(classify(200, b""), PushOutcome::Sent);
        assert_eq!(
            classify(410, br#"{"reason":"Unregistered","timestamp":1}"#),
            PushOutcome::Unregistered
        );
        assert_eq!(
            classify(400, br#"{"reason":"BadDeviceToken"}"#),
            PushOutcome::Rejected("BadDeviceToken".into())
        );
        assert_eq!(
            classify(413, br#"{"reason":"PayloadTooLarge"}"#),
            PushOutcome::Rejected("PayloadTooLarge".into())
        );
        assert_eq!(
            classify(403, br#"{"reason":"ExpiredProviderToken"}"#),
            PushOutcome::Retry("ExpiredProviderToken".into())
        );
        assert_eq!(
            classify(429, br#"{"reason":"TooManyRequests"}"#),
            PushOutcome::Retry("TooManyRequests".into())
        );
        assert_eq!(classify(503, b""), PushOutcome::Retry("HTTP 503".into()));
    }

    #[test]
    fn payloads_are_localisable_and_small() {
        let id = uuid::Uuid::now_v7();
        let args = vec!["Lamp".to_owned(), "Coolblue".to_owned()];
        let data = json!({ "case_id": "c1" });
        let p = build_payload(&PushContent {
            id,
            kind: "returns.drop_off_due",
            title: "Drop off by tomorrow",
            body: "Lamp goes back to Coolblue",
            loc_args: &args,
            data: &data,
            space_id: None,
            badge: Some(3),
        });
        assert_eq!(
            p["aps"]["alert"]["title-loc-key"],
            "returns.drop_off_due.title"
        );
        assert_eq!(p["aps"]["alert"]["loc-key"], "returns.drop_off_due.body");
        assert_eq!(p["aps"]["alert"]["loc-args"], json!(["Lamp", "Coolblue"]));
        assert_eq!(p["aps"]["alert"]["title"], "Drop off by tomorrow");
        assert_eq!(p["aps"]["alert"]["body"], "Lamp goes back to Coolblue");
        assert_eq!(p["aps"]["badge"], 3);
        assert_eq!(p["thuis"]["data"]["case_id"], "c1");
        assert_eq!(p["thuis"]["id"], json!(id));

        let huge = "x".repeat(10_000);
        let data = json!({ "big": huge });
        let p = build_payload(&PushContent {
            id,
            kind: "a.b",
            title: "T",
            body: &huge,
            loc_args: &[],
            data: &data,
            space_id: None,
            badge: None,
        });
        assert!(p.to_string().len() <= MAX_PAYLOAD_BYTES);
        assert_eq!(p["thuis"]["data"], json!({}));
    }

    #[test]
    fn config_is_all_or_nothing() {
        let none = |_: &str| None::<String>;
        assert_eq!(ApnsConfig::load(&none).unwrap(), None);
        let partial = |name: &str| (name == "THUIS_APNS_KEY_ID").then(|| "ABC123DEFG".to_owned());
        assert_eq!(
            ApnsConfig::load(&partial).unwrap_err(),
            ConfigError::Missing("THUIS_APNS_KEY_FILE")
        );
        let all = |name: &str| {
            Some(
                match name {
                    "THUIS_APNS_KEY_FILE" => "/run/secrets/apns.p8",
                    "THUIS_APNS_KEY_ID" => "ABC123DEFG",
                    "THUIS_APNS_TEAM_ID" => "TEAM123456",
                    "THUIS_APNS_TOPIC" => "be.wystudio.thuis",
                    _ => return None,
                }
                .to_owned(),
            )
        };
        let config = ApnsConfig::load(&all).unwrap().unwrap();
        assert_eq!(config.topic, "be.wystudio.thuis");
        let relative = |name: &str| match name {
            "THUIS_APNS_KEY_FILE" => Some("apns.p8".to_owned()),
            other => all(other),
        };
        assert!(ApnsConfig::load(&relative).is_err());
    }
}
