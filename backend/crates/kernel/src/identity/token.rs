//! Random secrets (session tokens, invite codes) and their stored hash.
//!
//! A secret is 32 random bytes from the OS, base64url-encoded behind a short
//! prefix that says what it is (helps secret scanners and support). The
//! database only ever stores SHA-256 of the full string.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};

/// Prefix of session tokens (bearer token and cookie value).
pub const SESSION_PREFIX: &str = "thuis_s_";
/// Prefix of invite codes (the QR code's URL: `/invite/<code>`).
pub const INVITE_PREFIX: &str = "thuis_i_";
/// Prefix of break-glass login links (`/auth/link/<code>`).
pub const LOGIN_LINK_PREFIX: &str = "thuis_l_";
/// Prefix of the code in the console's sign-in QR code (`/sign-in/<code>`),
/// which the admin's phone approves (see
/// [`browser_sign_in`](super::browser_sign_in)).
pub const BROWSER_SIGN_IN_PREFIX: &str = "thuis_w_";
/// Prefix of the one-time code the server hands the iPhone app after
/// sign-in (`thuis://auth/callback?code=<code>`).
pub const APP_CODE_PREFIX: &str = "thuis_a_";
/// Prefix of CSRF tokens (derived from the session token, see
/// [`csrf`](super::csrf)).
pub const CSRF_PREFIX: &str = "thuis_x_";

/// A secret value. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl Secret {
    /// Wraps a secret that came from elsewhere (a file, a provider's
    /// response), so `Debug` never shows it.
    pub fn from_string(value: String) -> Self {
        Self(value)
    }

    /// The value, to hand to the client exactly once.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// SHA-256 of the value, as stored.
    pub fn hash(&self) -> [u8; 32] {
        hash(&self.0)
    }
}

/// A new random secret: `prefix` + base64url(32 random bytes).
pub fn generate(prefix: &str) -> Result<Secret> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| Error::internal(format!("no randomness from the OS: {e}")))?;
    Ok(Secret(format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes))))
}

/// SHA-256 of a presented secret, for lookup.
pub fn hash(value: &str) -> [u8; 32] {
    let digest = Sha256::digest(value.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// A random value without prefix: base64url(32 random bytes), 43 characters.
/// Valid as an OIDC `state`, `nonce` and PKCE `code_verifier`.
pub fn random() -> Result<Secret> {
    generate("")
}

/// The PKCE `S256` code challenge of a verifier: base64url(SHA-256(verifier)).
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(hash(verifier))
}

/// Whether `value` is a well-formed PKCE code verifier or S256 challenge
/// (RFC 7636: 43-128 characters from `A-Z a-z 0-9 - . _ ~`).
pub fn is_pkce_value(value: &str) -> bool {
    (43..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// Compares two byte strings in time that depends only on their lengths.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_random_prefixed_and_hashed() {
        let a = generate(SESSION_PREFIX).unwrap();
        let b = generate(SESSION_PREFIX).unwrap();
        assert_ne!(a, b);
        assert!(a.expose().starts_with(SESSION_PREFIX));
        assert_eq!(a.expose().len(), SESSION_PREFIX.len() + 43);
        assert_eq!(a.hash(), hash(a.expose()));
        assert_ne!(a.hash(), b.hash());
        assert_eq!(format!("{a:?}"), "Secret(***)");
    }

    #[test]
    fn pkce_follows_rfc_7636() {
        // RFC 7636, appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert!(is_pkce_value(verifier));
        assert!(is_pkce_value(random().unwrap().expose()));
        assert!(!is_pkce_value("too-short"));
        assert!(!is_pkce_value(&"a".repeat(129)));
        assert!(!is_pkce_value(&format!("{}+/", "a".repeat(43))));
    }

    #[test]
    fn constant_time_eq_compares_bytes() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(constant_time_eq(b"", b""));
    }
}
