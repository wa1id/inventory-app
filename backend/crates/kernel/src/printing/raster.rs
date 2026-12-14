//! Images (PNG, JPEG) to an exact 1-bit label: decode, turn upright (EXIF
//! orientation), flatten transparency onto white, grayscale, scale to fit
//! 812 × 1218 keeping the aspect ratio (unchanged when it already is that
//! size), centre on white, then threshold without dithering, so barcode
//! edges stay hard.
//!
//! CPU-bound: call [`image_to_bitmap`] from `tokio::task::spawn_blocking`.

use std::io::Cursor;

use image::imageops::{self, FilterType};
use image::{DynamicImage, GrayImage, ImageDecoder, ImageFormat, ImageReader, Limits, Luma};

use super::zpl::{Bitmap, LABEL_HEIGHT, LABEL_WIDTH};
use crate::error::{Error, Result};

/// Largest image file accepted.
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// Longest side accepted, in pixels (a 48 MP phone photo is 8064 wide).
pub const MAX_IMAGE_SIDE: u32 = 10_000;
/// Memory the decoder may use (a 12 MP photo needs about 36 MB).
const MAX_DECODE_ALLOC: u64 = 256 * 1024 * 1024;
/// Gray values below this print black.
pub const THRESHOLD: u8 = 128;

/// Decodes `bytes` and renders them as a full label.
pub fn image_to_bitmap(bytes: &[u8]) -> Result<Bitmap> {
    let gray = decode_gray(bytes)?;
    Ok(threshold(&fit(&gray), THRESHOLD))
}

/// PNG or JPEG to an upright grayscale image, transparency flattened onto
/// white. Anything else, or an image beyond the limits, is a 422.
pub fn decode_gray(bytes: &[u8]) -> Result<GrayImage> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(Error::invalid("the image is larger than 10 MB"));
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| unreadable())?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return Err(Error::invalid("only PNG and JPEG images can be printed"));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(decode_error)?;
    let orientation = decoder.orientation().map_err(decode_error)?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(decode_error)?;
    image.apply_orientation(orientation);
    Ok(if image.color().has_alpha() {
        flatten_on_white(&image)
    } else {
        image.to_luma8()
    })
}

/// Scales `gray` to fit the label keeping its aspect ratio, centred on white.
/// An image that already is 812 × 1218 is copied as it is.
pub fn fit(gray: &GrayImage) -> GrayImage {
    let (w, h) = gray.dimensions();
    if (w, h) == (LABEL_WIDTH, LABEL_HEIGHT) {
        return gray.clone();
    }
    let (fit_w, fit_h) = fitted_size(w, h);
    let scaled = imageops::resize(gray, fit_w, fit_h, FilterType::Triangle);
    let mut canvas = GrayImage::from_pixel(LABEL_WIDTH, LABEL_HEIGHT, Luma([255]));
    let x = i64::from((LABEL_WIDTH - fit_w) / 2);
    let y = i64::from((LABEL_HEIGHT - fit_h) / 2);
    imageops::replace(&mut canvas, &scaled, x, y);
    canvas
}

/// The largest size with `w:h`'s aspect ratio that fits the label (integer
/// arithmetic, rounded, at least one dot).
fn fitted_size(w: u32, h: u32) -> (u32, u32) {
    let (w, h) = (u64::from(w.max(1)), u64::from(h.max(1)));
    let (lw, lh) = (u64::from(LABEL_WIDTH), u64::from(LABEL_HEIGHT));
    let (fw, fh) = if w * lh >= h * lw {
        // Relatively wider than the label: the width binds.
        (lw, (h * lw + w / 2) / w)
    } else {
        ((w * lh + h / 2) / h, lh)
    };
    let clamp = |v: u64, max: u32| u32::try_from(v).unwrap_or(max).clamp(1, max);
    (clamp(fw, LABEL_WIDTH), clamp(fh, LABEL_HEIGHT))
}

/// Black where the gray value is below `level`; no dithering.
pub fn threshold(gray: &GrayImage, level: u8) -> Bitmap {
    let mut bitmap = Bitmap::white(gray.width(), gray.height());
    for (x, y, pixel) in gray.enumerate_pixels() {
        if pixel.0[0] < level {
            bitmap.set(x, y, true);
        }
    }
    bitmap
}

fn flatten_on_white(image: &DynamicImage) -> GrayImage {
    let gray_alpha = image.to_luma_alpha8();
    let mut out = GrayImage::new(gray_alpha.width(), gray_alpha.height());
    for (x, y, pixel) in gray_alpha.enumerate_pixels() {
        let [luma, alpha] = pixel.0;
        let (luma, alpha) = (u16::from(luma), u16::from(alpha));
        let value = (luma * alpha + 255 * (255 - alpha) + 127) / 255;
        out.put_pixel(x, y, Luma([u8::try_from(value).unwrap_or(u8::MAX)]));
    }
    out
}

fn unreadable() -> Error {
    Error::invalid("the image could not be read")
}

fn decode_error(err: image::ImageError) -> Error {
    match err {
        image::ImageError::Limits(_) => Error::invalid(format!(
            "the image is too large to print (at most {MAX_IMAGE_SIDE} pixels on a side)"
        )),
        _ => unreadable(),
    }
}

#[cfg(test)]
mod tests {
    use image::codecs::jpeg::JpegEncoder;
    use image::{GrayAlphaImage, LumaA, RgbImage};

    use super::*;

