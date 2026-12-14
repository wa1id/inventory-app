//! The framing between [`crate::PdfiumRenderer`] (parent) and
//! [`crate::worker`] (child). Private: both sides are in the same binary, so
//! they always change together.
//!
//! One request, one response, each a frame:
//!
//! ```text
//! u32 big-endian   header length (at most MAX_HEADER_BYTES)
//! header           JSON: Request or Response
//! u64 big-endian   payload length
//! payload          request: the document bytes; response: PNG or packed dots (or nothing)
//! ```

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use crate::error::RenderError;
use crate::geometry::{Rect, Rotation};
use crate::limits::MAX_DOCUMENT_BYTES;
use crate::{PageInfo, SuggestionReason};

/// Largest header either side accepts. A response header carries the text
/// of up to 20 pages of 20 000 characters, JSON-escaped.
pub(crate) const MAX_HEADER_BYTES: usize = 8 * 1024 * 1024;

/// Largest response payload: a 2048 x 2048 RGB preview PNG that does not
/// compress at all is 12 MiB.
pub(crate) const MAX_RESPONSE_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;

/// Largest whole response frame the parent reads.
pub(crate) const MAX_RESPONSE_FRAME_BYTES: usize =
    4 + MAX_HEADER_BYTES + 8 + MAX_RESPONSE_PAYLOAD_BYTES;

/// What the parent asks the worker to do with the document in the payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum Request {
    /// Pages, sizes and text.
    Inspect,
    /// The whole page as an RGB PNG.
    Preview { page_index: u32, max_px: u32 },
    /// The label for a frame: packed dots in the payload.
    Label {
        page_index: u32,
        rect: Rect,
        rotation: Rotation,
    },
    /// Where the label probably is.
    Suggest { page_index: u32 },
}

/// The worker's answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub(crate) enum Response {
    Inspected {
        pages: Vec<WirePage>,
    },
    /// Payload: the PNG.
    Preview {
        width_px: u32,
        height_px: u32,
        pixels_per_point: f64,
    },
    /// Payload: [`crate::limits::PACKED_LEN`] packed bytes. The page size is
    /// for the frame's warnings.
    Label {
        page_width: f64,
        page_height: f64,
    },
    Suggested {
        suggestion: Option<WireSuggestion>,
    },
    Failed {
        error: WireError,
    },
}

/// A page as the worker reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct WirePage {
    pub index: u32,
    pub width: f64,
    pub height: f64,
    pub text: String,
}

impl From<WirePage> for PageInfo {
    fn from(page: WirePage) -> Self {
        Self {
            index: page.index,
            size: crate::Size::new(page.width, page.height),
            text: page.text,
            source_pixels: None,
        }
    }
}

/// A suggested frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct WireSuggestion {
    pub page_index: u32,
    pub rect: Rect,
    pub rotation: Rotation,
    pub reason: SuggestionReason,
}

/// The [`RenderError`]s a worker can report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub(crate) enum WireError {
    Encrypted,
    Unreadable,
    TooManyPages { pages: u32, max: u32 },
    PageTooLarge { detail: String },
    NoSuchPage { page_index: u32, pages: u32 },
    InvalidCrop { detail: String },
    RendererUnavailable { detail: String },
    Internal { detail: String },
}

impl From<RenderError> for WireError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::Encrypted => Self::Encrypted,
            RenderError::Unreadable => Self::Unreadable,
            RenderError::TooManyPages { pages, max } => Self::TooManyPages { pages, max },
            RenderError::PageTooLarge(detail) => Self::PageTooLarge { detail },
            RenderError::NoSuchPage { page_index, pages } => Self::NoSuchPage { page_index, pages },
            RenderError::InvalidCrop(detail) => Self::InvalidCrop { detail },
            RenderError::RendererUnavailable(detail) => Self::RendererUnavailable { detail },
            RenderError::Internal(detail) => Self::Internal { detail },
            other => Self::Internal {
                detail: other.to_string(),
            },
        }
    }
}

impl From<WireError> for RenderError {
    fn from(error: WireError) -> Self {
        match error {
            WireError::Encrypted => Self::Encrypted,
            WireError::Unreadable => Self::Unreadable,
            WireError::TooManyPages { pages, max } => Self::TooManyPages { pages, max },
            WireError::PageTooLarge { detail } => Self::PageTooLarge(detail),
            WireError::NoSuchPage { page_index, pages } => Self::NoSuchPage { page_index, pages },
            WireError::InvalidCrop { detail } => Self::InvalidCrop(detail),
            WireError::RendererUnavailable { detail } => Self::RendererUnavailable(detail),
            WireError::Internal { detail } => Self::Internal(detail),
        }
    }
}

