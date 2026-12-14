//! The production renderer on PNG and JPEG labels: decoded in the worker
//! process (no pdfium needed), only the header read in this one.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    // Fixture geometry: small, positive numbers.
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

mod support;

use std::io::Cursor;
use std::time::Duration;

use bytes::Bytes;
use image::{ImageFormat, Luma, RgbImage};
use rxing::{BarcodeFormat, Writer};
use support::decode;
use thuis_render::geometry::{Crop, Rotation, Size};
use thuis_render::{
    Document, MediaType, PixelSize, RenderError, Renderer, SuggestionReason, Warning,
};

const TRACKING: &str = "CD123456789BE";
const QR_DATA: &str = "https://example.test/r/IMG42";

fn renderer() -> thuis_render::PdfiumRenderer {
    // Images never load pdfium: the library path is never used.
    support::renderer_with(
        "/nonexistent/libpdfium.so".into(),
        &[],
        Duration::from_secs(5),
    )
}

/// A label photo or scan: white, `scale` pixels per label dot, a Code 128
/// (3 dots a module) and a QR code (6 dots a module).
fn label_image(width: u32, height: u32, scale: u32) -> image::GrayImage {
    let mut img = image::GrayImage::from_pixel(width, height, Luma([255]));
    let mut draw = |x0: u32, y0: u32, w: u32, h: u32| {
        for y in y0..(y0 + h).min(height) {
            for x in x0..(x0 + w).min(width) {
                img.put_pixel(x, y, Luma([0]));
            }
        }
    };
    let bars = rxing::MultiFormatWriter
        .encode(TRACKING, &BarcodeFormat::CODE_128, 0, 0)
        .unwrap();
    for c in 0..bars.getWidth() {
        if bars.get(c, 0) {
            draw((60 + c * 3) * scale, 100 * scale, 3 * scale, 200 * scale);
        }
    }
    let qr = rxing::MultiFormatWriter
        .encode(QR_DATA, &BarcodeFormat::QR_CODE, 0, 0)
        .unwrap();
    for r in 0..qr.getHeight() {
        for c in 0..qr.getWidth() {
            if qr.get(c, r) {
                draw(
                    (300 + c * 6) * scale,
                    (500 + r * 6) * scale,
                    6 * scale,
                    6 * scale,
                );
            }
        }
    }
    img
}

fn encode(img: &image::GrayImage, format: ImageFormat) -> Bytes {
    let mut out = Cursor::new(Vec::new());
    if format == ImageFormat::Jpeg {
        let rgb: RgbImage = image::DynamicImage::ImageLuma8(img.clone()).to_rgb8();
        rgb.write_to(&mut out, format).unwrap();
    } else {
        img.write_to(&mut out, format).unwrap();
    }
    Bytes::from(out.into_inner())
}

#[tokio::test]
async fn a_203_dpi_png_label_prints_dot_for_dot() {
    let renderer = renderer();
    let png = encode(&label_image(812, 1218, 1), ImageFormat::Png);
    let document = Document::sniffed(png).unwrap();
    assert_eq!(document.media_type(), MediaType::Png);

    let inspection = renderer.inspect(&document).await.unwrap();
    let page = &inspection.pages[0];
    assert_eq!(
        page.source_pixels,
        Some(PixelSize {
            width: 812,
            height: 1218
        })
    );
    assert!((page.size.width - 288.0).abs() < 1e-9 && (page.size.height - 432.0).abs() < 1e-9);
    assert!(page.text.is_empty());

    let suggestion = renderer.suggest_crop(&document, 0).await.unwrap().unwrap();
    assert_eq!(suggestion.reason, SuggestionReason::WholePage);
    let label = renderer
        .render_label(&document, &suggestion.crop)
        .await
        .unwrap();
    assert!((label.scale_percent() - 100.0).abs() < 1e-9);
    assert!(label.warnings().is_empty(), "{:?}", label.warnings());
    assert_same_dots(
        &label,
        &image::load_from_memory(document.bytes())
            .unwrap()
            .to_luma8(),
    );
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some(TRACKING)
    );
    assert_eq!(
        decode(&label, BarcodeFormat::QR_CODE).as_deref(),
        Some(QR_DATA)
    );

    let preview = renderer.page_preview(&document, 0, 600).await.unwrap();
    assert_eq!((preview.width_px, preview.height_px), (400, 600));
    assert!(preview.png.starts_with(b"\x89PNG"));
}

