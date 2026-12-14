//! Today's backup recovery code: Crockford base32 of 16 random bytes, as
//! the Worker reads it (`worker/src/base32.ts`, `auth.ts`). The code is a
//! credential: it lives in [`Zeroizing`] buffers and never in errors or
//! logs.

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::codes;

/// Bytes behind a recovery code.
pub const SECRET_BYTES: usize = 16;
/// Characters of a recovery code (without dashes).
pub const CODE_LENGTH: usize = 26;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn digit(c: char) -> Option<u32> {
    match c {
        'I' | 'L' => Some(1),
        'O' => Some(0),
        _ => ALPHABET
            .iter()
            .position(|a| char::from(*a) == c)
            .and_then(|p| u32::try_from(p).ok()),
    }
}

/// Decodes like the Worker: dashes removed, trimmed, upper-cased, `I`/`L`
/// read as 1 and `O` as 0. `None` for anything malformed.
pub fn decode(code: &str) -> Option<Zeroizing<Vec<u8>>> {
    let cleaned: Zeroizing<String> = Zeroizing::new(code.replace('-', ""));
    let normalized: Zeroizing<String> = Zeroizing::new(cleaned.trim().to_uppercase());
    if normalized.is_empty() {
        return None;
    }
    let mut out: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::with_capacity(SECRET_BYTES + 1));
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for c in normalized.chars() {
        let d = digit(c)?;
        buffer = ((buffer << 5) | d) & 0xFFFF;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buffer >> bits) & 0xff).ok()?);
        }
    }
    Some(out)
}

/// The 16 secret bytes of a valid recovery code.
pub fn secret(code: &str) -> Option<Zeroizing<Vec<u8>>> {
    decode(code).filter(|b| b.len() == SECRET_BYTES)
}

/// The Worker's account id: hex of the first 16 bytes of SHA-256(secret).
pub fn account_id(secret: &[u8]) -> String {
    let digest = Sha256::digest(secret);
    codes::hex(&digest[..16])
}

/// Encodes bytes (tests build codes with it).
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for b in bytes {
        buffer = ((buffer << 8) | u32::from(*b)) & 0xFFFF;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[((buffer >> bits) & 0x1f) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(
            ALPHABET[((buffer << (5 - bits)) & 0x1f) as usize],
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // Vectors from worker/test/base32.test.ts.

    #[test]
    fn round_trips_every_byte_value() {
        for seed in 0..=255u8 {
            let bytes = [seed; SECRET_BYTES];
            let code = encode(&bytes);
            assert_eq!(code.len(), CODE_LENGTH);
            assert_eq!(&secret(&code).unwrap()[..], &bytes[..]);
        }
    }

    #[test]
    fn known_code() {
        let code = encode(&[0x42; SECRET_BYTES]);
        assert_eq!(code, "89144GJ289144GJ289144GJ288");
        assert_eq!(
            decode("89144-GJ289-144GJ-28914-4GJ28-8").unwrap(),
            decode(&code).unwrap()
        );
    }

    #[test]
    fn folds_the_characters_people_mistype() {
        let canonical = decode("10101010101010101010101010").unwrap();
        assert_eq!(decode("IOIOIOIOIOIOIOIOIOIOIOIOIO").unwrap(), canonical);
        assert_eq!(decode("LOLOLOLOLOLOLOLOLOLOLOLOLO").unwrap(), canonical);
    }

    #[test]
    fn ignores_case_hyphens_and_surrounding_whitespace() {
        let bytes: Vec<u8> = (1..=16).collect();
        let code = encode(&bytes);
        let grouped: Vec<String> = code
            .as_bytes()
            .chunks(5)
            .map(|c| String::from_utf8_lossy(c).into_owned())
            .collect();
        let messy = format!("  {}  ", grouped.join("-").to_lowercase());
        assert_eq!(&secret(&messy).unwrap()[..], &bytes[..]);
    }

    #[test]
    fn rejects_characters_outside_the_alphabet() {
        assert!(decode("UUUUUUUUUUUUUUUUUUUUUUUUUU").is_none());
        assert!(decode("hello world").is_none());
        assert!(decode("").is_none());
        assert!(secret("89144").is_none());
    }

    #[test]
    fn account_id_is_the_first_half_of_sha256() {
        // sha256 of 16 bytes 0x42, first 16 bytes (computed with
        // worker/src/auth.ts deriveAccountId).
        let id = account_id(&[0x42; SECRET_BYTES]);
        assert_eq!(id.len(), 32);
        let full = Sha256::digest([0x42u8; SECRET_BYTES]);
        assert_eq!(id, codes::hex(&full[..16]));
    }
}
