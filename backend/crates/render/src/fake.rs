//! [`FakeRenderer`]: deterministic, no pdfium, for tests (feature
//! `testing`). See render.md, "FakeRenderer".
//!
//! * A PDF has the pages it was configured with (default: one empty A4
//!   page, 595 x 842 pt); the bytes are only sniffed, never parsed.
//! * A PNG or JPEG has one page of its real pixel size (the header is
//!   read; EXIF orientation is ignored).
//! * Every page shows the same picture: a checkerboard of 36 pt squares,
//!   black where `floor(x / 36) + floor(y / 36)` is odd, white outside the
//!   page. Previews and labels are sampled from it through the shared
//!   geometry, so rotations and scales are testable to the dot.
//! * `suggest_crop` is the whole page ([`Crop::fit`]), sideways on a
//!   landscape page, unless the page was given an outline
//!   ([`FakePage::with_outline`], `label_outline`), printed content
//!   ([`FakePage::with_content`], `content_bounds`) or a failure
//!   ([`FakePage::with_suggest_error`]); [`FakeRenderer::suggest_calls`]
//!   counts the calls.

use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};

use bytes::Bytes;
use image::ImageEncoder;
use image::codecs::png::PngEncoder;

use crate::error::RenderError;
use crate::geometry::{Crop, Rotation, Size};
use crate::limits::{
    BYTES_PER_ROW, LABEL_HEIGHT_DOTS, LABEL_WIDTH_DOTS, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE_PX,
    MAX_PAGE_SIDE_PT, MAX_PAGES, MAX_TEXT_CHARS_PER_PAGE, PACKED_LEN,
};
use crate::{
    Document, Inspection, LabelBitmap, MediaType, PageInfo, PagePreview, PixelSize, RenderFuture,
    Renderer, Suggestion, SuggestionReason, preview_size,
};

/// Side of the checkerboard squares, in points.
const SQUARE_PT: f64 = 36.0;

/// One configured PDF page.
#[derive(Debug, Clone, PartialEq)]
pub struct FakePage {
    /// Crop-space size.
    pub size: Size,
    /// What `inspect` returns as its text.
    pub text: String,
    /// A drawn label outline on the page: [`Renderer::suggest_crop`]
    /// returns it (`label_outline`) instead of the whole page.
    pub outline: Option<crate::geometry::Rect>,
    /// Where the page's printed content is (a 2:3 frame around it):
    /// [`Renderer::suggest_crop`] returns it (`content_bounds`) when the
    /// page has no outline.
    pub content: Option<crate::geometry::Rect>,
    /// [`Renderer::suggest_crop`] of this page fails with this error.
    pub suggest_error: Option<RenderError>,
}

impl FakePage {
    /// A page of this size and text.
    pub fn new(size: Size, text: impl Into<String>) -> Self {
        Self {
            size,
            text: text.into(),
            outline: None,
            content: None,
            suggest_error: None,
        }
    }

    /// The page with a label outline at `rect` (upright).
    #[must_use]
    pub fn with_outline(mut self, rect: crate::geometry::Rect) -> Self {
        self.outline = Some(rect);
        self
    }

    /// The page with its printed content framed by `rect` (upright, 2:3).
    #[must_use]
    pub fn with_content(mut self, rect: crate::geometry::Rect) -> Self {
        self.content = Some(rect);
        self
    }

    /// Asking where the label is on this page fails with `error` (a page
    /// too heavy to render, say); everything else about it works.
    #[must_use]
    pub fn with_suggest_error(mut self, error: RenderError) -> Self {
        self.suggest_error = Some(error);
        self
    }
}

/// The deterministic test renderer.
#[derive(Debug)]
pub struct FakeRenderer {
    pages: Vec<FakePage>,
    failure: Option<RenderError>,
    label_renders: AtomicUsize,
    suggest_calls: AtomicUsize,
}

impl Default for FakeRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeRenderer {
    /// A4 in points.
    pub const A4: Size = Size::new(595.0, 842.0);

    /// PDFs have one empty A4 page.
    pub fn new() -> Self {
        Self {
            pages: vec![FakePage::new(Self::A4, "")],
            failure: None,
            label_renders: AtomicUsize::new(0),
            suggest_calls: AtomicUsize::new(0),
        }
    }

    /// PDFs have these pages.
    #[must_use]
    pub fn with_pdf_pages(mut self, pages: Vec<FakePage>) -> Self {
        self.pages = pages;
        self
    }

