//! Pixel work shared by both renderers' sides: decoding PNG and JPEG labels
//! (EXIF orientation, transparency on white, size limits), sampling an
//! image through a [`Crop`] onto the 812 x 1218 dots, RGBA to gray, and PNG
//! encoding. Full decodes run in the worker process only
//! ([`crate::picture`]); the parent reads image headers ([`image_size`])
//! and the fake renderer uses the rest in tests.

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
    BYTES_PER_ROW, IMAGE_POINTS_PER_PIXEL, LABEL_HEIGHT_DOTS, LABEL_WIDTH_DOTS, MAX_IMAGE_PIXELS,
    MAX_IMAGE_SIDE_PX, PACKED_LEN, THRESHOLD,
};
use crate::{PixelSize, preview_size};

/// Memory the image decoder may allocate (a 50 MP RGBA image is 200 MB).
const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;

/// At most this many source pixels per axis are averaged into one dot.
const MAX_SAMPLES_PER_AXIS: i64 = 16;

/// sRGB luma weights out of 10 000, as `image`'s `to_luma8` (so a PDF and
/// an image of the same picture threshold alike, and like the kernel's
/// printing path).
const LUMA: [u32; 3] = [2126, 7152, 722];

/// A decoded label image, upright (EXIF orientation applied).
#[derive(Debug)]
pub(crate) struct Decoded {
    pub image: DynamicImage,
}

impl Decoded {
    /// Its crop-space page size.
    pub fn page_size(&self) -> Size {
        Size::of_image(self.image.width(), self.image.height())
    }
}

/// The pixel size after EXIF orientation, from the header (no pixels are
/// decoded). Refuses images beyond the limits.
pub(crate) fn image_size(bytes: &[u8]) -> Result<PixelSize, RenderError> {
    let decoder = reader(bytes)?.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    let mut decoder = decoder;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    Ok(if swaps_axes(orientation) {
        PixelSize {
            width: height,
            height: width,
        }
    } else {
        PixelSize { width, height }
    })
}

/// Decodes the whole image, upright.
pub(crate) fn decode(bytes: &[u8]) -> Result<Decoded, RenderError> {
    let mut decoder = reader(bytes)?.into_decoder().map_err(decode_error)?;
    let (width, height) = decoder.dimensions();
    check_size(width, height)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    image.apply_orientation(orientation);
    Ok(Decoded { image })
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
/// pixels per crop-space point. Scales first, then flattens transparency
/// on the small picture: no full-size RGB copy.
pub(crate) fn image_preview(
    decoded: Decoded,
    max_px: u32,
) -> Result<(Vec<u8>, u32, u32, f64), RenderError> {
    let page = decoded.page_size();
    let (width, height, _) = preview_size(page, max_px);
    let scaled = decoded
        .image
        .resize_exact(width, height, FilterType::Triangle);
    drop(decoded);
    let rgb = to_rgb(&scaled);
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
        let gray = to_gray(decoded.image);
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