/// The frame's length prefix and JSON header (the payload is written
/// separately, so a 20 MiB document is never copied).
pub(crate) fn frame_head(header: &impl Serialize, payload_len: usize) -> io::Result<Vec<u8>> {
    let json = serde_json::to_vec(header).map_err(io::Error::other)?;
    if json.len() > MAX_HEADER_BYTES {
        return Err(io::Error::other("frame header too large"));
    }
    let header_len = u32::try_from(json.len()).map_err(io::Error::other)?;
    let payload_len = u64::try_from(payload_len).map_err(io::Error::other)?;
    let mut head = Vec::with_capacity(json.len() + 12);
    head.extend_from_slice(&header_len.to_be_bytes());
    head.extend_from_slice(&json);
    head.extend_from_slice(&payload_len.to_be_bytes());
    Ok(head)
}

/// Writes one whole frame.
pub(crate) fn write_frame(
    out: &mut impl Write,
    header: &impl Serialize,
    payload: &[u8],
) -> io::Result<()> {
    out.write_all(&frame_head(header, payload.len())?)?;
    out.write_all(payload)?;
    out.flush()
}

/// Reads one frame: the header (parsed) and the payload. Refuses a header
/// over [`MAX_HEADER_BYTES`] or a payload over `max_payload` before
/// allocating it.
pub(crate) fn read_frame<T: for<'de> Deserialize<'de>>(
    input: &mut impl Read,
    max_payload: usize,
) -> io::Result<(T, Vec<u8>)> {
    let mut len = [0_u8; 4];
    input.read_exact(&mut len)?;
    let header_len = usize::try_from(u32::from_be_bytes(len)).map_err(io::Error::other)?;
    if header_len > MAX_HEADER_BYTES {
        return Err(io::Error::other("frame header too large"));
    }
    let mut header = vec![0_u8; header_len];
    input.read_exact(&mut header)?;
    let header: T = serde_json::from_slice(&header).map_err(io::Error::other)?;
    let mut len = [0_u8; 8];
    input.read_exact(&mut len)?;
    let payload_len = usize::try_from(u64::from_be_bytes(len)).map_err(io::Error::other)?;
    if payload_len > max_payload {
        return Err(io::Error::other("frame payload too large"));
    }
    let mut payload = vec![0_u8; payload_len];
    input.read_exact(&mut payload)?;
    Ok((header, payload))
}

/// Reads a request (the worker side).
pub(crate) fn read_request(input: &mut impl Read) -> io::Result<(Request, Vec<u8>)> {
    read_frame(input, MAX_DOCUMENT_BYTES)
}

/// Parses a whole response (the parent side, after reading stdout): the
/// frame must be complete, with nothing after it.
pub(crate) fn parse_response(bytes: &[u8]) -> io::Result<(Response, Vec<u8>)> {
    let mut cursor = io::Cursor::new(bytes);
    let frame = read_frame(&mut cursor, MAX_RESPONSE_PAYLOAD_BYTES)?;
    if usize::try_from(cursor.position()).ok() != Some(bytes.len()) {
        return Err(io::Error::other("bytes after the response frame"));
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let request = Request::Label {
            page_index: 2,
            rect: Rect::new(1.5, 2.0, 288.0, 432.0),
            rotation: Rotation::Clockwise90,
        };
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &request, b"%PDF-1.7").unwrap();
        let (back, payload) = read_request(&mut bytes.as_slice()).unwrap();
        assert_eq!(back, request);
        assert_eq!(payload, b"%PDF-1.7");

        let response = Response::Failed {
            error: WireError::TooManyPages { pages: 25, max: 20 },
        };
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &response, &[]).unwrap();
        let (back, payload) = parse_response(&bytes).unwrap();
        assert_eq!(back, response);
        assert!(payload.is_empty());
        bytes.push(0);
        assert!(parse_response(&bytes).is_err(), "trailing bytes");
        assert!(
            parse_response(&bytes[..bytes.len() - 3]).is_err(),
            "cut short"
        );
    }

    #[test]
    fn oversized_frames_are_refused_before_allocating() {
        let mut bytes = u32::MAX.to_be_bytes().to_vec();
        bytes.extend_from_slice(b"{}");
        assert!(read_request(&mut bytes.as_slice()).is_err());
        let mut bytes = frame_head(&Request::Inspect, 0).unwrap();
        let len = bytes.len();
        bytes[len - 8..].copy_from_slice(&(u64::MAX).to_be_bytes());
        assert!(read_request(&mut bytes.as_slice()).is_err());
    }

    #[test]
    fn errors_cross_the_wire() {
        for error in [
            RenderError::Encrypted,
            RenderError::Unreadable,
            RenderError::TooManyPages { pages: 25, max: 20 },
            RenderError::PageTooLarge("x".to_owned()),
            RenderError::NoSuchPage {
                page_index: 3,
                pages: 1,
            },
            RenderError::InvalidCrop("y".to_owned()),
            RenderError::RendererUnavailable("z".to_owned()),
            RenderError::Internal("w".to_owned()),
        ] {
            assert_eq!(RenderError::from(WireError::from(error.clone())), error);
        }
    }
}
