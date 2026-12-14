//! Return labels: inspect a PDF or image, preview its pages, and render the
//! 4 x 6 in label at 203 dpi as one-bit dots for the Zebra printer.
//!
//! The contract is `docs/contracts/render.md`. In short:
//!
//! * [`Renderer`] is object safe (`Arc<dyn Renderer>`), `Send + Sync`, and
//!   async: every method returns a boxed future ([`RenderFuture`]). The real
//!   renderer waits on a child process; nothing blocks the runtime.
//! * [`PdfiumRenderer`] is production (pdfium in a child process, a timeout
//!   and a memory limit). [`FakeRenderer`] (feature `testing`) is
//!   deterministic and needs no pdfium.
//! * Geometry ([`Crop`], [`Rect`], [`Rotation`], crop space) is plain
//!   arithmetic in [`geometry`], shared by everyone.
//! * [`LabelBitmap::packed`] has `printing::zpl::Bitmap`'s exact layout and
//!   [`LabelBitmap::png`] decodes to the same dots, so the returns module
//!   prints with `printing::Source::Image(label.png())`.
//! * [`extract_fields`] and [`template`] are pure functions over page text.
//!
//! This crate depends on no other Thuis crate: the returns module maps
//! [`RenderError`] to problem documents.

use std::future::Future;
use std::pin::Pin;

use bytes::Bytes;
use serde::{Deserialize, Serialize};

pub mod fields;
pub mod geometry;
pub mod label;
pub mod limits;
pub mod pdfium;
pub mod template;
pub mod worker;

mod error;
#[cfg(feature = "testing")]
mod fake;
mod pdf;
mod picture;
mod protocol;
mod raster;
mod suggest;

pub use error::RenderError;
#[cfg(feature = "testing")]
pub use fake::{FakePage, FakeRenderer};
pub use fields::{Carrier, Fields, Guess, Tracking, extract_fields};
pub use geometry::{Crop, Rect, Rotation, Size};
pub use label::LabelBitmap;
pub use pdfium::{PdfiumConfig, PdfiumRenderer, WorkerCommand};
pub use worker::WorkerArgs;

/// What every [`Renderer`] method returns.
pub type RenderFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, RenderError>> + Send + 'a>>;

/// Renders documents. Object safe; share as `Arc<dyn Renderer>`.
///
/// Every method re-reads the document: callers keep the [`Document`] (its
/// bytes are reference counted) and pass it each time. Page indexes are
/// 0-based.
pub trait Renderer: Send + Sync + std::fmt::Debug {
    /// Pages with their crop-space size and text. Refuses encrypted PDFs,
    /// more than [`limits::MAX_PAGES`] pages and oversized pages or images.
    fn inspect<'a>(&'a self, document: &'a Document) -> RenderFuture<'a, Inspection>;

    /// The whole page as an 8-bit RGB PNG whose longest side is `max_px`
    /// (clamped to [`limits::PREVIEW_MIN_PX`]..=[`limits::PREVIEW_MAX_PX`]).
    fn page_preview<'a>(
        &'a self,
        document: &'a Document,
        page_index: u32,
        max_px: u32,
    ) -> RenderFuture<'a, PagePreview>;

    /// The label for this crop: exactly what the printer will print.
    fn render_label<'a>(
        &'a self,
        document: &'a Document,
        crop: &'a Crop,
    ) -> RenderFuture<'a, LabelBitmap>;

    /// Where the label probably is on this page, or `None` when the page
    /// looks empty. Never fails for a readable page.
    fn suggest_crop<'a>(
        &'a self,
        document: &'a Document,
        page_index: u32,
    ) -> RenderFuture<'a, Option<Suggestion>>;
}

/// The document types labels come in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaType {
    /// `application/pdf`.
    Pdf,
    /// `image/png`.
    Png,
    /// `image/jpeg`.
    Jpeg,
}

impl MediaType {
    /// From a MIME type as `core.files.mime` stores it (no parameters).
    pub fn from_mime(mime: &str) -> Option<Self> {
        match mime {
            "application/pdf" => Some(Self::Pdf),
            "image/png" => Some(Self::Png),
            "image/jpeg" => Some(Self::Jpeg),
            _ => None,
        }
    }

    /// The MIME type.
    pub const fn mime(self) -> &'static str {
        match self {
            Self::Pdf => "application/pdf",
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }

