//! Secrets at rest: third-party tokens (Paperless, later others) are stored
//! encrypted with XChaCha20-Poly1305 under a 32-byte master key that lives in
//! a file outside the database (`THUIS_MASTER_KEY_FILE`). A stolen dump or
//! backup then holds no usable secret.
//!
//! **Owner: platform workstream** (see `CONVENTIONS.md`, AREA MAP).
//!
//! ```ignore
//! let secrets = state.services().require::<SecretBox>()?;   // 500 when no key file is configured
//! let sealed = secrets.seal(token.as_bytes(), "paperless.token")?;   // store `sealed` (text)
//! let token = secrets.open_string(&sealed, "paperless.token")?;      // Zeroizing<String>
//! if secrets.needs_rotation(&sealed) { /* re-store secrets.rotate(&sealed, ctx)? */ }
//! ```
//!
//! * **Sealed format**: `v1.<key id>.<base64url(nonce ‖ ciphertext ‖ tag)>`,
//!   plain ASCII, safe in a `text` column. The nonce is 24 random bytes per
//!   message.
//! * **Context**: every seal names what the secret is for (`"paperless.token"`,
//!   or `"paperless.token:<row id>"`). It is authenticated with the message, so
//!   a ciphertext copied into another column or row does not open.
//! * **Key file**: either exactly 32 raw bytes, or text with one key per line
//!   (64 hex characters or base64 of 32 bytes; blank lines and `#` comments
//!   ignored). The first key encrypts; the others only decrypt, which is how a
//!   key is rotated: put the new key first, keep the old one below it, re-seal
//!   with [`SecretBox::rotate`], then drop the old line. The file must be a
//!   regular file with no permissions beyond the owner's read and write (`chmod 600`, or
//!   `400`); anything looser stops start-up.
//! * **Key id**: the first 8 bytes of SHA-256 over a fixed label and the key,
//!   as 16 hex characters. It identifies the key without revealing it.
//!
//! The key is loaded at start-up (from the files area's start hook, since both
//! come from `StorageConfig`) and registered as the [`SecretBox`] service.
//! Without `THUIS_MASTER_KEY_FILE` there is no such service, and code that
//! needs one fails with an internal error that names the variable.

use std::fmt;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::boot::Boot;
use crate::error::{Error, Result};
use crate::services::Services;

/// Prefix of the current sealed format.
const VERSION: &str = "v1";
/// Nonce length of XChaCha20-Poly1305.
const NONCE_LEN: usize = 24;
/// Poly1305 tag length.
const TAG_LEN: usize = 16;
/// Domain separation for key ids.
const KEY_ID_LABEL: &[u8] = b"thuis master key id\0";

/// Why a key file or a sealed secret could not be used. The messages never
/// contain key material or plaintext.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretsError {
    /// The key file is missing, unreadable, too open or malformed.
    #[error("THUIS_MASTER_KEY_FILE {path}: {reason}")]
    KeyFile {
        /// The file.
        path: String,
        /// What is wrong.
        reason: String,
    },
    /// The text is not a sealed secret of a known format.
    #[error("not a sealed secret")]
    Malformed,
    /// Sealed under a key this server does not have.
    #[error("sealed with key {0}, which is not in the key file")]
    UnknownKey(String),
    /// Wrong context, or the ciphertext was changed.
    #[error("the secret does not open: wrong context or tampered")]
    Decrypt,
    /// The OS gave no randomness for a nonce.
    #[error("no randomness from the OS")]
    Random,
}

impl From<SecretsError> for Error {
    fn from(err: SecretsError) -> Self {
        Self::internal(format!("secrets: {err}"))
    }
}

/// Identifies a master key without revealing it (16 hex characters).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyId([u8; 8]);

impl KeyId {
    fn of(key: &[u8; 32]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(KEY_ID_LABEL);
        hasher.update(key);
        let digest = hasher.finalize();
        let mut id = [0u8; 8];
        id.copy_from_slice(&digest[..8]);
        Self(id)
    }
}

impl fmt::Display for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId({self})")
    }
}

struct MasterKey {
    id: KeyId,
    key: Zeroizing<[u8; 32]>,
}

impl MasterKey {
    fn new(bytes: [u8; 32]) -> Self {
        let key = Zeroizing::new(bytes);
        Self {
            id: KeyId::of(&key),
            key,
        }
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&Key::from(*self.key))
    }
}

