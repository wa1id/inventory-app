//! Pixel work shared by both renderers' sides: decoding PNG and JPEG labels
//! (EXIF orientation, transparency on white, size limits), sampling an
//! image through a [`Crop`] onto the 812 x 1218 dots, RGBA to gray, and PNG
//! encoding. Full decodes run in the worker process only
//! ([`crate::picture`]); the parent reads image headers ([`image_size`])
//! and the fake renderer uses the rest in tests.
//!
//! **Memory.** The worker runs under [`MEMORY_LIMIT_BYTES`] of address
//! space, so the work is laid out to fit there for every accepted image:
//! the header check refuses an image whose decoding needs more than
//! [`MAX_DECODE_ALLOC`] (its pixels, and a progressive JPEG's coefficients)
//! before anything is decoded, here and in the parent; and no step makes a
//! second full-size copy. A preview is shrunk first (whole-pixel averaging,
//! no float buffer) and turned upright after; a label is made gray first
//! (one byte a pixel) and turned upright after. At most one full-size
//! picture and a small one exist at a time.
//!
//! [`MEMORY_LIMIT_BYTES`]: crate::limits::MEMORY_LIMIT_BYTES

use std::io::Cursor;

use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{
    DynamicImage, GrayImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits, RgbImage,
};

use crate::error::RenderError;
use crate::geometry::{Crop, Size};
use crate::limits::{
    BYTES_PER_ROW, IMAGE_POINTS_PER_PIXEL, LABEL_HEIGHT_DOTS, LABEL_WIDTH_DOTS,
    MAX_IMAGE_DECODE_BYTES, MAX_IMAGE_PIXELS, MAX_IMAGE_SIDE_PX, PACKED_LEN, THRESHOLD,
};
use crate::{PixelSize, preview_size};

/// Memory decoding one image may take (a 50 MP RGBA image is 200 MB).
const MAX_DECODE_ALLOC: u64 = MAX_IMAGE_DECODE_BYTES;

/// At most this many source pixels per axis are averaged into one dot.
const MAX_SAMPLES_PER_AXIS: i64 = 16;

/// sRGB luma weights out of 10 000, as `image`'s `to_luma8` (so a PDF and
/// an image of the same picture threshold alike, and like the kernel's
/// printing path).
const LUMA: [u32; 3] = [2126, 7152, 722];

/// A decoded label image as stored, and the EXIF orientation that turns it
/// upright (applied later, on a smaller picture: see the module notes).
#[derive(Debug)]
pub(crate) struct Decoded {
    pub image: DynamicImage,
    pub orientation: Orientation,
}

impl Decoded {
    /// Its crop-space page size (upright).
    pub fn page_size(&self) -> Size {
        let (width, height) = upright(self.image.width(), self.image.height(), self.orientation);
        Size::of_image(width, height)
    }
}

/// The pixel size after EXIF orientation, from the header (no pixels are
/// decoded). Refuses images beyond the limits, also those whose decoding
/// would not fit the worker's memory.
pub(crate) fn image_size(bytes: &[u8]) -> Result<PixelSize, RenderError> {
    let mut decoder = reader(bytes)?.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    check_memory(decoder.total_bytes(), bytes)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let (width, height) = upright(width, height, orientation);
    Ok(PixelSize { width, height })
}

/// Decodes the whole image (not yet turned upright).
pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded, RenderError> {
    let mut decoder = reader(bytes)?.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    check_memory(decoder.total_bytes(), bytes)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    Ok(Decoded { image, orientation })
}

/// The image upright, as gray values: made gray first (one byte a pixel,
/// the full-size picture dropped), then turned, so the turn copies the
/// small buffer and never the decoded one.
pub(crate) fn upright_gray(decoded: Decoded) -> GrayImage {
    let Decoded { image, orientation } = decoded;
    let gray = to_gray(image);
    if orientation == Orientation::NoTransforms {
        return gray;
    }
    let mut turned = DynamicImage::ImageLuma8(gray);
    turned.apply_orientation(orientation);
    turned.into_luma8()
}