    /// From the first bytes: `%PDF-` within the first 1024 bytes, the PNG
    /// signature, or a JPEG start-of-image marker.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Some(Self::Png);
        }
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Some(Self::Jpeg);
        }
        let head = &bytes[..bytes.len().min(1024 + 4)];
        head.windows(5).any(|w| w == b"%PDF-").then_some(Self::Pdf)
    }

    /// PNG or JPEG.
    pub const fn is_image(self) -> bool {
        matches!(self, Self::Png | Self::Jpeg)
    }
}

/// A document to render: bytes plus their checked type.
#[derive(Debug, Clone)]
pub struct Document {
    bytes: Bytes,
    media_type: MediaType,
}

impl Document {
    /// Checks the size limit and that the bytes are what `media_type` says.
    pub fn new(bytes: Bytes, media_type: MediaType) -> Result<Self, RenderError> {
        check_size(&bytes)?;
        match MediaType::sniff(&bytes) {
            Some(found) if found == media_type => Ok(Self { bytes, media_type }),
            Some(found) => Err(RenderError::UnsupportedType(format!(
                "the file is {}, not {}",
                found.mime(),
                media_type.mime()
            ))),
            None => Err(RenderError::Unreadable),
        }
    }

    /// The type from the bytes themselves.
    pub fn sniffed(bytes: Bytes) -> Result<Self, RenderError> {
        check_size(&bytes)?;
        let media_type = MediaType::sniff(&bytes)
            .ok_or_else(|| RenderError::UnsupportedType("not a PDF, PNG or JPEG".to_owned()))?;
        Ok(Self { bytes, media_type })
    }

    /// The bytes.
    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }

    /// The type.
    pub fn media_type(&self) -> MediaType {
        self.media_type
    }
}

fn check_size(bytes: &Bytes) -> Result<(), RenderError> {
    if bytes.len() > limits::MAX_DOCUMENT_BYTES {
        return Err(RenderError::TooLarge {
            bytes: bytes.len(),
            max: limits::MAX_DOCUMENT_BYTES,
        });
    }
    Ok(())
}

/// What [`Renderer::inspect`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct Inspection {
    /// The document's type.
    pub media_type: MediaType,
    /// One entry per page (an image has one), in order.
    pub pages: Vec<PageInfo>,
}

impl Inspection {
    /// Page `page_index`, or [`RenderError::NoSuchPage`].
    pub fn page(&self, page_index: u32) -> Result<&PageInfo, RenderError> {
        usize::try_from(page_index)
            .ok()
            .and_then(|i| self.pages.get(i))
            .ok_or(RenderError::NoSuchPage {
                page_index,
                pages: u32::try_from(self.pages.len()).unwrap_or(u32::MAX),
            })
    }
}

/// One page.
#[derive(Debug, Clone, PartialEq)]
pub struct PageInfo {
    /// 0-based.
    pub index: u32,
    /// Size in crop space (points; see [`geometry`]).
    pub size: Size,
    /// The page's text in reading order, lines separated by `\n`, at most
    /// [`limits::MAX_TEXT_CHARS_PER_PAGE`] characters; empty for images
    /// (no OCR) and for PDFs that are only a picture.
    pub text: String,
    /// Images only: the pixel size after EXIF orientation.
    pub source_pixels: Option<PixelSize>,
}

/// A size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelSize {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

/// A page preview.
#[derive(Debug, Clone, PartialEq)]
pub struct PagePreview {
    /// 8-bit RGB PNG of the whole page, white where the page is empty.
    pub png: Bytes,
    /// Its width in pixels.
    pub width_px: u32,
    /// Its height in pixels.
    pub height_px: u32,
    /// Preview pixels per crop-space point: divide a preview coordinate by
    /// this to get crop space.
    pub pixels_per_point: f64,
}

/// The preview's pixel size and scale for a page: the longest side becomes
/// `max_px` (clamped to the preview limits), each side at least 1 px.
pub fn preview_size(page: Size, max_px: u32) -> (u32, u32, f64) {
    let max_px = max_px.clamp(limits::PREVIEW_MIN_PX, limits::PREVIEW_MAX_PX);
    let longest = page.width.max(page.height);
    let scale = if longest > 0.0 && longest.is_finite() {
        f64::from(max_px) / longest
    } else {
        1.0
    };
    let width = geometry::round_u32(page.width * scale).clamp(1, max_px);
    let height = geometry::round_u32(page.height * scale).clamp(1, max_px);
    (width, height, scale)
}