/// The master keys: the first seals, all of them open. Registered as a
/// service at start-up when `THUIS_MASTER_KEY_FILE` is set. `Debug` shows key
/// ids only.
pub struct SecretBox {
    keys: Vec<MasterKey>,
}

impl fmt::Debug for SecretBox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretBox")
            .field("keys", &self.keys.iter().map(|k| k.id).collect::<Vec<_>>())
            .finish()
    }
}

impl SecretBox {
    /// From raw keys; the first is current. Rejects an empty list and
    /// duplicates.
    pub fn from_keys(keys: Vec<[u8; 32]>) -> Result<Self, SecretsError> {
        let keys: Vec<MasterKey> = keys.into_iter().map(MasterKey::new).collect();
        if keys.is_empty() {
            return Err(key_file("<memory>", "no key"));
        }
        for (i, k) in keys.iter().enumerate() {
            if keys[..i].iter().any(|other| other.id == k.id) {
                return Err(key_file(
                    "<memory>",
                    &format!("key {} is listed twice", k.id),
                ));
            }
        }
        Ok(Self { keys })
    }

    /// Loads the key file, refusing one that group or others may access.
    pub fn load(path: &Path) -> Result<Self, SecretsError> {
        let shown = path.display().to_string();
        let meta = std::fs::metadata(path).map_err(|e| key_file(&shown, &e.to_string()))?;
        if !meta.is_file() {
            return Err(key_file(&shown, "is not a regular file"));
        }
        check_mode(&shown, &meta)?;
        let raw =
            Zeroizing::new(std::fs::read(path).map_err(|e| key_file(&shown, &e.to_string()))?);
        let keys = parse_key_file(&raw).map_err(|reason| key_file(&shown, &reason))?;
        Self::from_keys(keys).map_err(|e| match e {
            SecretsError::KeyFile { reason, .. } => key_file(&shown, &reason),
            other => other,
        })
    }

    /// The id of the key new secrets are sealed with.
    pub fn current_key_id(&self) -> KeyId {
        self.keys[0].id
    }

    /// Encrypts `plaintext` for `context` with the current key.
    pub fn seal(&self, plaintext: &[u8], context: &str) -> Result<String, SecretsError> {
        let key = &self.keys[0];
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| SecretsError::Random)?;
        let aad = aad(key.id, context);
        let ciphertext = key
            .cipher()
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| SecretsError::Decrypt)?;
        let mut blob = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&ciphertext);
        Ok(format!(
            "{VERSION}.{}.{}",
            key.id,
            URL_SAFE_NO_PAD.encode(blob)
        ))
    }

    /// Decrypts a sealed secret for `context`. The plaintext is wiped from
    /// memory when dropped.
    pub fn open(&self, sealed: &str, context: &str) -> Result<Zeroizing<Vec<u8>>, SecretsError> {
        let (id, blob) = parse_sealed(sealed)?;
        let key = self
            .keys
            .iter()
            .find(|k| k.id.to_string() == id)
            .ok_or_else(|| SecretsError::UnknownKey(id.to_owned()))?;
        let (nonce, ciphertext) = blob.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| SecretsError::Malformed)?;
        let aad = aad(key.id, context);
        key.cipher()
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| SecretsError::Decrypt)
    }

    /// [`SecretBox::open`] for text secrets (tokens).
    pub fn open_string(
        &self,
        sealed: &str,
        context: &str,
    ) -> Result<Zeroizing<String>, SecretsError> {
        let bytes = self.open(sealed, context)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| SecretsError::Malformed)?;
        Ok(Zeroizing::new(text.to_owned()))
    }

    /// Whether `sealed` was sealed with an older key (re-seal it with
    /// [`SecretBox::rotate`]). Unparseable text counts as needing rotation.
    pub fn needs_rotation(&self, sealed: &str) -> bool {
        parse_sealed(sealed).map_or(true, |(id, _)| id != self.current_key_id().to_string())
    }

    /// Opens `sealed` with whichever key sealed it and seals it again with
    /// the current key.
    pub fn rotate(&self, sealed: &str, context: &str) -> Result<String, SecretsError> {
        let plaintext = self.open(sealed, context)?;
        self.seal(&plaintext, context)
    }
}

/// The registered [`SecretBox`], or an internal error saying how to get one.
pub fn from_services(services: &Services) -> Result<std::sync::Arc<SecretBox>> {
    services.get::<SecretBox>().ok_or_else(|| {
        Error::internal("secrets need THUIS_MASTER_KEY_FILE (a 0600 file with a 32-byte key)")
    })
}

