//! The worker's pdfium side: one request on one document. Runs only in the
//! child process ([`crate::worker`]), after the sandbox is up.
//!
//! Crop space is what pdfium calls the page's display space: the CropBox
//! (or MediaBox) after `/Rotate`, in points, origin top-left, y down.
//! `FPDF_RenderPageBitmapWithMatrix` starts from exactly that mapping
//! (`CPDF_Page::GetDisplayMatrix`) and applies our matrix after it, so the
//! matrices below map crop space straight to bitmap pixels.

use pdfium_render::prelude::{
    PdfBitmapFormat, PdfColor, PdfDocument, PdfPage, PdfRenderConfig, Pdfium, PdfiumError,
    PdfiumInternalError,
};

use crate::error::RenderError;
use crate::geometry::{Crop, Rotation, Size};
use crate::limits::{
    BYTES_PER_ROW, FRAME_WIDTH_PT, LABEL_DPI, LABEL_HEIGHT_DOTS, LABEL_WIDTH_DOTS,
    MAX_PAGE_SIDE_PT, MAX_PAGES, MAX_TEXT_CHARS_PER_PAGE, PACKED_LEN, THRESHOLD,
};
use crate::protocol::{Request, Response, WirePage, WireSuggestion};
use crate::raster;
use crate::suggest::{self, PageRaster};

/// Pixels per point for the suggestion's page rendering (108 dpi: thin cut
/// lines stay visible), lowered so the longest side is at most
/// [`SUGGEST_MAX_PX`].
const SUGGEST_PIXELS_PER_POINT: f64 = 1.5;
/// See [`SUGGEST_PIXELS_PER_POINT`].
const SUGGEST_MAX_PX: f64 = 1600.0;

/// Answers one request: the response header and its payload.
pub(crate) fn handle(pdfium: &Pdfium, request: &Request, bytes: Vec<u8>) -> (Response, Vec<u8>) {
    match run(pdfium, request, bytes) {
        Ok(answer) => answer,
        Err(error) => (
            Response::Failed {
                error: error.into(),
            },
            Vec::new(),
        ),
    }
}

fn run(
    pdfium: &Pdfium,
    request: &Request,
    bytes: Vec<u8>,
) -> Result<(Response, Vec<u8>), RenderError> {
    let document = pdfium
        .load_pdf_from_byte_vec(bytes, None)
        .map_err(load_error)?;
    let pages = page_count(&document)?;
    match *request {
        Request::Inspect => {
            let mut out = Vec::with_capacity(pages as usize);
            for index in 0..pages {
                let page = page(&document, index, pages)?;
                let size = page_size(&page, index)?;
                out.push(WirePage {
                    index,
                    width: size.width,
                    height: size.height,
                    text: page_text(&page),
                });
            }
            Ok((Response::Inspected { pages: out }, Vec::new()))
        }
        Request::Preview { page_index, max_px } => {
            let page = page(&document, page_index, pages)?;
            let size = page_size(&page, page_index)?;
            let (width, height, scale) = crate::preview_size(size, max_px);
            let rgba = render(
                &page,
                width,
                height,
                [scale, 0.0, 0.0, scale, 0.0, 0.0],
                true,
            )?;
            let rgb =
                raster::rgba_to_rgb(&rgba.bytes, rgba.width, rgba.height, rgba.stride, false)?;
            let png = raster::encode_png(&rgb, width, height, image::ExtendedColorType::Rgb8)?;
            Ok((
                Response::Preview {
                    width_px: width,
                    height_px: height,
                    pixels_per_point: scale,
                },
                png,
            ))
        }
        Request::Label {
            page_index,
            rect,
            rotation,
        } => {
            let crop = Crop::new(page_index, rect, rotation)?;
            let page = page(&document, page_index, pages)?;
            let size = page_size(&page, page_index)?;
            crop.check_page(size)?;
            let packed = render_label(&page, &crop)?;
            Ok((
                Response::Label {
                    page_width: size.width,
                    page_height: size.height,
                },
                packed,
            ))
        }
        Request::Suggest { page_index } => {
            let page = page(&document, page_index, pages)?;
            let size = page_size(&page, page_index)?;
            let longest = size.width.max(size.height);
            let scale = SUGGEST_PIXELS_PER_POINT.min(SUGGEST_MAX_PX / longest);
            let width = crate::geometry::round_u32(size.width * scale).max(1);
            let height = crate::geometry::round_u32(size.height * scale).max(1);
            let rgba = render(
                &page,
                width,
                height,
                [scale, 0.0, 0.0, scale, 0.0, 0.0],
                true,
            )?;
            let gray =
                raster::rgba_to_gray(&rgba.bytes, rgba.width, rgba.height, rgba.stride, false)?;
            let raster = PageRaster {
                gray: &gray,
                width: rgba.width,
                height: rgba.height,
                pixels_per_point: scale,
            };
            let suggestion = suggest::suggest(&raster, size, page_index).map(|s| WireSuggestion {
                page_index,
                rect: s.crop.rect(),
                rotation: s.crop.rotation(),
                reason: s.reason,
            });
            Ok((Response::Suggested { suggestion }, Vec::new()))
        }
    }
}