/// The image as gray values, transparency flattened onto white. Takes the
/// image so a gray one is not copied, and at most one full-size buffer
/// besides it exists at a time.
pub(crate) fn to_gray(image: DynamicImage) -> GrayImage {
    match image {
        DynamicImage::ImageLuma8(gray) => gray,
        DynamicImage::ImageLumaA8(gray_alpha) => {
            let (width, height) = gray_alpha.dimensions();
            let flat: Vec<u8> = gray_alpha
                .pixels()
                .map(|p| on_white(p.0[0], p.0[1]))
                .collect();
            drop(gray_alpha);
            GrayImage::from_raw(width, height, flat).unwrap_or_else(|| GrayImage::new(0, 0))
        }
        image if !image.color().has_alpha() => image.to_luma8(),
        image => {
            let (width, height) = (image.width(), image.height());
            let mut out = GrayImage::new(width, height);
            // Row by row through RGBA, so no second full-size RGBA copy.
            for y in 0..height {
                for x in 0..width {
                    let [r, g, b, a] = image::GenericImageView::get_pixel(&image, x, y).0;
                    out.put_pixel(x, y, image::Luma([on_white(luma(r, g, b), a)]));
                }
            }
            out
        }
    }
}

/// The image as RGB, transparency flattened onto white.
pub(crate) fn to_rgb(image: &DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let rgba = image.to_rgba8();
    let mut out = RgbImage::new(rgba.width(), rgba.height());
    for (pixel, source) in out.pixels_mut().zip(rgba.pixels()) {
        let [r, g, b, a] = source.0;
        pixel.0 = [on_white(r, a), on_white(g, a), on_white(b, a)];
    }
    out
}