    fn png(image: &DynamicImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn an_exact_size_image_keeps_every_dot() {
        let mut gray = GrayImage::from_pixel(LABEL_WIDTH, LABEL_HEIGHT, Luma([255]));
        // One-dot-wide bars: any resampling would blur them.
        for y in 0..LABEL_HEIGHT {
            for x in (0..LABEL_WIDTH).step_by(2) {
                gray.put_pixel(x, y, Luma([0]));
            }
        }
        let bitmap = image_to_bitmap(&png(&DynamicImage::ImageLuma8(gray))).unwrap();
        assert_eq!(
            (bitmap.width(), bitmap.height()),
            (LABEL_WIDTH, LABEL_HEIGHT)
        );
        assert_eq!(bitmap.black_count(), 406 * 1218);
        assert!(bitmap.is_black(0, 0) && !bitmap.is_black(1, 0) && bitmap.is_black(810, 1217));
    }

    #[test]
    fn threshold_is_hard_with_no_dithering() {
        let mut gray = GrayImage::from_pixel(4, 1, Luma([127]));
        gray.put_pixel(1, 0, Luma([128]));
        gray.put_pixel(2, 0, Luma([0]));
        gray.put_pixel(3, 0, Luma([255]));
        let bitmap = threshold(&gray, THRESHOLD);
        assert_eq!(
            (0..4).map(|x| bitmap.is_black(x, 0)).collect::<Vec<_>>(),
            [true, false, true, false]
        );
        // A uniform mid-gray stays uniform: no dither pattern.
        let mid = threshold(&GrayImage::from_pixel(64, 64, Luma([140])), THRESHOLD);
        assert_eq!(mid.black_count(), 0);
        let dark = threshold(&GrayImage::from_pixel(64, 64, Luma([100])), THRESHOLD);
        assert_eq!(dark.black_count(), 64 * 64);
    }

    #[test]
    fn images_are_scaled_to_fit_keeping_the_aspect_ratio() {
        assert_eq!(fitted_size(812, 1218), (812, 1218));
        assert_eq!(fitted_size(406, 609), (812, 1218));
        assert_eq!(fitted_size(1624, 2436), (812, 1218));
        // A4 portrait (210 x 297): the width binds.
        assert_eq!(fitted_size(2100, 2970), (812, 1148));
        // Landscape: the width binds, much shorter.
        assert_eq!(fitted_size(1200, 800), (812, 541));
        // Very tall: the height binds.
        assert_eq!(fitted_size(100, 1000), (122, 1218));
        assert_eq!(fitted_size(1, 10_000), (1, 1218));
    }

    #[test]
    fn a_small_black_image_is_centred_on_white() {
        // 100 x 100 black: becomes 812 x 812, centred vertically.
        let black = GrayImage::from_pixel(100, 100, Luma([0]));
        let bitmap = threshold(&fit(&black), THRESHOLD);
        assert_eq!(
            (bitmap.width(), bitmap.height()),
            (LABEL_WIDTH, LABEL_HEIGHT)
        );
        let top = (1218 - 812) / 2;
        assert!(!bitmap.is_black(406, top - 1));
        assert!(bitmap.is_black(406, top));
        assert!(bitmap.is_black(0, top + 400) && bitmap.is_black(811, top + 400));
        assert!(bitmap.is_black(406, top + 811));
        assert!(!bitmap.is_black(406, top + 812));
        assert_eq!(bitmap.black_count(), 812 * 812);
    }

    #[test]
    fn transparency_prints_as_white_paper() {
        // A screenshot with a transparent background: luma 0, alpha 0.
        let mut image = GrayAlphaImage::from_pixel(812, 1218, LumaA([0, 0]));
        image.put_pixel(5, 5, LumaA([0, 255]));
        let bitmap = image_to_bitmap(&png(&DynamicImage::ImageLumaA8(image))).unwrap();
        assert_eq!(bitmap.black_count(), 1);
        assert!(bitmap.is_black(5, 5));
    }

    #[test]
    fn jpeg_photos_are_read_too() {
        let mut rgb = RgbImage::from_pixel(203, 305, image::Rgb([250, 250, 250]));
        for y in 0..305 {
            for x in 0..101 {
                rgb.put_pixel(x, y, image::Rgb([10, 10, 10]));
            }
        }
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&rgb)
            .unwrap();
        let bitmap = image_to_bitmap(&jpeg).unwrap();
        // Scaled 4x: the left half is black, the right half white.
        assert!(bitmap.is_black(100, 600) && bitmap.is_black(390, 600));
        assert!(!bitmap.is_black(420, 600) && !bitmap.is_black(800, 600));
    }

    #[test]
    fn other_formats_and_garbage_are_refused() {
        assert!(matches!(
            image_to_bitmap(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;"),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            image_to_bitmap(b"not an image"),
            Err(Error::Invalid(_))
        ));
        let mut png_bytes = png(&DynamicImage::ImageLuma8(GrayImage::new(10, 10)));
        png_bytes.truncate(30);
        assert!(matches!(
            image_to_bitmap(&png_bytes),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            image_to_bitmap(&vec![0u8; MAX_IMAGE_BYTES + 1]),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn huge_dimensions_are_refused_before_decoding() {
        // A PNG header claiming 20000 x 20000: refused by the limits.
        let big = png(&DynamicImage::ImageLuma8(GrayImage::new(1, 1)));
        let mut forged = big.clone();
        // IHDR width and height live at bytes 16..24.
        forged[16..20].copy_from_slice(&20_000u32.to_be_bytes());
        forged[20..24].copy_from_slice(&20_000u32.to_be_bytes());
        let err = image_to_bitmap(&forged).unwrap_err();
        assert!(matches!(err, Error::Invalid(_)), "{err:?}");
    }
}
