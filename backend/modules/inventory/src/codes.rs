//! Short codes and QR tokens, as today's `src/core/shortCode.ts`,
//! `src/core/id.ts` and `src/repositories/qr.ts` make them.

use thuis_kernel::{Error, Result};

use crate::model::InventoryVisualType;

/// Characters of a short code's suffix: no O/0 or I/1, so a code stays
/// readable when handwritten or read aloud.
pub const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// Characters after the dash.
pub const SUFFIX_LENGTH: usize = 4;
/// The drop zone's fixed code.
pub const DROP_ZONE_CODE: &str = "DROP-ZONE";
/// What a scanned label holds before the token.
pub const QR_PREFIX: &str = "inventory://c/";

/// The prefix of a visual type's codes.
pub fn prefix(visual_type: InventoryVisualType) -> &'static str {
    match visual_type {
        InventoryVisualType::Box => "BOX",
        InventoryVisualType::Drawer => "DRW",
        InventoryVisualType::Shelf => "SHF",
        InventoryVisualType::Cabinet => "CAB",
        InventoryVisualType::Bin => "BIN",
        InventoryVisualType::Bag => "BAG",
        InventoryVisualType::Crate => "CRT",
        InventoryVisualType::Other => "CTR",
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::internal("no random bytes available"))?;
    Ok(bytes)
}

/// A new code such as `BOX-7K2M`. Uniqueness is the caller's: retry on a
/// clash.
pub fn new_short_code(visual_type: InventoryVisualType) -> Result<String> {
    let bytes: [u8; SUFFIX_LENGTH] = random_bytes()?;
    let suffix: String = bytes
        .iter()
        // 256 is a multiple of 32: every character is equally likely.
        .map(|b| char::from(ALPHABET[usize::from(*b) % ALPHABET.len()]))
        .collect();
    Ok(format!("{}-{suffix}", prefix(visual_type)))
}

/// Codes are compared without case, spaces or dashes: `box-7k2m` is
/// `BOX7K2M` (today's `normalizeShortCode`).
pub fn normalize_short_code(input: &str) -> String {
    input
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_uppercase)
        .collect()
}

/// Whether `code` fits the column rule (`^[A-Z0-9-]{3,16}$`).
pub fn is_valid_short_code(code: &str) -> bool {
    (3..=16).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
}

/// A new QR token: 16 random bytes as 32 lower-case hex characters, unrelated
/// to any id (today's `newQrToken`).
pub fn new_qr_token() -> Result<String> {
    let bytes: [u8; 16] = random_bytes()?;
    Ok(hex(&bytes))
}

/// Lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// The label's payload for a token: `inventory://c/<token>`.
pub fn qr_payload(token: &str) -> String {
    format!("{QR_PREFIX}{token}")
}

/// The token in what the camera read, or `None` when it is not one of ours:
/// `inventory://c/<token>` (scheme and host in any case) or a bare token, 32
/// hex characters, lower-cased (today's `parseQrPayload`).
pub fn parse_qr_payload(raw: &str) -> Option<String> {
    let value = raw.trim();
    let candidate = match value.get(..QR_PREFIX.len()) {
        Some(head) if head.eq_ignore_ascii_case(QR_PREFIX) => &value[QR_PREFIX.len()..],
        _ => value,
    };
    is_token(candidate).then(|| candidate.to_ascii_lowercase())
}

/// 32 hex characters, either case.
pub fn is_token(candidate: &str) -> bool {
    candidate.len() == 32 && candidate.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from src/core/__tests__/tokenize.test.ts ("short codes") and
    // id.test.ts.

    #[test]
    fn short_codes_use_an_unambiguous_alphabet() {
        for _ in 0..200 {
            let code = new_short_code(InventoryVisualType::Box).unwrap();
            assert!(code.starts_with("BOX-"), "{code}");
            assert_eq!(code.len(), 8);
            assert!(
                code[4..]
                    .bytes()
                    .all(|b| ALPHABET.contains(&b) && !b"OI01".contains(&b)),
                "{code}"
            );
            assert!(is_valid_short_code(&code));
        }
        assert!(
            new_short_code(InventoryVisualType::Other)
                .unwrap()
                .starts_with("CTR-")
        );
        assert!(
            new_short_code(InventoryVisualType::Crate)
                .unwrap()
                .starts_with("CRT-")
        );
    }

    #[test]
    fn compares_codes_ignoring_case_and_dashes() {
        assert_eq!(normalize_short_code("box-7k2m"), "BOX7K2M");
        assert_eq!(normalize_short_code(" box 7k2m "), "BOX7K2M");
        assert!(is_valid_short_code(DROP_ZONE_CODE));
        assert!(!is_valid_short_code("box-7k2m"));
        assert!(!is_valid_short_code("AB"));
    }

    #[test]
    fn tokens_are_32_hex_characters() {
        let token = new_qr_token().unwrap();
        assert_eq!(token.len(), 32);
        assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(token, new_qr_token().unwrap());
        assert_eq!(hex(&[0xab; 16]), "abababababababababababababababab");
    }

    #[test]
    fn parses_scanned_payloads() {
        let token = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            parse_qr_payload(&format!("inventory://c/{token}")).as_deref(),
            Some(token)
        );
        assert_eq!(
            parse_qr_payload(&format!("  INVENTORY://C/{}  ", token.to_uppercase())).as_deref(),
            Some(token)
        );
        assert_eq!(parse_qr_payload(token).as_deref(), Some(token));
        assert_eq!(parse_qr_payload("inventory://c/xyz"), None);
        assert_eq!(parse_qr_payload("https://example.com"), None);
        assert_eq!(parse_qr_payload(""), None);
        assert_eq!(parse_qr_payload(&format!("{token}0")), None);
        assert_eq!(qr_payload(token), format!("inventory://c/{token}"));
    }
}