/// Gray label dots (812 x 1218, row by row) as 1-bit rows: black below
/// [`THRESHOLD`], no dithering. What the worker sends back.
pub(crate) fn pack(gray: &[u8]) -> Vec<u8> {
    let mut packed = vec![0_u8; PACKED_LEN];
    for (y, row) in gray.chunks_exact(LABEL_WIDTH_DOTS as usize).enumerate() {
        let Some(out) = packed.get_mut(y * BYTES_PER_ROW..(y + 1) * BYTES_PER_ROW) else {
            break;
        };
        for (x, value) in row.iter().enumerate() {
            if *value < THRESHOLD {
                out[x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    packed
}

/// The 812 x 1218 gray dots of `crop` on an upright image: each dot
/// samples the source at its centre (bilinear when the image is enlarged,
/// the average of the source pixels under the dot when it is reduced, so
/// thin bars of a large photo are not skipped). White outside the image.
pub(crate) fn sample_label(gray: &GrayImage, crop: &Crop) -> Vec<u8> {
    let (width, height) = (LABEL_WIDTH_DOTS, LABEL_HEIGHT_DOTS);
    let mut out = Vec::with_capacity(width as usize * height as usize);
    // One dot is `k` source pixels wide (k = short side / 288 pt, and one
    // pixel is 72/203 pt, exactly the size of a dot at 100 %).
    let footprint = crop.short_side() / crate::limits::FRAME_WIDTH_PT;
    for y in 0..height {
        for x in 0..width {
            let (px, py) = crop.dot_to_page(x, y);
            let (sx, sy) = (px / IMAGE_POINTS_PER_PIXEL, py / IMAGE_POINTS_PER_PIXEL);
            out.push(if footprint > 1.0 {
                box_average(gray, sx, sy, footprint)
            } else {
                bilinear(gray, sx, sy)
            });
        }
    }
    out
}

/// An RGB PNG of the whole image scaled to the preview size, and its
/// pixels per crop-space point. Scales first (in the stored axes), then
/// turns upright and flattens transparency on the small picture: no
/// full-size copy of any kind. A picture more than twice the preview is
/// shrunk by averaging whole pixels (no buffer besides the result);
/// a smaller one gets the triangle filter, whose float buffer (source
/// width x preview height x 16 bytes) is then at most 128 MiB.
pub(crate) fn image_preview(
    decoded: Decoded,
    max_px: u32,
) -> Result<(Vec<u8>, u32, u32, f64), RenderError> {
    let page = decoded.page_size();
    let (width, height, _) = preview_size(page, max_px);
    let Decoded { image, orientation } = decoded;
    let (stored_width, stored_height) = upright(width, height, orientation);
    let longest = image.width().max(image.height());
    let mut scaled = if u64::from(longest) > 2 * u64::from(width.max(height)) {
        image.thumbnail_exact(stored_width, stored_height)
    } else {
        image.resize_exact(stored_width, stored_height, FilterType::Triangle)
    };
    drop(image);
    scaled.apply_orientation(orientation);
    let rgb = to_rgb(&scaled);
    drop(scaled);
    let png = encode_png(rgb.as_raw(), width, height, image::ExtendedColorType::Rgb8)?;
    Ok((png, width, height, f64::from(width) / page.width))
}

/// RGBA (or BGRA when `bgra`) rows with `stride` bytes per row to gray
/// values (alpha ignored: pdfium renders onto an opaque white page).
pub(crate) fn rgba_to_gray(
    bytes: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    bgra: bool,
) -> Result<Vec<u8>, RenderError> {
    if stride < width * 4 || bytes.len() < stride * height {
        return Err(RenderError::Internal(
            "the rendered bitmap has an unexpected size".to_owned(),
        ));
    }
    let mut gray = Vec::with_capacity(width * height);
    for row in bytes.chunks_exact(stride).take(height) {
        for pixel in row[..width * 4].chunks_exact(4) {
            let (r, g, b) = if bgra {
                (pixel[2], pixel[1], pixel[0])
            } else {
                (pixel[0], pixel[1], pixel[2])
            };
            gray.push(luma(r, g, b));
        }
    }
    Ok(gray)
}

/// RGBA (or BGRA) rows to tightly packed RGB.
pub(crate) fn rgba_to_rgb(
    bytes: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    bgra: bool,
) -> Result<Vec<u8>, RenderError> {
    if stride < width * 4 || bytes.len() < stride * height {
        return Err(RenderError::Internal(
            "the rendered bitmap has an unexpected size".to_owned(),
        ));
    }
    let mut rgb = Vec::with_capacity(width * height * 3);
    for row in bytes.chunks_exact(stride).take(height) {
        for pixel in row[..width * 4].chunks_exact(4) {
            if bgra {
                rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
            } else {
                rgb.extend_from_slice(&pixel[..3]);
            }
        }
    }
    Ok(rgb)
}

/// A PNG of raw pixels.
pub(crate) fn encode_png(
    pixels: &[u8],
    width: u32,
    height: u32,
    color: image::ExtendedColorType,
) -> Result<Vec<u8>, RenderError> {
    let mut out = Cursor::new(Vec::new());
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, PngFilter::Adaptive)
        .write_image(pixels, width, height, color)
        .map_err(|err| RenderError::Internal(format!("PNG encoding failed: {err}")))?;
    Ok(out.into_inner())
}

/// sRGB luma, rounded.
pub(crate) fn luma(r: u8, g: u8, b: u8) -> u8 {
    let sum = LUMA[0] * u32::from(r) + LUMA[1] * u32::from(g) + LUMA[2] * u32::from(b);
    u8::try_from((sum + 5000) / 10_000).unwrap_or(u8::MAX)
}

fn reader(bytes: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>, RenderError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| RenderError::Unreadable)?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return Err(RenderError::UnsupportedType(
            "only PNG and JPEG images can be labels".to_owned(),
        ));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE_PX);
    limits.max_image_height = Some(MAX_IMAGE_SIDE_PX);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    Ok(reader)
}

/// Refuses an image whose decoding needs more than [`MAX_DECODE_ALLOC`]:
/// its decoded pixels (`pixel_bytes`, from the header) plus, for a
/// progressive JPEG, the coefficients the decoder keeps for the whole image
/// until the last scan. A baseline JPEG and a PNG decode row by row.
fn check_memory(pixel_bytes: u64, bytes: &[u8]) -> Result<(), RenderError> {
    let needed = pixel_bytes.saturating_add(progressive_jpeg_bytes(bytes).unwrap_or(0));
    if needed > MAX_DECODE_ALLOC {
        return Err(RenderError::PageTooLarge(format!(
            "decoding the image takes {} MiB; at most {} MiB fit",
            needed.div_ceil(1024 * 1024),
            MAX_DECODE_ALLOC / (1024 * 1024)
        )));
    }
    Ok(())
}

/// The coefficient memory of a progressive JPEG (2 bytes a sample, every
/// component padded to whole blocks of its MCUs, as `zune-jpeg` keeps
/// them), from its frame header. `None`: not a progressive JPEG, or no
/// readable frame header (the decoder then refuses it itself).
fn progressive_jpeg_bytes(bytes: &[u8]) -> Option<u64> {
    let frame = jpeg_frame(bytes)?;
    if !frame.progressive {
        return None;
    }
    let h_max = u64::from(frame.sampling.iter().map(|s| s.0).max()?.max(1));
    let v_max = u64::from(frame.sampling.iter().map(|s| s.1).max()?.max(1));
    let mcu_wide = u64::from(frame.width).div_ceil(8 * h_max);
    let mcu_high = u64::from(frame.height).div_ceil(8 * v_max);
    Some(
        frame
            .sampling
            .iter()
            .map(|&(h, v)| mcu_wide * mcu_high * 64 * u64::from(h) * u64::from(v) * 2)
            .sum(),
    )
}

/// What a JPEG's frame header (SOFn) says.
struct JpegFrame {
    progressive: bool,
    width: u16,
    height: u16,
    /// Horizontal and vertical sampling factor of each component.
    sampling: Vec<(u8, u8)>,
}

/// The first frame header of a JPEG, walking its marker segments.
fn jpeg_frame(bytes: &[u8]) -> Option<JpegFrame> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2;
    loop {
        // Fill bytes (0xFF) may come before a marker.
        while bytes.get(at) == Some(&0xFF) && bytes.get(at + 1) == Some(&0xFF) {
            at += 1;
        }
        if bytes.get(at) != Some(&0xFF) {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        at += 2;
        match marker {
            // Markers without a length.
            0x01 | 0xD0..=0xD8 => continue,
            // End of image, or the scan data before any frame header.
            0xD9 | 0xDA => return None,
            _ => {}
        }
        let length = usize::from(u16::from_be_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]));
        let segment = bytes.get(at + 2..at + length.max(2))?;
        // SOF0-SOF15, except DHT (C4), JPG (C8) and DAC (CC).
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let height = u16::from_be_bytes([*segment.get(1)?, *segment.get(2)?]);
            let width = u16::from_be_bytes([*segment.get(3)?, *segment.get(4)?]);
            let components = usize::from(*segment.get(5)?);
            let mut sampling = Vec::with_capacity(components);
            for c in 0..components {
                let factors = *segment.get(6 + 3 * c + 1)?;
                sampling.push((factors >> 4, factors & 0x0F));
            }
            return Some(JpegFrame {
                progressive: matches!(marker, 0xC2 | 0xC6 | 0xCA | 0xCE),
                width,
                height,
                sampling,
            });
        }
        at += length;
    }
}