    /// Every call fails with `error` (to test error mapping).
    pub fn failing(error: RenderError) -> Self {
        Self {
            failure: Some(error),
            ..Self::new()
        }
    }

    /// How many times `render_label` succeeded.
    pub fn label_renders(&self) -> usize {
        self.label_renders.load(Ordering::Relaxed)
    }

    /// How many times `suggest_crop` was asked (failures included).
    pub fn suggest_calls(&self) -> usize {
        self.suggest_calls.load(Ordering::Relaxed)
    }

    /// Whether the fake page content is black at crop-space point `(x, y)`.
    pub fn ink(page: Size, x: f64, y: f64) -> bool {
        if !(0.0..page.width).contains(&x) || !(0.0..page.height).contains(&y) {
            return false;
        }
        let squares = (x / SQUARE_PT).floor() + (y / SQUARE_PT).floor();
        squares.rem_euclid(2.0) >= 1.0
    }

    fn inspect_now(&self, document: &Document) -> Result<Inspection, RenderError> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        let pages = match document.media_type() {
            MediaType::Pdf => self.pdf_pages()?,
            MediaType::Png | MediaType::Jpeg => vec![image_page(document.bytes())?],
        };
        Ok(Inspection {
            media_type: document.media_type(),
            pages,
        })
    }

    fn pdf_pages(&self) -> Result<Vec<PageInfo>, RenderError> {
        let count = u32::try_from(self.pages.len()).unwrap_or(u32::MAX);
        if count == 0 {
            return Err(RenderError::Unreadable);
        }
        if count > MAX_PAGES {
            return Err(RenderError::TooManyPages {
                pages: count,
                max: MAX_PAGES,
            });
        }
        let mut out = Vec::with_capacity(self.pages.len());
        for (index, page) in (0_u32..).zip(&self.pages) {
            if page.size.width.max(page.size.height) > MAX_PAGE_SIDE_PT {
                return Err(RenderError::PageTooLarge(format!(
                    "page {index} is larger than {MAX_PAGE_SIDE_PT} pt"
                )));
            }
            out.push(PageInfo {
                index,
                size: page.size,
                text: page.text.chars().take(MAX_TEXT_CHARS_PER_PAGE).collect(),
                source_pixels: None,
            });
        }
        Ok(out)
    }

    fn preview_now(
        &self,
        document: &Document,
        page_index: u32,
        max_px: u32,
    ) -> Result<PagePreview, RenderError> {
        let inspection = self.inspect_now(document)?;
        let page = inspection.page(page_index)?;
        let (width_px, height_px, scale) = preview_size(page.size, max_px);
        let mut rgb = Vec::with_capacity(width_px as usize * height_px as usize * 3);
        for y in 0..height_px {
            for x in 0..width_px {
                let px = (f64::from(x) + 0.5) / scale;
                let py = (f64::from(y) + 0.5) / scale;
                let value = if Self::ink(page.size, px, py) { 0 } else { 255 };
                rgb.extend_from_slice(&[value, value, value]);
            }
        }
        let mut out = Cursor::new(Vec::new());
        PngEncoder::new(&mut out)
            .write_image(&rgb, width_px, height_px, image::ExtendedColorType::Rgb8)
            .map_err(|err| RenderError::Internal(format!("PNG encoding failed: {err}")))?;
        Ok(PagePreview {
            png: Bytes::from(out.into_inner()),
            width_px,
            height_px,
            pixels_per_point: scale,
        })
    }

    fn label_now(&self, document: &Document, crop: &Crop) -> Result<LabelBitmap, RenderError> {
        let inspection = self.inspect_now(document)?;
        let page = inspection.page(crop.page_index())?;
        crop.check_page(page.size)?;
        let mut packed = vec![0_u8; PACKED_LEN];
        for y in 0..LABEL_HEIGHT_DOTS {
            let row = y as usize * BYTES_PER_ROW;
            for x in 0..LABEL_WIDTH_DOTS {
                let (px, py) = crop.dot_to_page(x, y);
                if Self::ink(page.size, px, py) {
                    packed[row + x as usize / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        let label = LabelBitmap::from_packed(
            packed,
            crop.scale_percent(),
            crop.warnings(inspection.media_type, page.size),
        )?;
        self.label_renders.fetch_add(1, Ordering::Relaxed);
        Ok(label)
    }

    fn suggest_now(
        &self,
        document: &Document,
        page_index: u32,
    ) -> Result<Option<Suggestion>, RenderError> {
        self.suggest_calls.fetch_add(1, Ordering::Relaxed);
        let inspection = self.inspect_now(document)?;
        let page = inspection.page(page_index)?;
        let configured = (document.media_type() == MediaType::Pdf)
            .then(|| self.pages.get(page_index as usize))
            .flatten();
        if let Some(error) = configured.and_then(|p| p.suggest_error.clone()) {
            return Err(error);
        }
        let found = configured.and_then(|p| {
            p.outline
                .map(|rect| (rect, SuggestionReason::LabelOutline))
                .or_else(|| {
                    p.content
                        .map(|rect| (rect, SuggestionReason::ContentBounds))
                })
        });
        if let Some((rect, reason)) = found {
            return Ok(Some(Suggestion {
                crop: Crop::new(page_index, rect, Rotation::Upright)?,
                reason,
            }));
        }
        let rotation = if page.size.is_landscape() {
            Rotation::Clockwise90
        } else {
            Rotation::Upright
        };
        Ok(Some(Suggestion {
            crop: Crop::fit(page_index, page.size, rotation),
            reason: SuggestionReason::WholePage,
        }))
    }
}

fn image_page(bytes: &Bytes) -> Result<PageInfo, RenderError> {
    let (width, height) = image::ImageReader::new(Cursor::new(bytes.as_ref()))
        .with_guessed_format()
        .map_err(|_| RenderError::Unreadable)?
        .into_dimensions()
        .map_err(|_| RenderError::Unreadable)?;
    if width.max(height) > MAX_IMAGE_SIDE_PX
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(RenderError::PageTooLarge(format!(
            "the image is {width} x {height} pixels"
        )));
    }
    Ok(PageInfo {
        index: 0,
        size: Size::of_image(width, height),
        text: String::new(),
        source_pixels: Some(PixelSize { width, height }),
    })
}

impl Renderer for FakeRenderer {
    fn inspect<'a>(&'a self, document: &'a Document) -> RenderFuture<'a, Inspection> {
        Box::pin(std::future::ready(self.inspect_now(document)))
    }

    fn page_preview<'a>(
        &'a self,
        document: &'a Document,
        page_index: u32,
        max_px: u32,
    ) -> RenderFuture<'a, PagePreview> {
        Box::pin(std::future::ready(
            self.preview_now(document, page_index, max_px),
        ))
    }

    fn render_label<'a>(
        &'a self,
        document: &'a Document,
        crop: &'a Crop,
    ) -> RenderFuture<'a, LabelBitmap> {
        Box::pin(std::future::ready(self.label_now(document, crop)))
    }

    fn suggest_crop<'a>(
        &'a self,
        document: &'a Document,
        page_index: u32,
    ) -> RenderFuture<'a, Option<Suggestion>> {
        Box::pin(std::future::ready(self.suggest_now(document, page_index)))
    }
}

