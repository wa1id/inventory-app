//! What a file really is, from its bytes, never from the name or the
//! `Content-Type` the client sent. Only these types are stored: PDF, PNG,
//! JPEG, HEIC/HEIF, WebP and plain UTF-8 text.

use std::fmt;

/// Bytes of the head [`sniff`] needs to decide (shorter files are judged on
/// what there is).
pub const SNIFF_LEN: usize = 64;

/// A file type Thuis stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileType {
    /// `application/pdf`.
    Pdf,
    /// `image/png`.
    Png,
    /// `image/jpeg`.
    Jpeg,
    /// `image/heic` (HEIF with HEVC, what iPhones take).
    Heic,
    /// `image/heif` (other HEIF images).
    Heif,
    /// `image/webp`.
    Webp,
    /// `text/plain` (valid UTF-8, no control characters but tab, newline,
    /// carriage return and form feed).
    Text,
}

impl FileType {
    /// The MIME type stored in `core.files.mime` and sent as `Content-Type`.
    pub fn mime(self) -> &'static str {
        match self {
            Self::Pdf => "application/pdf",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Heic => "image/heic",
            Self::Heif => "image/heif",
            Self::Webp => "image/webp",
            Self::Text => "text/plain",
        }
    }

    /// The usual file extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Heic => "heic",
            Self::Heif => "heif",
            Self::Webp => "webp",
            Self::Text => "txt",
        }
    }

    /// From a stored MIME type.
    pub fn from_mime(mime: &str) -> Option<Self> {
        [
            Self::Pdf,
            Self::Png,
            Self::Jpeg,
            Self::Heic,
            Self::Heif,
            Self::Webp,
            Self::Text,
        ]
        .into_iter()
        .find(|t| t.mime() == mime)
    }

    /// Whether it is an image (width and height may be known).
    pub fn is_image(self) -> bool {
        matches!(
            self,
            Self::Png | Self::Jpeg | Self::Heic | Self::Heif | Self::Webp
        )
    }
}

impl fmt::Display for FileType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.mime())
    }
}

/// What the first bytes say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniff {
    /// A binary type with a known signature.
    Binary(FileType),
    /// No signature: text if every byte checks out ([`TextCheck`]).
    MaybeText,
}