/// `(width, height)` of a stored picture once `orientation` is applied
/// (and back: the turn is its own inverse for the sizes).
fn upright(width: u32, height: u32, orientation: Orientation) -> (u32, u32) {
    if swaps_axes(orientation) {
        (height, width)
    } else {
        (width, height)
    }
}

fn check_size(width: u32, height: u32) -> Result<(), RenderError> {
    if width == 0 || height == 0 {
        return Err(RenderError::Unreadable);
    }
    if width.max(height) > MAX_IMAGE_SIDE_PX
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(RenderError::PageTooLarge(format!(
            "the image is {width} x {height} pixels"
        )));
    }
    Ok(())
}

fn decode_error(err: image::ImageError) -> RenderError {
    match err {
        image::ImageError::Limits(_) => {
            RenderError::PageTooLarge("the image exceeds the decoding limits".to_owned())
        }
        image::ImageError::Unsupported(_) => {
            RenderError::UnsupportedType("this kind of PNG or JPEG is not supported".to_owned())
        }
        _ => RenderError::Unreadable,
    }
}

fn swaps_axes(orientation: Orientation) -> bool {
    matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    )
}

fn on_white(value: u8, alpha: u8) -> u8 {
    let (value, alpha) = (u32::from(value), u32::from(alpha));
    u8::try_from((value * alpha + 255 * (255 - alpha) + 127) / 255).unwrap_or(u8::MAX)
}