#[tokio::test]
async fn a_300_dpi_jpeg_scan_is_reduced_and_still_scans() {
    let renderer = renderer();
    // 1.5 pixels a dot, roughly a 300 dpi scan; JPEG blurs the edges.
    let img = label_image(812, 1218, 1);
    let big = image::imageops::resize(&img, 1218, 1827, image::imageops::FilterType::Triangle);
    let document = Document::new(encode(&big, ImageFormat::Jpeg), MediaType::Jpeg).unwrap();
    let inspection = renderer.inspect(&document).await.unwrap();
    let size = inspection.pages[0].size;
    let crop = Crop::fit(0, size, Rotation::Upright);
    let label = renderer.render_label(&document, &crop).await.unwrap();
    support::save(&label, "jpeg_scan");
    assert!(
        (label.scale_percent() - 66.7).abs() < 0.1,
        "{}",
        label.scale_percent()
    );
    // 1218 source pixels across the label: enough, no warning.
    assert!(label.warnings().is_empty(), "{:?}", label.warnings());
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some(TRACKING)
    );
    assert_eq!(
        decode(&label, BarcodeFormat::QR_CODE).as_deref(),
        Some(QR_DATA)
    );

    // The same frame at the scan's own scale: 1.5 px a dot is a frame of
    // 1.5 x 288 pt in image points.
    let one_to_one = crop.with_scale_percent(100.0).unwrap();
    let label = renderer.render_label(&document, &one_to_one).await.unwrap();
    assert!(label.black_dots() > 0);

    // A small photo: fewer source pixels than dots is a warning.
    let small = image::imageops::resize(&img, 406, 609, image::imageops::FilterType::Triangle);
    let document = Document::new(encode(&small, ImageFormat::Png), MediaType::Png).unwrap();
    let size = renderer.inspect(&document).await.unwrap().pages[0].size;
    let label = renderer
        .render_label(&document, &Crop::fit(0, size, Rotation::Upright))
        .await
        .unwrap();
    assert_eq!(
        label.warnings(),
        [Warning::LowResolution { source_pixels: 406 }]
    );
}

/// The label's dots are exactly the image's dark pixels.
fn assert_same_dots(label: &thuis_render::LabelBitmap, img: &image::GrayImage) {
    assert_eq!(img.dimensions(), (812, 1218));
    let mut differ = 0;
    for (x, y, pixel) in img.enumerate_pixels() {
        if label.is_black(x, y) != (pixel.0[0] < 128) {
            differ += 1;
        }
    }
    assert_eq!(differ, 0, "dots that differ from the image");
}

#[tokio::test]
async fn a_landscape_photo_is_suggested_sideways() {
    let renderer = renderer();
    let img = label_image(812, 1218, 1);
    // The label photographed lying on its side (turned counter-clockwise).
    let turned = image::imageops::rotate270(&img);
    let document = Document::new(encode(&turned, ImageFormat::Png), MediaType::Png).unwrap();
    let suggestion = renderer.suggest_crop(&document, 0).await.unwrap().unwrap();
    assert_eq!(suggestion.crop.rotation(), Rotation::Clockwise90);
    let label = renderer
        .render_label(&document, &suggestion.crop)
        .await
        .unwrap();
    // Turned back: every dot is where it was.
    assert_same_dots(&label, &img);
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some(TRACKING)
    );
}

