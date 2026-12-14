//! File names: what people call a file. A name is only ever metadata; the
//! blob's path comes from its SHA-256, so no name reaches the filesystem.
//! Names are still cleaned, because they come back in `Content-Disposition`
//! and end up on someone's disk when downloaded.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use super::sniff::FileType;
use crate::error::{Error, Result};

/// Longest name kept, in characters (`core.files` checks the same).
pub const MAX_NAME_CHARS: usize = 255;

/// The request header that carries the name of an upload, percent-encoded
/// UTF-8 (`Retour%20label%20%E2%82%AC.pdf`; plain ASCII names may be sent
/// as they are).
pub const FILENAME_HEADER: &str = "x-file-name";

/// Decodes the [`FILENAME_HEADER`] value.
pub fn decode_header(raw: &str) -> Result<String> {
    percent_decode_str(raw.trim())
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_| Error::invalid("X-File-Name must be percent-encoded UTF-8"))
}

/// A safe name for `raw`: only the last path segment (`../../x.pdf` becomes
/// `x.pdf`), no control or bidirectional-override characters, trimmed, at
/// most [`MAX_NAME_CHARS`] characters, and an extension matching the type if
/// it had none. Nothing usable left gives `file.<ext>`.
pub fn sanitize(raw: Option<&str>, file_type: FileType) -> String {
    let fallback = || format!("file.{}", file_type.extension());
    let Some(raw) = raw else {
        return fallback();
    };
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_control(*c))
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.').trim();
    if trimmed.is_empty() {
        return fallback();
    }
    let has_extension = trimmed
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty() && !ext.contains(' '));
    let suffix = if has_extension {
        String::new()
    } else {
        format!(".{}", file_type.extension())
    };
    let room = MAX_NAME_CHARS - suffix.chars().count();
    let mut name: String = trimmed.chars().take(room).collect();
    name.push_str(&suffix);
    name
}

/// A rename from the API: the same cleaning as [`sanitize`], but an empty
/// result is an error instead of a default, and the extension is left alone.
pub fn sanitize_rename(raw: &str) -> Result<String> {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_control(*c))
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.').trim();
    if trimmed.is_empty() {
        return Err(Error::invalid("the name is empty"));
    }
    Ok(trimmed.chars().take(MAX_NAME_CHARS).collect())
}

/// U+200E/F, U+202A-U+202E, U+2066-U+2069: they can make `fdp.exe` look like
/// `exe.pdf`.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Characters kept as they are in RFC 8187 `filename*` values.
const ATTR_CHAR: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'#')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'-')
    .remove(b'.')
    .remove(b'^')
    .remove(b'_')
    .remove(b'`')
    .remove(b'|')
    .remove(b'~');

/// `Content-Disposition: attachment` for a download: an ASCII fallback
/// (`filename="..."`, quotes and backslashes removed, other non-ASCII as
/// `_`) and the exact name in `filename*=UTF-8''...`.
pub fn content_disposition(name: &str) -> String {
    let ascii: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '\\'))
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    let ascii = if ascii.trim().is_empty() {
        "file".to_owned()
    } else {
        ascii
    };
    format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
        utf8_percent_encode(name, ATTR_CHAR)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_directories_and_control_characters() {
        let pdf = FileType::Pdf;
        assert_eq!(sanitize(Some("../../etc/passwd"), pdf), "passwd.pdf");
        assert_eq!(sanitize(Some("..\\..\\boot.ini"), pdf), "boot.ini");
        assert_eq!(sanitize(Some("/abs/path/label.pdf"), pdf), "label.pdf");
        assert_eq!(sanitize(Some("a\u{0}b\nc.pdf"), pdf), "abc.pdf");
        assert_eq!(
            sanitize(Some("invoice\u{202e}fdp.exe"), pdf),
            "invoicefdp.exe"
        );
        assert_eq!(sanitize(Some(".."), pdf), "file.pdf");
        assert_eq!(sanitize(Some("../"), pdf), "file.pdf");
        assert_eq!(sanitize(Some("   "), pdf), "file.pdf");
        assert_eq!(sanitize(Some(".hidden"), pdf), "hidden.pdf");
        assert_eq!(sanitize(None, FileType::Png), "file.png");
        assert_eq!(sanitize(Some("Retour Zalando"), pdf), "Retour Zalando.pdf");
        assert_eq!(sanitize(Some("Retour €.pdf"), pdf), "Retour €.pdf");
        let long = "x".repeat(400);
        let cut = sanitize(Some(&long), pdf);
        assert_eq!(cut.chars().count(), MAX_NAME_CHARS);
        assert!(cut.ends_with(".pdf"));
    }

    #[test]
    fn renames_keep_the_extension_but_not_paths() {
        assert_eq!(sanitize_rename("../x/Bon.jpg").unwrap(), "Bon.jpg");
        assert_eq!(sanitize_rename(" label ").unwrap(), "label");
        assert!(sanitize_rename("../").is_err());
        assert!(sanitize_rename("\u{202e}").is_err());
    }

    #[test]
    fn decodes_the_upload_header() {
        assert_eq!(
            decode_header("Retour%20label%20%E2%82%AC.pdf").unwrap(),
            "Retour label €.pdf"
        );
        assert_eq!(decode_header("plain.pdf").unwrap(), "plain.pdf");
        assert!(decode_header("%FF%FE").is_err());
    }

    #[test]
    fn content_disposition_is_safe_and_exact() {
        assert_eq!(
            content_disposition("label.pdf"),
            "attachment; filename=\"label.pdf\"; filename*=UTF-8''label.pdf"
        );
        assert_eq!(
            content_disposition("Retour \"€\".pdf"),
            "attachment; filename=\"Retour _.pdf\"; filename*=UTF-8''Retour%20%22%E2%82%AC%22.pdf"
        );
        assert_eq!(
            content_disposition("€"),
            "attachment; filename=\"_\"; filename*=UTF-8''%E2%82%AC"
        );
        assert!(!content_disposition("a\r\nSet-Cookie: x").contains('\n'));
    }
}
