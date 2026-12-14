//! Which photos are accepted: JPEG, PNG, WebP and GIF (what the Messages API
//! reads), at most [`MAX_IMAGE_BYTES`].
//!
//! The type sent to the API is read from the bytes, never taken from the
//! request: the API refuses an image whose bytes disagree with its declared
//! type, which is how today's app once broke recognition for every WebP photo
//! (native-ios DECISIONS U6).

/// Largest photo accepted: 5 MiB. The app sends its 1400 px picture, a few
/// hundred KB; the Messages API takes up to 10 MB of base64 per image.
pub const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// A photo type the API reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaType {
    /// `image/jpeg`.
    Jpeg,
    /// `image/png`.
    Png,
    /// `image/webp`.
    Webp,
    /// `image/gif`.
    Gif,
}

impl MediaType {
    /// Every accepted type, in the order `GET /recognize/status` lists them.
    pub const ALL: [Self; 4] = [Self::Jpeg, Self::Png, Self::Webp, Self::Gif];

    /// The MIME type.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
        }
    }

    /// The type of `bytes`, from their first bytes; `None` for anything else
    /// (HEIC, PDF, text, garbage).
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else {
            None
        }
    }
}

/// What a request's `Content-Type` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Declared {
    /// One of the four photo types, `application/octet-stream`, or none at
    /// all: read the bytes.
    Acceptable,
    /// Another type (HEIC, PDF, JSON, ...): 415 before reading the body.
    Refused,
}

/// Checks a `Content-Type` header value (parameters and case ignored).
pub fn declared(content_type: Option<&str>) -> Declared {
    let Some(raw) = content_type else {
        return Declared::Acceptable;
    };
    let essence = raw
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if essence == "application/octet-stream" || MediaType::ALL.iter().any(|t| t.as_str() == essence)
    {
        Declared::Acceptable
    } else {
        Declared::Refused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_the_four_types() {
        assert_eq!(
            MediaType::sniff(b"\xFF\xD8\xFF\xE0rest"),
            Some(MediaType::Jpeg)
        );
        assert_eq!(
            MediaType::sniff(b"\x89PNG\r\n\x1a\n...."),
            Some(MediaType::Png)
        );
        assert_eq!(
            MediaType::sniff(b"RIFF\0\0\0\0WEBPVP8 "),
            Some(MediaType::Webp)
        );
        assert_eq!(MediaType::sniff(b"GIF89a.."), Some(MediaType::Gif));
        assert_eq!(MediaType::sniff(b"GIF87a.."), Some(MediaType::Gif));
        // HEIC (what an iPhone takes), PDF, short and empty input.
        assert_eq!(MediaType::sniff(b"\0\0\0\x18ftypheic"), None);
        assert_eq!(MediaType::sniff(b"%PDF-1.7"), None);
        assert_eq!(MediaType::sniff(b"RIFF"), None);
        assert_eq!(MediaType::sniff(b""), None);
    }

    #[test]
    fn checks_the_declared_type() {
        for ok in [
            None,
            Some("image/jpeg"),
            Some("IMAGE/PNG"),
            Some("image/webp; charset=binary"),
            Some("image/gif"),
            Some("application/octet-stream"),
        ] {
            assert_eq!(declared(ok), Declared::Acceptable, "{ok:?}");
        }
        for refused in [
            Some("image/heic"),
            Some("application/pdf"),
            Some("application/json"),
            Some(""),
        ] {
            assert_eq!(declared(refused), Declared::Refused, "{refused:?}");
        }
    }
}