/// The label's packed dots: the frame rendered straight at 203 dpi (the
/// matrix of render.md, "Geometry"), path and text anti-aliasing off so
/// bar edges stay hard, thresholded without dithering.
fn render_label(page: &PdfPage<'_>, crop: &Crop) -> Result<Vec<u8>, RenderError> {
    let rgba = render(
        page,
        LABEL_WIDTH_DOTS,
        LABEL_HEIGHT_DOTS,
        label_matrix(crop),
        false,
    )?;
    let gray = raster::rgba_to_gray(&rgba.bytes, rgba.width, rgba.height, rgba.stride, false)?;
    let mut packed = vec![0_u8; PACKED_LEN];
    for (y, row) in gray.chunks_exact(LABEL_WIDTH_DOTS as usize).enumerate() {
        let out = &mut packed[y * BYTES_PER_ROW..(y + 1) * BYTES_PER_ROW];
        for (x, value) in row.iter().enumerate() {
            if *value < THRESHOLD {
                out[x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    // The parent builds the LabelBitmap (PNG, blank check) from these bytes.
    Ok(packed)
}

/// Crop space to label dots, as pdfium's `(a, b, c, d, e, f)`
/// (`x' = a x + c y + e`, `y' = b x + d y + f`): the inverse of
/// [`Crop::dot_to_page`] without the half-dot (pdfium samples pixel
/// centres itself). `s` is dots per crop-space point.
pub(crate) fn label_matrix(crop: &Crop) -> [f64; 6] {
    let rect = crop.rect();
    let s = f64::from(LABEL_DPI) / 72.0 * FRAME_WIDTH_PT / crop.short_side();
    let (w, h) = (f64::from(LABEL_WIDTH_DOTS), f64::from(LABEL_HEIGHT_DOTS));
    let (x, y) = (rect.x, rect.y);
    match crop.rotation() {
        // dot = (s (px - x), s (py - y))
        Rotation::Upright => [s, 0.0, 0.0, s, -s * x, -s * y],
        // dot = (w - s (py - y), s (px - x))
        Rotation::Clockwise90 => [0.0, s, -s, 0.0, w + s * y, -s * x],
        // dot = (w - s (px - x), h - s (py - y))
        Rotation::UpsideDown => [-s, 0.0, 0.0, -s, w + s * x, h + s * y],
        // dot = (s (py - y), h - s (px - x))
        Rotation::Clockwise270 => [0.0, -s, s, 0.0, -s * y, h + s * x],
    }
}

struct Rendered {
    bytes: Vec<u8>,
    width: usize,
    height: usize,
    stride: usize,
}

/// Renders the page onto white with `matrix` (crop space to pixels) into a
/// `width` x `height` RGBA bitmap: annotations and print-only content
/// included. `smooth` false turns off anti-aliasing of paths and text;
/// images are always smoothed (a 300 dpi barcode image reduced to 203 dpi
/// keeps its thin bars as gray instead of losing them to point sampling).
fn render(
    page: &PdfPage<'_>,
    width: u32,
    height: u32,
    matrix: [f64; 6],
    smooth: bool,
) -> Result<Rendered, RenderError> {
    let [a, b, c, d, e, f] = matrix.map(to_f32);
    let pixels_w = i32::try_from(width).map_err(|_| internal("bitmap too wide"))?;
    let pixels_h = i32::try_from(height).map_err(|_| internal("bitmap too high"))?;
    let config = PdfRenderConfig::new()
        .set_fixed_size(pixels_w, pixels_h)
        .set_format(PdfBitmapFormat::BGRA)
        .set_reverse_byte_order(true)
        .clear_before_rendering(true)
        .set_clear_color(PdfColor::WHITE)
        .render_annotations(true)
        .render_form_data(false)
        .use_print_quality(true)
        .set_text_smoothing(smooth)
        .set_path_smoothing(smooth)
        .set_image_smoothing(true)
        .transform(a, b, c, d, e, f)
        .map_err(|err| internal(&format!("render matrix: {err:?}")))?;
    let bitmap = page
        .render_with_config(&config)
        .map_err(|err| internal(&format!("rendering failed: {err:?}")))?;
    let bytes = bitmap.as_raw_bytes();
    let (width, height) = (width as usize, height as usize);
    let stride = bytes.len().checked_div(height).unwrap_or(0);
    if stride < width * 4 {
        return Err(internal("the rendered bitmap is too small"));
    }
    Ok(Rendered {
        bytes,
        width,
        height,
        stride,
    })
}

fn page_count(document: &PdfDocument<'_>) -> Result<u32, RenderError> {
    let pages = u32::try_from(document.pages().len()).map_err(|_| RenderError::Unreadable)?;
    if pages == 0 {
        return Err(RenderError::Unreadable);
    }
    if pages > MAX_PAGES {
        return Err(RenderError::TooManyPages {
            pages,
            max: MAX_PAGES,
        });
    }
    Ok(pages)
}

fn page<'a>(
    document: &PdfDocument<'a>,
    page_index: u32,
    pages: u32,
) -> Result<PdfPage<'a>, RenderError> {
    let no_such_page = RenderError::NoSuchPage { page_index, pages };
    if page_index >= pages {
        return Err(no_such_page);
    }
    let index = i32::try_from(page_index).map_err(|_| no_such_page.clone())?;
    document.pages().get(index).map_err(|err| match err {
        PdfiumError::PageIndexOutOfBounds => no_such_page,
        _ => RenderError::Unreadable,
    })
}

/// The crop-space size (pdfium reports it after `/Rotate`), checked.
fn page_size(page: &PdfPage<'_>, index: u32) -> Result<Size, RenderError> {
    let width = round_points(page.width().value);
    let height = round_points(page.height().value);
    if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
        return Err(RenderError::Unreadable);
    }
    if width.max(height) > MAX_PAGE_SIDE_PT {
        return Err(RenderError::PageTooLarge(format!(
            "page {index} is {width} x {height} pt; at most {MAX_PAGE_SIDE_PT} pt a side"
        )));
    }
    Ok(Size::new(width, height))
}

/// Points to f64, to a thousandth (pdfium works in f32).
fn round_points(value: f32) -> f64 {
    (f64::from(value) * 1000.0).round() / 1000.0
}

/// The page's text in pdfium's order: line breaks as `\n`, other control
/// characters dropped, at most [`MAX_TEXT_CHARS_PER_PAGE`] characters.
fn page_text(page: &PdfPage<'_>) -> String {
    let Ok(text) = page.text() else {
        return String::new();
    };
    clean_text(&text.all())
}

pub(crate) fn clean_text(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .chars()
        .map(|c| if c == '\r' { '\n' } else { c })
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .take(MAX_TEXT_CHARS_PER_PAGE)
        .collect()
}

fn load_error(error: PdfiumError) -> RenderError {
    match error {
        PdfiumError::PdfiumLibraryInternalError(
            PdfiumInternalError::PasswordError | PdfiumInternalError::SecurityError,
        ) => RenderError::Encrypted,
        _ => RenderError::Unreadable,
    }
}

fn internal(message: &str) -> RenderError {
    RenderError::Internal(message.to_owned())
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "pdfium takes f32 matrices; page coordinates are at most 14 400 pt"
)]
fn to_f32(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Rect;

    /// Applies a pdfium matrix to a point.
    fn apply(m: [f64; 6], x: f64, y: f64) -> (f64, f64) {
        (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
    }

    #[test]
    fn the_matrix_inverts_dot_to_page() {
        for rotation in Rotation::ALL {
            let rect = if rotation.is_sideways() {
                Rect::new(37.0, 51.5, 450.0, 300.0)
            } else {
                Rect::new(37.0, 51.5, 300.0, 450.0)
            };
            let crop = Crop::new(1, rect, rotation).unwrap();
            let m = label_matrix(&crop);
            for (x, y) in [(0, 0), (811, 0), (0, 1217), (811, 1217), (400, 600)] {
                let (px, py) = crop.dot_to_page(x, y);
                let (dx, dy) = apply(m, px, py);
                assert!(
                    (dx - (f64::from(x) + 0.5)).abs() < 1e-9
                        && (dy - (f64::from(y) + 0.5)).abs() < 1e-9,
                    "{rotation:?} dot ({x}, {y}) -> ({dx}, {dy})"
                );
            }
        }
    }

    #[test]
    fn text_is_cleaned_and_cut() {
        assert_eq!(clean_text("a\r\nb\rc\u{2}d"), "a\nb\ncd");
        let long = "x".repeat(MAX_TEXT_CHARS_PER_PAGE + 10);
        assert_eq!(clean_text(&long).chars().count(), MAX_TEXT_CHARS_PER_PAGE);
    }
}
