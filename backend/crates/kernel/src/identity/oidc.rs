//! OIDC relying party for Pocket ID: authorization code flow with PKCE
//! (S256), `state` and `nonce`.
//!
//! * The discovery document is read from `THUIS_OIDC_INTERNAL_URL` (or the
//!   issuer) and cached for an hour. Its `issuer` must equal
//!   `THUIS_OIDC_ISSUER`.
//! * ID tokens are checked for signature (keys from `jwks_uri`), `iss`,
//!   `aud` (our client id; `azp` too when there are several audiences),
//!   `exp`/`nbf` (60 s leeway), an `iat` no older than 10 minutes, and the
//!   `nonce` of the sign-in that asked for them. Only asymmetric algorithms
//!   are accepted (RS*, PS*, ES256/384, EdDSA); `none` and HMAC never.
//! * The key set is cached for an hour. A token signed with a key id we do
//!   not know triggers a refetch (key rotation), at most once every 30
//!   seconds by the application clock, so garbage tokens cannot make us
//!   hammer Pocket ID.
//! * Token times are checked against real time (the `jsonwebtoken` crate),
//!   cache ages against [`Clock`](crate::Clock) so tests can move them.

use std::time::Duration as StdDuration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::jwk::{AlgorithmParameters, EllipticCurve, Jwk, PublicKeyUse};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use tokio::sync::RwLock;
use url::Url;

use super::token::{self, Secret, constant_time_eq};
use crate::clock::SharedClock;

/// Scopes asked for.
pub const SCOPES: &str = "openid profile email";
/// How long discovery and keys are cached.
const CACHE_TTL_MINUTES: i64 = 60;
/// Minimum time between two key-set fetches triggered by unknown key ids.
const MIN_REFETCH_SECONDS: i64 = 30;
/// Accepted clock skew, seconds.
const LEEWAY_SECONDS: u64 = 60;
/// An ID token older than this is refused.
const MAX_TOKEN_AGE_SECONDS: i64 = 600;

/// Signature algorithms Thuis accepts in ID tokens.
const ALLOWED: &[Algorithm] = &[
    Algorithm::RS256,
    Algorithm::RS384,
    Algorithm::RS512,
    Algorithm::PS256,
    Algorithm::PS384,
    Algorithm::PS512,
    Algorithm::ES256,
    Algorithm::ES384,
    Algorithm::EdDSA,
];

/// Why sign-in with the provider did not work. The message is for the log.
#[derive(Debug, thiserror::Error)]
pub enum OidcError {
    /// Pocket ID could not be reached or answered with an error page.
    #[error("identity provider unavailable: {0}")]
    Unavailable(String),
    /// The token endpoint refused the code (expired, used, PKCE mismatch).
    #[error("identity provider refused the code: {0}")]
    Rejected(String),
    /// The ID token did not pass validation.
    #[error("invalid ID token: {0}")]
    InvalidToken(String),
}

/// The parts of the discovery document Thuis uses.
#[derive(Debug, Clone, Deserialize)]
pub struct Discovery {
    /// Must equal the configured issuer.
    pub issuer: String,
    /// Where the browser goes to sign in.
    #[serde(deserialize_with = "url_field")]
    pub authorization_endpoint: Url,
    /// Where the server swaps the code (may be an internal URL).
    #[serde(deserialize_with = "url_field")]
    pub token_endpoint: Url,
    /// The signing keys.
    #[serde(deserialize_with = "url_field")]
    pub jwks_uri: Url,
}

fn url_field<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Url, D::Error> {
    let raw = String::deserialize(de)?;
    Url::parse(&raw).map_err(serde::de::Error::custom)
}