#[tokio::test]
async fn bad_images_are_typed_errors() {
    let renderer = renderer();
    let garbage =
        Document::new(Bytes::from_static(b"\x89PNG\r\n\x1a\nnope"), MediaType::Png).unwrap();
    assert_eq!(
        renderer.inspect(&garbage).await.unwrap_err(),
        RenderError::Unreadable
    );
    let png = encode(&label_image(812, 1218, 1), ImageFormat::Png);
    let document = Document::new(png, MediaType::Png).unwrap();
    assert!(matches!(
        renderer.page_preview(&document, 1, 600).await,
        Err(RenderError::NoSuchPage {
            page_index: 1,
            pages: 1
        })
    ));
    let away = Crop::actual_size(0, (5000.0, 5000.0), Rotation::Upright);
    assert!(matches!(
        renderer.render_label(&document, &away).await,
        Err(RenderError::InvalidCrop(_))
    ));
    let other_page = Crop::fit(1, Size::new(288.0, 432.0), Rotation::Upright);
    assert!(matches!(
        renderer.render_label(&document, &other_page).await,
        Err(RenderError::NoSuchPage { .. })
    ));
}

/// A decompression bomb must hit the worker's memory limit, not the
/// server's: previews and labels of a picture are decoded in the worker.
/// A worker that dies fails them, while the header-only inspect still works
/// here.
#[tokio::test]
async fn pictures_are_decoded_in_the_worker() {
    let crashing = support::renderer_with(
        "/nonexistent/libpdfium.so".into(),
        &["--test-crash"],
        Duration::from_secs(5),
    );
    let png = encode(&label_image(812, 1218, 1), ImageFormat::Png);
    let document = Document::new(png, MediaType::Png).unwrap();
    let inspection = crashing.inspect(&document).await.unwrap();
    assert_eq!(
        inspection.pages[0].source_pixels,
        Some(PixelSize {
            width: 812,
            height: 1218
        })
    );
    let crop = Crop::fit(0, inspection.pages[0].size, Rotation::Upright);
    assert!(matches!(
        crashing.render_label(&document, &crop).await,
        Err(RenderError::Internal(_))
    ));
    assert!(matches!(
        crashing.page_preview(&document, 0, 600).await,
        Err(RenderError::Internal(_))
    ));
    // The same picture with a working worker.
    let label = renderer().render_label(&document, &crop).await.unwrap();
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some(TRACKING)
    );
}

/// The largest pictures the header check lets through fit the worker's
/// memory (the production limit) at the largest preview size and as a
/// label, also when stored on their side: shrunk or made gray before they
/// are turned, never copied at full size.
#[tokio::test]
async fn the_largest_pictures_fit_the_worker() {
    // Debug builds decode slowly; the memory limit is the production one.
    let renderer = support::renderer_with(
        "/nonexistent/libpdfium.so".into(),
        &[],
        Duration::from_secs(180),
    );
    // A nearly blank 16-bit RGBA scan of 5792 x 5792, all the decoding
    // budget (256 MiB), stored on its side (EXIF orientation 6): turning
    // it at full size would take another 256 MiB.
    let sideways = Document::new(blank_png(5792, 5792, 16, Some(6)), MediaType::Png).unwrap();
    let inspection = renderer.inspect(&sideways).await.unwrap();
    let preview = renderer.page_preview(&sideways, 0, 2048).await.unwrap();
    assert_eq!((preview.width_px, preview.height_px), (2048, 2048));
    let crop = Crop::fit(0, inspection.pages[0].size, Rotation::Upright);
    let label = renderer.render_label(&sideways, &crop).await.unwrap();
    assert!(label.packed().iter().all(|b| *b == 0), "blank is white");
    // 50 MP of 8-bit RGBA (200 MB decoded; a float resize of it at full
    // size would take another 232 MB).
    let largest = Document::new(blank_png(7071, 7071, 8, None), MediaType::Png).unwrap();
    let preview = renderer.page_preview(&largest, 0, 2048).await.unwrap();
    assert_eq!((preview.width_px, preview.height_px), (2048, 2048));
    // Beyond the decoding budget (16-bit RGBA, 6000 x 6000 is 288 MB): too
    // large from the header, before any worker.
    let over = Document::new(blank_png(6000, 6000, 16, None), MediaType::Png).unwrap();
    assert!(matches!(
        renderer.inspect(&over).await,
        Err(RenderError::PageTooLarge(_))
    ));
}