/// HEIF brands that mean HEVC-coded images (HEIC).
const HEIC_BRANDS: &[&[u8; 4]] = &[b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx"];
/// Other HEIF image brands.
const HEIF_BRANDS: &[&[u8; 4]] = &[b"mif1", b"msf1", b"heif"];

/// Classifies `head`, the first up to [`SNIFF_LEN`] bytes of a file.
pub fn sniff(head: &[u8]) -> Sniff {
    if head.starts_with(b"%PDF-") {
        return Sniff::Binary(FileType::Pdf);
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Sniff::Binary(FileType::Png);
    }
    if head.starts_with(b"\xFF\xD8\xFF") {
        return Sniff::Binary(FileType::Jpeg);
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return Sniff::Binary(FileType::Webp);
    }
    if let Some(t) = heif(head) {
        return Sniff::Binary(t);
    }
    Sniff::MaybeText
}

/// An ISO-BMFF `ftyp` box with a HEIF brand (major or compatible).
fn heif(head: &[u8]) -> Option<FileType> {
    if head.len() < 16 || &head[4..8] != b"ftyp" {
        return None;
    }
    let size = usize::try_from(u32::from_be_bytes([head[0], head[1], head[2], head[3]])).ok()?;
    let end = size.min(head.len());
    // Major brand at 8..12, minor version at 12..16, compatible brands after.
    let brands = std::iter::once(&head[8..12]).chain(head.get(16..end)?.chunks_exact(4));
    let mut found = None;
    for brand in brands {
        if HEIC_BRANDS.iter().any(|b| b.as_slice() == brand) {
            return Some(FileType::Heic);
        }
        if HEIF_BRANDS.iter().any(|b| b.as_slice() == brand) {
            found = Some(FileType::Heif);
        }
    }
    found
}

/// Checks, chunk by chunk, that a stream is plain UTF-8 text.
#[derive(Debug, Default, Clone)]
pub struct TextCheck {
    /// An incomplete UTF-8 sequence at the end of the previous chunk.
    carry: Vec<u8>,
}

impl TextCheck {
    /// Feeds the next chunk; `false` as soon as the stream cannot be text.
    pub fn feed(&mut self, chunk: &[u8]) -> bool {
        if chunk.iter().any(|&b| is_forbidden_control(b)) {
            return false;
        }
        let mut joined;
        let bytes = if self.carry.is_empty() {
            chunk
        } else {
            joined = std::mem::take(&mut self.carry);
            joined.extend_from_slice(chunk);
            &joined[..]
        };
        match std::str::from_utf8(bytes) {
            Ok(_) => {
                self.carry.clear();
                true
            }
            // An incomplete sequence at the very end: wait for the next chunk.
            Err(e) if e.error_len().is_none() => {
                self.carry = bytes[e.valid_up_to()..].to_vec();
                true
            }
            Err(_) => false,
        }
    }

    /// Whether the stream ended on a complete character.
    pub fn finish(&self) -> bool {
        self.carry.is_empty()
    }
}

/// C0 controls other than tab, newline, form feed and carriage return, and
/// DEL. (NUL bytes also mean UTF-16 or binary data.)
fn is_forbidden_control(b: u8) -> bool {
    (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\x0c' | b'\r')) || b == 0x7f
}

/// Width and height of an image from its first bytes, when they are there
/// (PNG, WebP, and JPEG when the frame header is within `head`). HEIC keeps
/// them deep inside its metadata, so it stays unknown.
pub fn dimensions(file_type: FileType, head: &[u8]) -> Option<(u32, u32)> {
    let dims = match file_type {
        FileType::Png => png_dimensions(head),
        FileType::Webp => webp_dimensions(head),
        FileType::Jpeg => jpeg_dimensions(head),
        _ => None,
    }?;
    (dims.0 > 0 && dims.1 > 0).then_some(dims)
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le_u16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le_u24(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 3)?;
    Some(u32::from(s[0]) | (u32::from(s[1]) << 8) | (u32::from(s[2]) << 16))
}

fn png_dimensions(head: &[u8]) -> Option<(u32, u32)> {
    // Signature (8), IHDR length (4), "IHDR" (4), width (4), height (4).
    (head.get(12..16)? == b"IHDR").then_some(())?;
    Some((be_u32(head, 16)?, be_u32(head, 20)?))
}

fn webp_dimensions(head: &[u8]) -> Option<(u32, u32)> {
    match head.get(12..16)? {
        // Lossy: frame tag (3), start code 9d 01 2a, 14-bit width and height.
        b"VP8 " => {
            (head.get(23..26)? == [0x9d, 0x01, 0x2a]).then_some(())?;
            Some((
                u32::from(le_u16(head, 26)? & 0x3fff),
                u32::from(le_u16(head, 28)? & 0x3fff),
            ))
        }
        // Lossless: signature 0x2f, then width-1 and height-1 in 14 bits each.
        b"VP8L" => {
            (*head.get(20)? == 0x2f).then_some(())?;
            let bits = u32::from_le_bytes(head.get(21..25)?.try_into().ok()?);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        // Extended: canvas width-1 and height-1, 24 bits each.
        b"VP8X" => Some((le_u24(head, 24)? + 1, le_u24(head, 27)? + 1)),
        _ => None,
    }
}

fn jpeg_dimensions(head: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        // Markers may be padded with any number of 0xFF bytes.
        while *head.get(at)? == 0xFF && *head.get(at + 1)? == 0xFF {
            at += 1;
        }
        if *head.get(at)? != 0xFF {
            return None;
        }
        let marker = *head.get(at + 1)?;
        at += 2;
        match marker {
            // Standalone markers have no length.
            0x01 | 0xD0..=0xD7 => {}
            // Start of scan or end of image before any frame header.
            0xD9 | 0xDA => return None,
            // Start of frame (not DHT, JPG or DAC): length (2), precision
            // (1), height (2), width (2).
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                return Some((
                    u32::from(be_u16(head, at + 5)?),
                    u32::from(be_u16(head, at + 3)?),
                ));
            }
            _ => {
                let len = usize::from(be_u16(head, at)?);
                if len < 2 {
                    return None;
                }
                at += len;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal PNG header for `w` × `h` (enough for sniffing and sizes).
    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    #[test]
    fn recognises_the_allowed_signatures() {
        assert_eq!(sniff(b"%PDF-1.7\n"), Sniff::Binary(FileType::Pdf));
        assert_eq!(sniff(&png(1, 1)), Sniff::Binary(FileType::Png));
        assert_eq!(
            sniff(b"\xFF\xD8\xFF\xE0\0\x10JFIF"),
            Sniff::Binary(FileType::Jpeg)
        );
        assert_eq!(
            sniff(b"RIFF\x24\0\0\0WEBPVP8 "),
            Sniff::Binary(FileType::Webp)
        );
        let heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic";
        assert_eq!(sniff(heic), Sniff::Binary(FileType::Heic));
        let heic_minor = b"\0\0\0\x18ftypmif1\0\0\0\0mif1heic";
        assert_eq!(sniff(heic_minor), Sniff::Binary(FileType::Heic));
        let heif = b"\0\0\0\x14ftypmif1\0\0\0\0mif1";
        assert_eq!(sniff(heif), Sniff::Binary(FileType::Heif));
        // AVIF, MP4, ZIP, ELF, GIF: not on the list.
        for other in [
            &b"\0\0\0\x14ftypavif\0\0\0\0avif"[..],
            b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2",
            b"PK\x03\x04",
            b"\x7fELF\x02\x01",
            b"GIF89a",
        ] {
            assert_eq!(sniff(other), Sniff::MaybeText, "{other:?}");
        }
        assert_eq!(FileType::from_mime("image/heic"), Some(FileType::Heic));
        assert_eq!(FileType::from_mime("text/html"), None);
    }

    #[test]
    fn text_must_be_clean_utf8_across_chunks() {
        let mut t = TextCheck::default();
        assert!(t.feed("Retour Zalando: €12,50\r\n".as_bytes()));
        assert!(t.finish());

        // A multi-byte character split over two chunks.
        let euro = "€".as_bytes();
        let mut t = TextCheck::default();
        assert!(t.feed(&[b'a', euro[0]]));
        assert!(!t.finish());
        assert!(t.feed(&euro[1..]));
        assert!(t.finish());

        for bad in [
            &b"a\0b"[..],
            b"\x1b[31m",
            b"\xff\xfe",
            b"a\x7f",
            b"\xc3\x28",
        ] {
            let mut t = TextCheck::default();
            assert!(!t.feed(bad), "{bad:?}");
        }
        // Binary types without a signature we accept end up here too.
        let mut t = TextCheck::default();
        assert!(!t.feed(b"PK\x03\x04\x14\0"));
    }

    #[test]
    fn reads_image_sizes() {
        assert_eq!(
            dimensions(FileType::Png, &png(812, 1218)),
            Some((812, 1218))
        );
        assert_eq!(dimensions(FileType::Png, &png(0, 5)), None);
        assert_eq!(dimensions(FileType::Png, &png(812, 1218)[..20]), None);

        let mut vp8x = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0".to_vec();
        vp8x.extend_from_slice(&[0x2b, 0x03, 0x00, 0xc1, 0x04, 0x00]); // 812 x 1218
        assert_eq!(dimensions(FileType::Webp, &vp8x), Some((812, 1218)));

        let mut vp8 = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\0\0\0\x9d\x01\x2a".to_vec();
        vp8.extend_from_slice(&640u16.to_le_bytes());
        vp8.extend_from_slice(&480u16.to_le_bytes());
        assert_eq!(dimensions(FileType::Webp, &vp8), Some((640, 480)));

        let mut vp8l = b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f".to_vec();
        let bits: u32 = (100 - 1) | ((50 - 1) << 14);
        vp8l.extend_from_slice(&bits.to_le_bytes());
        assert_eq!(dimensions(FileType::Webp, &vp8l), Some((100, 50)));

        // SOI, APP0 (16 bytes), SOF0: precision 8, height 1218, width 812.
        let mut jpeg = b"\xFF\xD8\xFF\xE0\x00\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0".to_vec();
        jpeg.extend_from_slice(b"\xFF\xC0\x00\x11\x08");
        jpeg.extend_from_slice(&1218u16.to_be_bytes());
        jpeg.extend_from_slice(&812u16.to_be_bytes());
        assert_eq!(dimensions(FileType::Jpeg, &jpeg), Some((812, 1218)));
        assert_eq!(dimensions(FileType::Jpeg, &jpeg[..22]), None);
        assert_eq!(dimensions(FileType::Heic, b"\0\0\0\x18ftypheic"), None);
    }
}