/// What Thuis reads from a validated ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// The subject: Pocket ID's user id.
    pub subject: String,
    /// `name`, if sent.
    pub name: Option<String>,
    /// `preferred_username`, if sent.
    pub preferred_username: Option<String>,
    /// `email`, if sent.
    pub email: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Claims {
    sub: String,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    azp: Option<String>,
    #[serde(default)]
    aud: Option<Audience>,
    iat: i64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

/// `aud` is a string or a list; jsonwebtoken checks it contains our client
/// id, this only tells whether there are several (then `azp` must be us).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Audience {
    One(#[allow(dead_code)] String),
    Many(Vec<String>),
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    id_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TokenError {
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawJwks {
    keys: Vec<serde_json::Value>,
}

#[derive(Debug, Default)]
struct Cache {
    discovery: Option<(Discovery, DateTime<Utc>)>,
    keys: Vec<Jwk>,
    keys_fetched_at: Option<DateTime<Utc>>,
}

/// The OIDC client, shared by all requests.
pub struct OidcClient {
    issuer: String,
    client_id: String,
    client_secret: Secret,
    discovery_url: Url,
    redirect_uri: String,
    http: reqwest::Client,
    clock: SharedClock,
    cache: RwLock<Cache>,
}

impl std::fmt::Debug for OidcClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcClient")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("redirect_uri", &self.redirect_uri)
            .finish_non_exhaustive()
    }
}

/// The HTTP client for Pocket ID: short timeouts, no redirects.
pub fn http_client() -> Result<reqwest::Client, OidcError> {
    reqwest::Client::builder()
        .connect_timeout(StdDuration::from_secs(5))
        .timeout(StdDuration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("thuis/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| OidcError::Unavailable(format!("HTTP client: {e}")))
}

impl OidcClient {
    /// A client for `issuer` that sends people back to `redirect_uri`
    /// (`<THUIS_PUBLIC_ORIGIN>/auth/callback`).
    pub fn new(
        issuer: &str,
        client_id: &str,
        client_secret: Secret,
        discovery_url: Url,
        redirect_uri: String,
        http: reqwest::Client,
        clock: SharedClock,
    ) -> Self {
        Self {
            issuer: issuer.trim_end_matches('/').to_owned(),
            client_id: client_id.to_owned(),
            client_secret,
            discovery_url,
            redirect_uri,
            http,
            clock,
            cache: RwLock::new(Cache::default()),
        }
    }

    /// The configured issuer (no trailing slash).
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// Our redirect URI.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// The discovery document (cached).
    pub async fn discovery(&self) -> Result<Discovery, OidcError> {
        let now = self.clock.now();
        if let Some((d, at)) = &self.cache.read().await.discovery
            && now - *at < Duration::minutes(CACHE_TTL_MINUTES)
        {
            return Ok(d.clone());
        }
        let d: Discovery = self.get_json(self.discovery_url.clone()).await?;
        if d.issuer.trim_end_matches('/') != self.issuer {
            return Err(OidcError::Unavailable(format!(
                "discovery issuer {:?} is not the configured issuer",
                d.issuer
            )));
        }
        if !secure_or_loopback(&d.authorization_endpoint) {
            return Err(OidcError::Unavailable(
                "authorization endpoint is not https".into(),
            ));
        }
        self.cache.write().await.discovery = Some((d.clone(), now));
        Ok(d)
    }

    /// The URL to send the browser to.
    pub async fn authorize_url(
        &self,
        state: &str,
        nonce: &str,
        code_challenge: &str,
    ) -> Result<Url, OidcError> {
        let mut url = self.discovery().await?.authorization_endpoint;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", &self.redirect_uri)
            .append_pair("scope", SCOPES)
            .append_pair("state", state)
            .append_pair("nonce", nonce)
            .append_pair("code_challenge", code_challenge)
            .append_pair("code_challenge_method", "S256");
        Ok(url)
    }

    /// Swaps an authorization code for an ID token and validates it against
    /// the nonce (stored as its SHA-256) of the sign-in that asked for it.
    pub async fn redeem(
        &self,
        code: &str,
        code_verifier: &str,
        nonce_hash: &[u8],
    ) -> Result<Identity, OidcError> {
        let id_token = self.exchange(code, code_verifier).await?;
        self.validate(&id_token, nonce_hash).await
    }

    async fn exchange(&self, code: &str, code_verifier: &str) -> Result<String, OidcError> {
        let discovery = self.discovery().await?;
        // client_secret_basic: both parts form-urlencoded, then base64.
        let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
        let basic = STANDARD.encode(format!(
            "{}:{}",
            enc(&self.client_id),
            enc(self.client_secret.expose())
        ));
        let response = self
            .http
            .post(discovery.token_endpoint)
            .header("Authorization", format!("Basic {basic}"))
            .header("Accept", "application/json")
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", &self.redirect_uri),
                ("code_verifier", code_verifier),
            ])
            .send()
            .await
            .map_err(|e| OidcError::Unavailable(format!("token endpoint: {e}")))?;
        let status = response.status();
        if status.is_client_error() {
            let error = response
                .json::<TokenError>()
                .await
                .ok()
                .and_then(|e| e.error)
                .unwrap_or_else(|| status.to_string());
            return Err(OidcError::Rejected(error.chars().take(100).collect()));
        }
        if !status.is_success() {
            return Err(OidcError::Unavailable(format!("token endpoint: {status}")));
        }
        let body: TokenResponse = response
            .json()
            .await
            .map_err(|e| OidcError::Unavailable(format!("token response: {e}")))?;
        body.id_token
            .ok_or_else(|| OidcError::InvalidToken("no id_token in the token response".into()))
    }

    /// Validates an ID token (see the module docs).
    pub async fn validate(&self, id_token: &str, nonce_hash: &[u8]) -> Result<Identity, OidcError> {
        let bad = |m: &str| OidcError::InvalidToken(m.to_owned());
        let header = decode_header(id_token).map_err(|e| bad(&format!("header: {e}")))?;
        if !ALLOWED.contains(&header.alg) {
            return Err(bad(&format!("algorithm {:?} is not accepted", header.alg)));
        }
        let key = self.key_for(header.kid.as_deref(), header.alg).await?;

        let mut validation = Validation::new(header.alg);
        validation.set_issuer(&[self.issuer.clone(), format!("{}/", self.issuer)]);
        validation.set_audience(&[&self.client_id]);
        validation.set_required_spec_claims(&["exp", "iat", "iss", "aud", "sub"]);
        validation.leeway = LEEWAY_SECONDS;
        validation.validate_exp = true;
        validation.validate_nbf = true;
        validation.validate_aud = true;
        let claims = decode::<Claims>(id_token, &key, &validation)
            .map_err(|e| bad(&format!("{e}")))?
            .claims;

        let presented = claims.nonce.as_deref().ok_or_else(|| bad("no nonce"))?;
        if !constant_time_eq(&token::hash(presented), nonce_hash) {
            return Err(bad("nonce does not match this sign-in"));
        }
        if let Some(Audience::Many(auds)) = &claims.aud
            && auds.len() > 1
            && claims.azp.as_deref() != Some(self.client_id.as_str())
        {
            return Err(bad("azp is not our client"));
        }
        if let Some(azp) = &claims.azp
            && azp != &self.client_id
        {
            return Err(bad("azp is not our client"));
        }
        let now = Utc::now().timestamp();
        if claims.iat > now + i64::try_from(LEEWAY_SECONDS).unwrap_or(60) {
            return Err(bad("issued in the future"));
        }
        if claims.iat < now - MAX_TOKEN_AGE_SECONDS {
            return Err(bad("issued too long ago"));
        }
        if claims.sub.is_empty() || claims.sub.len() > 255 {
            return Err(bad("unusable subject"));
        }
        Ok(Identity {
            subject: claims.sub,
            name: claims.name,
            preferred_username: claims.preferred_username,
            email: claims.email,
        })
    }

    async fn key_for(&self, kid: Option<&str>, alg: Algorithm) -> Result<DecodingKey, OidcError> {
        let now = self.clock.now();
        {
            let cache = self.cache.read().await;
            let fresh = cache
                .keys_fetched_at
                .is_some_and(|at| now - at < Duration::minutes(CACHE_TTL_MINUTES));
            if fresh && let Some(key) = select(&cache.keys, kid, alg)? {
                return Ok(key);
            }
            // Unknown key id: refetch, unless we just did.
            if let Some(at) = cache.keys_fetched_at
                && fresh
                && now - at < Duration::seconds(MIN_REFETCH_SECONDS)
            {
                return Err(OidcError::InvalidToken("unknown signing key".into()));
            }
        }
        let keys = self.fetch_keys().await?;
        let key = select(&keys, kid, alg)?;
        let mut cache = self.cache.write().await;
        cache.keys = keys;
        cache.keys_fetched_at = Some(now);
        key.ok_or_else(|| OidcError::InvalidToken("unknown signing key".into()))
    }

    async fn fetch_keys(&self) -> Result<Vec<Jwk>, OidcError> {
        let discovery = self.discovery().await?;
        let raw: RawJwks = self.get_json(discovery.jwks_uri).await?;
        // Skip keys this library cannot read rather than failing the set.
        Ok(raw
            .keys
            .into_iter()
            .filter_map(|k| serde_json::from_value::<Jwk>(k).ok())
            .collect())
    }

    async fn get_json<T: serde::de::DeserializeOwned>(&self, url: Url) -> Result<T, OidcError> {
        let response = self
            .http
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| OidcError::Unavailable(e.to_string()))?;
        if !response.status().is_success() {
            return Err(OidcError::Unavailable(format!(
                "{} answered {}",
                response.url().path(),
                response.status()
            )));
        }
        response
            .json()
            .await
            .map_err(|e| OidcError::Unavailable(format!("unexpected JSON: {e}")))
    }
}