/// The gray value of pixel `(x, y)`, white outside the image.
fn pixel(gray: &GrayImage, x: i64, y: i64) -> u32 {
    match (u32::try_from(x), u32::try_from(y)) {
        (Ok(x), Ok(y)) if x < gray.width() && y < gray.height() => {
            u32::from(gray.get_pixel(x, y).0[0])
        }
        _ => 255,
    }
}

/// Bilinear interpolation at source point `(sx, sy)` (pixel `i` covers
/// `i..i + 1`, its centre is `i + 0.5`).
fn bilinear(gray: &GrayImage, sx: f64, sy: f64) -> u8 {
    let (fx, fy) = (sx - 0.5, sy - 0.5);
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let (x0, y0) = (to_i64(x0), to_i64(y0));
    let p = |dx: i64, dy: i64| f64::from(pixel(gray, x0 + dx, y0 + dy));
    let top = p(0, 0) * (1.0 - tx) + p(1, 0) * tx;
    let bottom = p(0, 1) * (1.0 - tx) + p(1, 1) * tx;
    clamp_u8(top * (1.0 - ty) + bottom * ty)
}

/// The mean of the source pixels under a dot of `footprint` pixels centred
/// on `(sx, sy)`, sampling at most [`MAX_SAMPLES_PER_AXIS`] per axis.
fn box_average(gray: &GrayImage, sx: f64, sy: f64, footprint: f64) -> u8 {
    let half = footprint / 2.0;
    let x0 = to_i64((sx - half).floor());
    let x1 = to_i64((sx + half).ceil()).max(x0 + 1);
    let y0 = to_i64((sy - half).floor());
    let y1 = to_i64((sy + half).ceil()).max(y0 + 1);
    let step_x = ((x1 - x0) + MAX_SAMPLES_PER_AXIS - 1) / MAX_SAMPLES_PER_AXIS;
    let step_y = ((y1 - y0) + MAX_SAMPLES_PER_AXIS - 1) / MAX_SAMPLES_PER_AXIS;
    let (mut sum, mut count) = (0_u64, 0_u64);
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            sum += u64::from(pixel(gray, x, y));
            count += 1;
            x += step_x.max(1);
        }
        y += step_y.max(1);
    }
    u8::try_from((sum + count / 2) / count.max(1)).unwrap_or(u8::MAX)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped to the i32 range first; label sampling coordinates are small"
)]
fn to_i64(value: f64) -> i64 {
    if value.is_nan() {
        return 0;
    }
    value.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i64
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rounded and clamped to 0..=255 first"
)]
fn clamp_u8(value: f64) -> u8 {
    if value.is_nan() {
        return 255;
    }
    value.round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use image::codecs::jpeg::JpegEncoder;
    use image::{GrayAlphaImage, Luma, LumaA};

    use super::*;
    use crate::geometry::{Rect, Rotation};

    fn png(image: &DynamicImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn an_image_at_actual_size_maps_pixel_to_dot() {
        // 812 x 1218 with a black pixel at (10, 20) and (811, 1217).
        let mut gray = GrayImage::from_pixel(812, 1218, Luma([255]));
        gray.put_pixel(10, 20, Luma([0]));
        gray.put_pixel(811, 1217, Luma([0]));
        let crop = Crop::fit(0, Size::of_image(812, 1218), Rotation::Upright);
        assert!((crop.scale_percent() - 100.0).abs() < 1e-9);
        let dots = sample_label(&gray, &crop);
        let at = |x: usize, y: usize| dots[y * 812 + x];
        assert_eq!(at(10, 20), 0);
        assert_eq!(at(11, 20), 255);
        assert_eq!(at(811, 1217), 0);
        // Turned 180 degrees: the pixel lands at the mirrored dot.
        let turned = Crop::new(0, crop.rect(), Rotation::UpsideDown).unwrap();
        let dots = sample_label(&gray, &turned);
        assert_eq!(dots[(1217 - 20) * 812 + (811 - 10)], 0);
        assert_eq!(dots[0], 0);
    }

    #[test]
    fn a_reduced_image_keeps_thin_bars() {
        // 4060 px wide (5 pixels per dot at Fit): one-pixel lines every
        // 50 px survive as gray in the averaged dot, not skipped.
        let (w, h) = (4060, 6090);
        let mut gray = GrayImage::from_pixel(w, h, Luma([255]));
        for x in (0..w).step_by(50) {
            for y in 0..h {
                gray.put_pixel(x, y, Luma([0]));
            }
        }
        let crop = Crop::fit(0, Size::of_image(w, h), Rotation::Upright);
        let dots = sample_label(&gray, &crop);
        let row: Vec<u8> = dots[..812].to_vec();
        let darkened = row.iter().filter(|v| **v < 255).count();
        assert!(darkened >= 81, "{darkened}");
    }

    #[test]
    fn decodes_with_orientation_and_transparency() {
        let mut image = GrayAlphaImage::from_pixel(30, 10, LumaA([0, 0]));
        image.put_pixel(0, 0, LumaA([0, 255]));
        let bytes = png(&DynamicImage::ImageLumaA8(image));
        let size = image_size(&bytes).unwrap();
        assert_eq!((size.width, size.height), (30, 10));
        let decoded = decode(&bytes).unwrap();
        let gray = upright_gray(decoded);
        assert_eq!(gray.get_pixel(0, 0).0[0], 0);
        assert_eq!(gray.get_pixel(5, 5).0[0], 255, "transparent is white");
    }

    #[test]
    fn refuses_garbage_and_huge_images() {
        assert_eq!(
            image_size(b"\x89PNG\r\n\x1a\nnot really").unwrap_err(),
            RenderError::Unreadable
        );
        // A JPEG header claiming 20 000 x 20 000 pixels.
        let mut out = Cursor::new(Vec::new());
        JpegEncoder::new(&mut out)
            .encode(&[0_u8; 16 * 16], 16, 16, image::ExtendedColorType::L8)
            .unwrap();
        let mut bytes = out.into_inner();
        // Patch the SOF0 frame size (height then width, big-endian).
        let sof = bytes.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        bytes[sof + 5..sof + 7].copy_from_slice(&20_000_u16.to_be_bytes());
        bytes[sof + 7..sof + 9].copy_from_slice(&20_000_u16.to_be_bytes());
        assert!(matches!(
            image_size(&bytes),
            Err(RenderError::PageTooLarge(_))
        ));
        assert!(matches!(decode(&bytes), Err(RenderError::PageTooLarge(_))));
    }

    /// A progressive JPEG keeps all its coefficients while it decodes: one
    /// whose pixels and coefficients together pass the decoding budget is
    /// refused from its header, where a baseline one of that size is not.
    #[test]
    fn refuses_progressive_jpegs_that_would_not_fit() {
        let mut out = Cursor::new(Vec::new());
        JpegEncoder::new(&mut out)
            .encode(&[0_u8; 16 * 16 * 3], 16, 16, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut baseline = out.into_inner();
        // 7000 x 7000: 147 MB of RGB, within the budget; as a progressive
        // JPEG at least another 147 MB of coefficients (1.5 samples a pixel
        // at 4:2:0, 2 bytes each).
        let sof = baseline.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        baseline[sof + 5..sof + 7].copy_from_slice(&7_000_u16.to_be_bytes());
        baseline[sof + 7..sof + 9].copy_from_slice(&7_000_u16.to_be_bytes());
        let frame = jpeg_frame(&baseline).unwrap();
        assert!(!frame.progressive);
        assert_eq!(
            (frame.width, frame.height, frame.sampling.len()),
            (7_000, 7_000, 3)
        );
        let size = image_size(&baseline).unwrap();
        assert_eq!((size.width, size.height), (7_000, 7_000));
        let mut progressive = baseline;
        progressive[sof + 1] = 0xC2;
        let coefficients = progressive_jpeg_bytes(&progressive).unwrap();
        assert!(coefficients >= 7_000 * 7_000 * 3, "{coefficients}");
        assert!(matches!(
            image_size(&progressive),
            Err(RenderError::PageTooLarge(_))
        ));
        assert!(matches!(
            decode(&progressive),
            Err(RenderError::PageTooLarge(_))
        ));
        // A small progressive JPEG is fine.
        let mut small = Cursor::new(Vec::new());
        JpegEncoder::new(&mut small)
            .encode(&[0_u8; 16 * 16 * 3], 16, 16, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut small = small.into_inner();
        let sof = small.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        small[sof + 1] = 0xC2;
        assert!(progressive_jpeg_bytes(&small).unwrap() < 4096);
        assert!(image_size(&small).is_ok());
    }

    /// A picture stored on its side (EXIF orientation) is turned upright
    /// after it is made small: the preview has the upright size and the
    /// pixels where they belong.
    #[test]
    fn previews_turn_upright_after_shrinking() {
        // 600 x 200 stored, black in the left third; orientation 6 (turn
        // 90 degrees clockwise): upright 200 x 600, black in the top third.
        let mut stored = GrayImage::from_pixel(600, 200, Luma([255]));
        for y in 0..200 {
            for x in 0..200 {
                stored.put_pixel(x, y, Luma([0]));
            }
        }
        // 90: shrunk by averaging (600 > 2 x 90); 450: the triangle filter.
        for max_px in [90, 450] {
            let decoded = Decoded {
                image: DynamicImage::ImageLuma8(stored.clone()),
                orientation: Orientation::Rotate90,
            };
            assert_eq!(decoded.page_size(), Size::of_image(200, 600));
            let (png, w, h, _) = image_preview(decoded, max_px).unwrap();
            assert_eq!((w, h), (max_px / 3, max_px));
            let preview = image::load_from_memory(&png).unwrap().to_luma8();
            assert_eq!(preview.dimensions(), (w, h));
            assert!(preview.get_pixel(w / 2, h / 6).0[0] < 64, "top is black");
            assert!(
                preview.get_pixel(w / 2, h * 5 / 6).0[0] > 192,
                "bottom is white"
            );
        }
        let gray = upright_gray(Decoded {
            image: DynamicImage::ImageLuma8(stored),
            orientation: Orientation::Rotate90,
        });
        assert_eq!(gray.dimensions(), (200, 600));
        assert_eq!(gray.get_pixel(100, 100).0[0], 0);
        assert_eq!(gray.get_pixel(100, 500).0[0], 255);
    }

    #[test]
    fn previews_and_gray_conversion() {
        let image = DynamicImage::ImageLuma8(GrayImage::from_pixel(406, 609, Luma([0])));
        let decoded = decode(&png(&image)).unwrap();
        let (png, w, h, scale) = image_preview(decoded, 300).unwrap();
        assert_eq!((w, h), (200, 300));
        assert!((scale - 200.0 / (406.0 * IMAGE_POINTS_PER_PIXEL)).abs() < 1e-9);
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(luma(255, 255, 255), 255);
        assert_eq!(luma(0, 0, 0), 0);
        let gray = rgba_to_gray(&[10, 20, 30, 255, 30, 20, 10, 255], 2, 1, 8, false).unwrap();
        let swapped = rgba_to_gray(&[30, 20, 10, 255, 10, 20, 30, 255], 2, 1, 8, true).unwrap();
        assert_eq!(gray, swapped);
        assert!(rgba_to_gray(&[0; 4], 2, 1, 8, false).is_err());
        let rgb = rgba_to_rgb(&[1, 2, 3, 4], 1, 1, 4, true).unwrap();
        assert_eq!(rgb, [3, 2, 1]);
    }

    #[test]
    fn sampling_follows_the_crop_geometry() {
        // A 1624 x 2436 image (2 px per dot at Fit) with a black square
        // at pixels 0..100: dots 0..50 black after averaging.
        let mut gray = GrayImage::from_pixel(1624, 2436, Luma([255]));
        for y in 0..100 {
            for x in 0..100 {
                gray.put_pixel(x, y, Luma([0]));
            }
        }
        let crop = Crop::new(
            0,
            Rect::new(
                0.0,
                0.0,
                1624.0 * IMAGE_POINTS_PER_PIXEL,
                2436.0 * IMAGE_POINTS_PER_PIXEL,
            ),
            Rotation::Upright,
        )
        .unwrap();
        let dots = sample_label(&gray, &crop);
        assert_eq!(dots[0], 0);
        assert_eq!(dots[49 * 812 + 49], 0);
        assert_eq!(dots[51 * 812 + 51], 255);
    }
}