/// A suggested crop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Suggestion {
    /// The frame.
    pub crop: Crop,
    /// Why this frame.
    pub reason: SuggestionReason,
}

/// Why a crop was suggested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionReason {
    /// The largest frame that fits the page (images, and pages where
    /// nothing better was found).
    WholePage,
    /// A drawn box of roughly 2:3 or 3:2 proportions (a "cut here" outline).
    LabelOutline,
    /// The bounding box of everything printed on the page.
    ContentBounds,
}

/// Something the person should know before printing. JSON:
/// `{"kind": "smaller_than_actual_size", "scale_percent": 71.2}`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Warning {
    /// A PDF label printed below
    /// [`limits::SMALL_SCALE_WARNING_PERCENT`] of its real size: carriers
    /// may not scan the barcode.
    SmallerThanActualSize {
        /// The frame's scale, one decimal.
        scale_percent: f64,
    },
    /// An image with fewer than 812 source pixels across the label width:
    /// it is enlarged and may print blurry.
    LowResolution {
        /// Source pixels across the frame's short side.
        source_pixels: u32,
    },
    /// Part of the frame lies outside the page (printed white there).
    ExtendsBeyondPage,
    /// The label is (almost) white: probably the wrong page or place.
    Blank,
}

impl Warning {
    /// The `kind` string.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::SmallerThanActualSize { .. } => "smaller_than_actual_size",
            Self::LowResolution { .. } => "low_resolution",
            Self::ExtendsBeyondPage => "extends_beyond_page",
            Self::Blank => "blank",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_and_checks_documents() {
        assert_eq!(MediaType::sniff(b"%PDF-1.7\n"), Some(MediaType::Pdf));
        assert_eq!(
            MediaType::sniff(b"\xEF\xBB\xBF%PDF-1.4"),
            Some(MediaType::Pdf)
        );
        assert_eq!(
            MediaType::sniff(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(MediaType::Jpeg)
        );
        assert_eq!(MediaType::sniff(b"GIF89a"), None);
        let pdf = Bytes::from_static(b"%PDF-1.7\n");
        assert!(Document::new(pdf.clone(), MediaType::Pdf).is_ok());
        assert!(matches!(
            Document::new(pdf, MediaType::Png),
            Err(RenderError::UnsupportedType(_))
        ));
        let big = Bytes::from(vec![0_u8; limits::MAX_DOCUMENT_BYTES + 1]);
        assert!(matches!(
            Document::sniffed(big),
            Err(RenderError::TooLarge { .. })
        ));
        assert_eq!(MediaType::from_mime("image/png"), Some(MediaType::Png));
        assert_eq!(MediaType::from_mime("image/webp"), None);
    }

    #[test]
    fn preview_size_keeps_the_aspect() {
        let (w, h, scale) = preview_size(Size::new(595.0, 842.0), 1200);
        assert_eq!((w, h), (848, 1200));
        assert!((scale - 1200.0 / 842.0).abs() < 1e-12);
        let (w, h, _) = preview_size(Size::new(595.0, 842.0), 10);
        assert_eq!(h, limits::PREVIEW_MIN_PX);
        assert!(w >= 1);
    }

    #[test]
    fn warnings_and_rotations_serialize_as_documented() {
        let json = serde_json::to_value(Warning::SmallerThanActualSize {
            scale_percent: 71.2,
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "smaller_than_actual_size", "scale_percent": 71.2})
        );
        assert_eq!(
            serde_json::to_value(Warning::Blank).unwrap(),
            serde_json::json!({"kind": "blank"})
        );
        assert_eq!(
            serde_json::to_value(Rotation::Clockwise90).unwrap(),
            serde_json::json!(90)
        );
        assert!(serde_json::from_value::<Rotation>(serde_json::json!(45)).is_err());
    }

    #[test]
    fn renderer_is_object_safe() {
        fn takes(_: &dyn Renderer) {}
        let config = PdfiumConfig::new(
            "/usr/local/lib/libpdfium.so".into(),
            WorkerCommand::thuis("/usr/local/bin/thuis".into()),
        );
        takes(&PdfiumRenderer::new(config));
    }
}