/// Loads `THUIS_MASTER_KEY_FILE` (if set) and registers the [`SecretBox`].
/// Called from the files area's start hook (see the module docs).
pub(crate) fn start(boot: &mut Boot<'_>) -> Result<()> {
    let Some(path) = boot.config.storage.master_key_file.clone() else {
        tracing::info!("THUIS_MASTER_KEY_FILE is not set: secrets at rest are unavailable");
        return Ok(());
    };
    let secrets = SecretBox::load(&path).map_err(|e| Error::internal(e.to_string()))?;
    tracing::info!(key_id = %secrets.current_key_id(), keys = secrets.keys.len(), "master key loaded");
    boot.services.insert(secrets);
    Ok(())
}

fn key_file(path: &str, reason: &str) -> SecretsError {
    SecretsError::KeyFile {
        path: path.to_owned(),
        reason: reason.to_owned(),
    }
}

fn aad(id: KeyId, context: &str) -> String {
    format!("thuis-secret:{VERSION}:{id}:{context}")
}

#[cfg(unix)]
fn check_mode(path: &str, meta: &std::fs::Metadata) -> Result<(), SecretsError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode() & 0o777;
    // Nothing beyond owner read/write: no group, no others, no execute.
    if mode & 0o177 != 0 {
        return Err(key_file(
            path,
            &format!("has permissions beyond 0600 (mode {mode:04o}); chmod 600 it"),
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_mode(_path: &str, _meta: &std::fs::Metadata) -> Result<(), SecretsError> {
    Ok(())
}

/// `(key id, nonce ‖ ciphertext ‖ tag)`.
fn parse_sealed(sealed: &str) -> Result<(&str, Vec<u8>), SecretsError> {
    let mut parts = sealed.trim().splitn(3, '.');
    let (Some(VERSION), Some(id), Some(data)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(SecretsError::Malformed);
    };
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(SecretsError::Malformed);
    }
    let blob = URL_SAFE_NO_PAD
        .decode(data)
        .map_err(|_| SecretsError::Malformed)?;
    if blob.len() < NONCE_LEN + TAG_LEN {
        return Err(SecretsError::Malformed);
    }
    Ok((id, blob))
}

/// Keys from the file's bytes: 32 raw bytes, or one hex/base64 key per line.
fn parse_key_file(raw: &[u8]) -> Result<Vec<[u8; 32]>, String> {
    if raw.len() == 32 {
        let mut key = [0u8; 32];
        key.copy_from_slice(raw);
        return Ok(vec![key]);
    }
    let text = std::str::from_utf8(raw).map_err(|_| {
        "must be 32 raw bytes, or text with one hex or base64 key per line".to_owned()
    })?;
    let mut keys = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let decoded = Zeroizing::new(decode_key(line).ok_or_else(|| {
            format!(
                "line {} is not a 32-byte key in hex (64 characters) or base64",
                n + 1
            )
        })?);
        let key: [u8; 32] = decoded
            .as_slice()
            .try_into()
            .map_err(|_| format!("line {} does not hold exactly 32 bytes", n + 1))?;
        keys.push(key);
    }
    if keys.is_empty() {
        return Err("holds no key".to_owned());
    }
    Ok(keys)
}

fn decode_key(line: &str) -> Option<Vec<u8>> {
    if line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
        return (0..32)
            .map(|i| u8::from_str_radix(line.get(2 * i..2 * i + 2)?, 16).ok())
            .collect();
    }
    [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|engine| engine.decode(line).ok())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn boxed(keys: &[[u8; 32]]) -> SecretBox {
        SecretBox::from_keys(keys.to_vec()).unwrap()
    }

    #[test]
    fn seals_and_opens_with_the_same_context() {
        let sb = boxed(&[[7; 32]]);
        let sealed = sb.seal(b"paperless-token-123", "paperless.token").unwrap();
        assert!(sealed.starts_with(&format!("v1.{}.", sb.current_key_id())));
        assert!(!sealed.contains("paperless-token-123"));
        assert_eq!(
            sb.open(&sealed, "paperless.token").unwrap().as_slice(),
            b"paperless-token-123"
        );
        assert_eq!(
            sb.open_string(&sealed, "paperless.token").unwrap().as_str(),
            "paperless-token-123"
        );
        // A fresh nonce every time.
        assert_ne!(
            sealed,
            sb.seal(b"paperless-token-123", "paperless.token").unwrap()
        );
    }

    #[test]
    fn the_context_and_the_ciphertext_are_authenticated() {
        let sb = boxed(&[[7; 32]]);
        let sealed = sb.seal(b"secret", "a").unwrap();
        assert_eq!(sb.open(&sealed, "b").unwrap_err(), SecretsError::Decrypt);

        let (prefix, data) = sealed.rsplit_once('.').unwrap();
        let mut blob = URL_SAFE_NO_PAD.decode(data).unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 1;
        let tampered = format!("{prefix}.{}", URL_SAFE_NO_PAD.encode(blob));
        assert_eq!(sb.open(&tampered, "a").unwrap_err(), SecretsError::Decrypt);

        for junk in [
            "",
            "v1",
            "v1.zz.abc",
            "v2.0011223344556677.AAAA",
            "plain text",
        ] {
            assert_eq!(
                sb.open(junk, "a").unwrap_err(),
                SecretsError::Malformed,
                "{junk}"
            );
        }
    }

    #[test]
    fn another_key_cannot_open_and_rotation_moves_to_the_current_key() {
        let old = boxed(&[[1; 32]]);
        let sealed = old.seal(b"token", "ctx").unwrap();

        let other = boxed(&[[2; 32]]);
        assert!(matches!(
            other.open(&sealed, "ctx"),
            Err(SecretsError::UnknownKey(_))
        ));

        // New key first, old key kept for decryption.
        let rotated = boxed(&[[2; 32], [1; 32]]);
        assert!(rotated.needs_rotation(&sealed));
        assert_eq!(rotated.open(&sealed, "ctx").unwrap().as_slice(), b"token");
        let resealed = rotated.rotate(&sealed, "ctx").unwrap();
        assert!(!rotated.needs_rotation(&resealed));
        assert_eq!(other.open(&resealed, "ctx").unwrap().as_slice(), b"token");
        assert!(old.open(&resealed, "ctx").is_err());
    }

    #[test]
    fn key_ids_are_stable_and_do_not_reveal_the_key() {
        let a = KeyId::of(&[7; 32]);
        assert_eq!(a, KeyId::of(&[7; 32]));
        assert_ne!(a, KeyId::of(&[8; 32]));
        assert_eq!(a.to_string().len(), 16);
        assert!(SecretBox::from_keys(vec![]).is_err());
        assert!(SecretBox::from_keys(vec![[1; 32], [1; 32]]).is_err());
        let debug = format!("{:?}", boxed(&[[7; 32]]));
        assert!(
            debug.contains(&a.to_string()) && !debug.contains("7, 7"),
            "{debug}"
        );
    }

    #[test]
    fn parses_raw_hex_and_base64_key_files() {
        assert_eq!(parse_key_file(&[9; 32]).unwrap(), vec![[9; 32]]);
        let hex = "ab".repeat(32);
        let b64 = STANDARD.encode([3u8; 32]);
        let text = format!("# current\n{hex}\n\n{b64}\n");
        assert_eq!(
            parse_key_file(text.as_bytes()).unwrap(),
            vec![[0xab; 32], [3; 32]]
        );
        assert!(parse_key_file(b"# nothing\n").is_err());
        assert!(parse_key_file(b"too-short\n").is_err());
        assert!(parse_key_file(STANDARD.encode([1u8; 16]).as_bytes()).is_err());
    }

    fn key_file_with_mode(mode: u32) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("thuis-key-{}", uuid::Uuid::now_v7()));
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&[5; 32]).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn refuses_a_key_file_others_can_read() {
        for mode in [0o644, 0o640, 0o604, 0o660, 0o601, 0o700, 0o611] {
            let path = key_file_with_mode(mode);
            let err = SecretBox::load(&path).unwrap_err();
            std::fs::remove_file(&path).unwrap();
            assert!(
                matches!(&err, SecretsError::KeyFile { reason, .. } if reason.contains("chmod 600")),
                "{mode:o}: {err}"
            );
        }
        for mode in [0o600, 0o400] {
            let path = key_file_with_mode(mode);
            let loaded = SecretBox::load(&path);
            std::fs::remove_file(&path).unwrap();
            assert_eq!(loaded.unwrap().current_key_id(), KeyId::of(&[5; 32]));
        }
        let missing = std::env::temp_dir().join("thuis-key-does-not-exist");
        assert!(SecretBox::load(&missing).is_err());
        assert!(SecretBox::load(&std::env::temp_dir()).is_err());
    }
}