/// A PNG of transparent black RGBA pixels (`bits` 8 or 16 a channel),
/// optionally with an EXIF orientation, written by hand: one fixed-Huffman
/// deflate block of runs, so even 256 MiB of pixels take a moment to make.
fn blank_png(width: u32, height: u32, bits: u8, orientation: Option<u16>) -> Bytes {
    let row = 1 + u64::from(width) * 4 * u64::from(bits / 8);
    let raw = row * u64::from(height);
    let mut bits_out = BitWriter::default();
    // BFINAL, BTYPE 01 (fixed Huffman codes).
    bits_out.put(1, 1);
    bits_out.put(1, 2);
    // A literal 0, then copies of it: length 258 (code 285), distance 1
    // (code 0); the rest as literals; end of block (256).
    bits_out.code(0x30, 8);
    let mut left = raw - 1;
    while left >= 258 {
        bits_out.code(0xC5, 8);
        bits_out.code(0, 5);
        left -= 258;
    }
    for _ in 0..left {
        bits_out.code(0x30, 8);
    }
    bits_out.code(0, 7);
    let mut zlib = vec![0x78, 0x01];
    zlib.extend(bits_out.finish());
    // Adler-32 of zeros: a = 1, b = the count.
    let adler = (((raw % 65_521) as u32) << 16) | 1;
    zlib.extend(adler.to_be_bytes());

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([bits, 6, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    if let Some(orientation) = orientation {
        // A big-endian TIFF block with one entry: Orientation (SHORT).
        let mut exif =
            b"MM\x00\x2a\x00\x00\x00\x08\x00\x01\x01\x12\x00\x03\x00\x00\x00\x01".to_vec();
        exif.extend(orientation.to_be_bytes());
        exif.extend([0, 0, 0, 0, 0, 0]);
        chunk(&mut png, b"eXIf", &exif);
    }
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    Bytes::from(png)
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let crc = crc32(&png[start..]);
    png.extend(crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut table = [0_u32; 256];
    for (n, entry) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *entry = c;
    }
    !bytes.iter().fold(!0_u32, |c, b| {
        table[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8)
    })
}

/// Deflate's bit order: values from the lowest bit, Huffman codes from the
/// highest.
#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    count: u32,
}

impl BitWriter {
    fn put(&mut self, value: u32, len: u32) {
        self.acc |= u64::from(value) << self.count;
        self.count += len;
        while self.count >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.count -= 8;
        }
    }

    fn code(&mut self, code: u32, len: u32) {
        let reversed = (0..len).fold(0, |r, i| (r << 1) | ((code >> i) & 1));
        self.put(reversed, len);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            self.out.push(self.acc as u8);
        }
        self.out
    }
}

/// When every worker slot stays taken, a render waits a bounded time and is
/// refused as busy (503, "try again") instead of queueing without end.
#[tokio::test]
async fn a_full_queue_is_busy_after_a_bounded_wait() {
    let mut config = thuis_render::PdfiumConfig::new(
        "/nonexistent/libpdfium.so".into(),
        support::worker(&["--test-hang"]),
    );
    config.timeout = Duration::from_secs(3);
    config.max_concurrent = 1;
    config.queue_wait = Duration::from_millis(300);
    let renderer = std::sync::Arc::new(thuis_render::PdfiumRenderer::new(config));
    let png = encode(&label_image(812, 1218, 1), ImageFormat::Png);
    let document = Document::new(png, MediaType::Png).unwrap();
    let crop = Crop::fit(0, Size::of_image(812, 1218), Rotation::Upright);
    let hanging = {
        let renderer = renderer.clone();
        let document = document.clone();
        tokio::spawn(async move { renderer.render_label(&document, &crop).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = std::time::Instant::now();
    let refused = renderer.page_preview(&document, 0, 600).await;
    assert_eq!(refused.unwrap_err(), RenderError::Busy);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    // The hanging one ends at its own timeout.
    assert_eq!(
        hanging.await.unwrap().unwrap_err(),
        RenderError::Timeout { seconds: 3 }
    );
}