/// The key for a token header: by key id, or the only usable key when the
/// token names none. The key's type (and curve) must fit the algorithm; a
/// key marked for encryption or for another algorithm is never used.
fn select(
    keys: &[Jwk],
    kid: Option<&str>,
    alg: Algorithm,
) -> Result<Option<DecodingKey>, OidcError> {
    let usable: Vec<&Jwk> = keys
        .iter()
        .filter(|k| fits(k, alg))
        .filter(|k| kid.is_none_or(|kid| k.common.key_id.as_deref() == Some(kid)))
        .collect();
    let jwk = match (kid, usable.as_slice()) {
        (_, []) => return Ok(None),
        (Some(_), [first, ..]) | (None, [first]) => *first,
        (None, _) => {
            return Err(OidcError::InvalidToken(
                "the token names no key and there are several".into(),
            ));
        }
    };
    DecodingKey::from_jwk(jwk)
        .map(Some)
        .map_err(|e| OidcError::InvalidToken(format!("key: {e}")))
}

fn fits(jwk: &Jwk, alg: Algorithm) -> bool {
    if matches!(jwk.common.public_key_use, Some(PublicKeyUse::Encryption)) {
        return false;
    }
    if let Some(key_alg) = jwk.common.key_algorithm
        && key_alg.to_string().parse::<Algorithm>().ok() != Some(alg)
    {
        return false;
    }
    match &jwk.algorithm {
        AlgorithmParameters::RSA(_) => matches!(
            alg,
            Algorithm::RS256
                | Algorithm::RS384
                | Algorithm::RS512
                | Algorithm::PS256
                | Algorithm::PS384
                | Algorithm::PS512
        ),
        AlgorithmParameters::EllipticCurve(p) => matches!(
            (alg, &p.curve),
            (Algorithm::ES256, EllipticCurve::P256) | (Algorithm::ES384, EllipticCurve::P384)
        ),
        AlgorithmParameters::OctetKeyPair(p) => {
            alg == Algorithm::EdDSA && p.curve == EllipticCurve::Ed25519
        }
        // Symmetric keys never verify ID tokens; unknown key types neither.
        _ => false,
    }
}

fn secure_or_loopback(url: &Url) -> bool {
    url.scheme() == "https"
        || (url.scheme() == "http"
            && match url.host() {
                Some(url::Host::Domain(d)) => d == "localhost",
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            })
}