#[cfg(test)]
mod tests {
    use std::task::{Context, Poll, Waker};

    use super::*;
    use crate::Warning;
    use crate::geometry::Rect;

    /// The fake's futures are ready at once.
    fn now<T>(mut future: RenderFuture<'_, T>) -> Result<T, RenderError> {
        let mut cx = Context::from_waker(Waker::noop());
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(result) => result,
            Poll::Pending => panic!("the fake renderer never waits"),
        }
    }

    fn pdf() -> Document {
        Document::new(Bytes::from_static(b"%PDF-1.7\n"), MediaType::Pdf).unwrap()
    }

    #[test]
    fn inspects_configured_pages() {
        let fake = FakeRenderer::new().with_pdf_pages(vec![
            FakePage::new(FakeRenderer::A4, "Zalando retour"),
            FakePage::new(Size::new(842.0, 595.0), ""),
        ]);
        let inspection = now(fake.inspect(&pdf())).unwrap();
        assert_eq!(inspection.pages.len(), 2);
        assert_eq!(inspection.pages[0].text, "Zalando retour");
        assert!(matches!(
            inspection.page(2),
            Err(RenderError::NoSuchPage {
                page_index: 2,
                pages: 2
            })
        ));
        let suggestion = now(fake.suggest_crop(&pdf(), 1)).unwrap().unwrap();
        assert_eq!(suggestion.crop.rotation(), Rotation::Clockwise90);
    }

    #[test]
    fn pages_say_where_their_label_is_or_fail() {
        let content = Rect::new(40.0, 40.0, 288.0, 432.0);
        let outline = Rect::new(10.0, 10.0, 200.0, 300.0);
        let fake = FakeRenderer::new().with_pdf_pages(vec![
            FakePage::new(FakeRenderer::A4, "").with_content(content),
            FakePage::new(FakeRenderer::A4, "")
                .with_content(content)
                .with_outline(outline),
            FakePage::new(FakeRenderer::A4, "")
                .with_suggest_error(RenderError::Timeout { seconds: 20 }),
        ]);
        let first = now(fake.suggest_crop(&pdf(), 0)).unwrap().unwrap();
        assert_eq!(first.reason, SuggestionReason::ContentBounds);
        assert_eq!(first.crop.rect(), content);
        let second = now(fake.suggest_crop(&pdf(), 1)).unwrap().unwrap();
        assert_eq!(second.reason, SuggestionReason::LabelOutline);
        assert_eq!(
            now(fake.suggest_crop(&pdf(), 2)),
            Err(RenderError::Timeout { seconds: 20 })
        );
        // The failing page still inspects and renders.
        let crop = Crop::fit(2, FakeRenderer::A4, Rotation::Upright);
        assert!(now(fake.render_label(&pdf(), &crop)).is_ok());
        assert_eq!(fake.suggest_calls(), 3);
    }

    #[test]
    fn label_at_actual_size_samples_the_checkerboard() {
        let fake = FakeRenderer::new();
        // Frame at the page's top-left corner, 100 %: label dot (0, 0)
        // samples page point (0.18, 0.18), a white square; the square at
        // x 36..72 pt is black, and dot 101's centre is at exactly 36 pt.
        let crop = Crop::new(0, Rect::new(0.0, 0.0, 288.0, 432.0), Rotation::Upright).unwrap();
        let label = now(fake.render_label(&pdf(), &crop)).unwrap();
        assert!(!label.is_black(0, 0));
        assert!(!label.is_black(100, 0));
        assert!(label.is_black(101, 0));
        assert!(label.warnings().is_empty());
        assert_eq!(fake.label_renders(), 1);

        // Turned 90 degrees: label dot (0, 0) samples the frame's
        // bottom-left, page (0.18, 287.8): squares 0 + 7, black.
        let sideways =
            Crop::new(0, Rect::new(0.0, 0.0, 432.0, 288.0), Rotation::Clockwise90).unwrap();
        let label = now(fake.render_label(&pdf(), &sideways)).unwrap();
        assert!(label.is_black(0, 0));
        let (px, py) = sideways.dot_to_page(0, 0);
        assert!(
            (px - 0.177).abs() < 0.001 && (py - 287.82).abs() < 0.01,
            "({px}, {py})"
        );
    }

    #[test]
    fn small_scale_and_failures() {
        let fake = FakeRenderer::new();
        let crop = Crop::fit(0, FakeRenderer::A4, Rotation::Upright);
        let label = now(fake.render_label(&pdf(), &crop)).unwrap();
        assert!(matches!(
            label.warnings(),
            [Warning::SmallerThanActualSize { .. }]
        ));
        let failing = FakeRenderer::failing(RenderError::Encrypted);
        assert_eq!(now(failing.inspect(&pdf())), Err(RenderError::Encrypted));
    }

    #[test]
    fn previews_have_the_page_aspect() {
        let fake = FakeRenderer::new();
        let preview = now(fake.page_preview(&pdf(), 0, 600)).unwrap();
        assert_eq!((preview.width_px, preview.height_px), (424, 600));
        let decoded = image::load_from_memory(&preview.png).unwrap();
        assert_eq!(decoded.width(), 424);
    }

    #[test]
    fn images_are_one_page_of_their_pixel_size() {
        let mut png = Cursor::new(Vec::new());
        PngEncoder::new(&mut png)
            .write_image(
                &vec![255_u8; 812 * 1218],
                812,
                1218,
                image::ExtendedColorType::L8,
            )
            .unwrap();
        let document = Document::new(Bytes::from(png.into_inner()), MediaType::Png).unwrap();
        let fake = FakeRenderer::new();
        let inspection = now(fake.inspect(&document)).unwrap();
        let page = &inspection.pages[0];
        assert_eq!(
            page.source_pixels,
            Some(PixelSize {
                width: 812,
                height: 1218
            })
        );
        assert!((page.size.width - 288.0).abs() < 1e-9);
        let crop = now(fake.suggest_crop(&document, 0)).unwrap().unwrap().crop;
        assert!((crop.scale_percent() - 100.0).abs() < 1e-9);
        let label = now(fake.render_label(&document, &crop)).unwrap();
        assert!(label.warnings().is_empty());
    }
}
