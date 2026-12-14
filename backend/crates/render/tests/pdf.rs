//! The production renderer on real PDFs: pdfium in its worker process.
//!
//! Tests that need libpdfium skip (with a note) when it is missing; see
//! `support::pdfium_library`. The worker-failure tests need no pdfium.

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

use std::time::{Duration, Instant};

use rxing::BarcodeFormat;
use support::{A4, Ops, Page, PdfOptions, decode, pdf, pdf_document, renderer, renderer_with};
use thuis_render::geometry::{Crop, Rect, Rotation, Size};
use thuis_render::limits::{LABEL_HEIGHT_DOTS, LABEL_WIDTH_DOTS};
use thuis_render::{Carrier, RenderError, Renderer, SuggestionReason, Warning, extract_fields};

const TRACKING: &str = "3SABCD1234567";
const QR_DATA: &str = "https://example.test/r/ABC123";

/// An A4 return label page as shops send them: the label in the top-left
/// quarter inside a dashed A6 cut line (Code 128 tracking number, QR code,
/// texts), instructions elsewhere.
fn a4_label_page() -> Page {
    let mut page = Page::new(A4.0, A4.1);
    let ops: &mut Ops = &mut page.ops;
    ops.outline(20.0, 20.0, 297.64, 419.53, 4.0, 3.0);
    ops.text(40.0, 55.0, 16.0, "RETOUR");
    ops.text(40.0, 75.0, 10.0, "Zalando SE, Retourenlager");
    ops.code128(40.0, 95.0, 0.95, 70.0, TRACKING);
    ops.text(40.0, 180.0, 10.0, "3S ABCD 1234567");
    ops.text(40.0, 200.0, 9.0, "PostNL Pakketten");
    ops.qr(170.0, 250.0, 2.2, QR_DATA);
    ops.text(40.0, 420.0, 9.0, "Bestelnummer: 10203040506");
    for (i, line) in [
        "Plak dit label op je pakket.",
        "Breng het pakket binnen 14 dagen naar een PostNL-punt.",
        "Bewaar het afgiftebewijs tot je terugbetaling binnen is.",
    ]
    .iter()
    .enumerate()
    {
        page.ops.text(40.0, 500.0 + 16.0 * i as f64, 11.0, line);
    }
    for i in 0..20 {
        page.ops.text(
            340.0,
            40.0 + 14.0 * f64::from(i),
            9.0,
            "Retourinstructies en voorwaarden",
        );
    }
    page
}

#[tokio::test]
async fn an_a4_label_scans_at_actual_size_and_at_the_suggested_fit() {
    let Some(renderer) = renderer() else { return };
    let document = pdf_document(pdf(&[a4_label_page()], &PdfOptions::default()));

    let inspection = renderer.inspect(&document).await.unwrap();
    assert_eq!(inspection.pages.len(), 1);
    let page = &inspection.pages[0];
    assert!((page.size.width - A4.0).abs() < 0.01, "{:?}", page.size);
    assert!((page.size.height - A4.1).abs() < 0.01, "{:?}", page.size);
    assert!(
        page.text.contains("Bestelnummer: 10203040506"),
        "{}",
        page.text
    );
    assert!(page.text.contains("Retourinstructies"));
    let fields = extract_fields(&page.text);
    assert_eq!(fields.shop.unwrap().value, "Zalando");
    assert_eq!(fields.order_ref.unwrap().value, "10203040506");
    let tracking = fields.tracking.unwrap();
    assert_eq!(
        (tracking.number.as_str(), tracking.carrier),
        (TRACKING, Some(Carrier::Postnl))
    );

    // The cut line is found; the frame is A6 snapped to 2:3 (about 97 %).
    let suggestion = renderer.suggest_crop(&document, 0).await.unwrap().unwrap();
    assert_eq!(suggestion.reason, SuggestionReason::LabelOutline);
    let fit = suggestion.crop;
    assert_eq!(fit.rotation(), Rotation::Upright);
    assert!(
        (fit.scale_percent() - 96.8).abs() < 0.6,
        "{}",
        fit.scale_percent()
    );
    let label = renderer.render_label(&document, &fit).await.unwrap();
    support::save(&label, "a4_fit");
    assert_eq!(label.packed().len(), 102 * 1218);
    assert!(label.warnings().is_empty(), "{:?}", label.warnings());
    assert!((label.scale_percent() - fit.scale_percent()).abs() < 1e-9);
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some(TRACKING)
    );
    assert_eq!(
        decode(&label, BarcodeFormat::QR_CODE).as_deref(),
        Some(QR_DATA)
    );

    // Actual size, centred on the label.
    let actual = Crop::actual_size(0, fit.rect().center(), Rotation::Upright);
    let label = renderer.render_label(&document, &actual).await.unwrap();
    support::save(&label, "a4_actual");
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some(TRACKING)
    );
    assert_eq!(
        decode(&label, BarcodeFormat::QR_CODE).as_deref(),
        Some(QR_DATA)
    );

    // The whole page at 51 %: printed, with the warning.
    let whole = Crop::fit(0, page.size, Rotation::Upright);
    let label = renderer.render_label(&document, &whole).await.unwrap();
    assert!(matches!(
        label.warnings(),
        [Warning::SmallerThanActualSize { scale_percent }] if (*scale_percent - 51.3).abs() < 0.2
    ));
}

#[tokio::test]
async fn a_raster_barcode_inside_a_pdf_survives_the_reduction() {
    let Some(renderer) = renderer() else { return };
    // A 300 dpi barcode image (4 px = 0.96 pt a module) in an A6 cut line
    // on A4, as carrier systems embed them; printed at 97 % (about
    // 2.6 dots a module), thin bars come out as gray and must not vanish.
    let mut page = Page::new(A4.0, A4.1);
    page.images
        .push(support::GrayImage::code128("JJD0123456789012", 4, 250));
    let image = &page.images[0];
    let (w, h) = (
        f64::from(image.width) * 0.24,
        f64::from(image.height) * 0.24,
    );
    page.ops.outline(20.0, 20.0, 297.64, 419.53, 4.0, 3.0);
    page.ops.image(0, 45.0, 80.0, w, h);
    page.ops.text(45.0, 200.0, 12.0, "DHL Retoure");
    let document = pdf_document(pdf(&[page], &PdfOptions::default()));
    let suggestion = renderer.suggest_crop(&document, 0).await.unwrap().unwrap();
    assert_eq!(suggestion.reason, SuggestionReason::LabelOutline);
    let label = renderer
        .render_label(&document, &suggestion.crop)
        .await
        .unwrap();
    support::save(&label, "raster_barcode");
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some("JJD0123456789012")
    );
}

#[tokio::test]
async fn previews_have_the_page_aspect_and_scale() {
    let Some(renderer) = renderer() else { return };
    let mut page = a4_label_page();
    // A red block (previews are in colour; labels are not).
    page.ops.0.push_str("q 1 0 0 rg 400 600 100 100 re f Q\n");
    let document = pdf_document(pdf(&[page], &PdfOptions::default()));
    let preview = renderer.page_preview(&document, 0, 600).await.unwrap();
    assert_eq!((preview.width_px, preview.height_px), (424, 600));
    let rgb = image::load_from_memory(&preview.png).unwrap().to_rgb8();
    let red = rgb.get_pixel(
        (450.0 * preview.pixels_per_point) as u32,
        (650.0 * preview.pixels_per_point) as u32,
    );
    assert!(red.0[0] > 200 && red.0[1] < 60 && red.0[2] < 60, "{red:?}");
    assert!((preview.pixels_per_point - 600.0 / A4.1).abs() < 1e-6);
    let image = image::load_from_memory(&preview.png).unwrap().to_rgb8();
    assert_eq!(image.dimensions(), (424, 600));
    // The QR code's top-left finder pattern is black at its preview point.
    let (x, y) = (
        172.0 * preview.pixels_per_point,
        252.0 * preview.pixels_per_point,
    );
    let (x, y) = (x.round() as u32, y.round() as u32);
    // The QR has a 4-module quiet zone: its first dark module is at 170 + 4 * 2.2.
    let (qx, qy) = (
        ((170.0 + 9.9) * preview.pixels_per_point).round() as u32,
        ((250.0 + 9.9) * preview.pixels_per_point).round() as u32,
    );
    assert!(
        image.get_pixel(qx, qy).0[0] < 100,
        "QR corner at ({qx}, {qy})"
    );
    assert!(image.get_pixel(x, y).0[0] > 200, "quiet zone at ({x}, {y})");
    // Clamped sizes.
    let small = renderer.page_preview(&document, 0, 1).await.unwrap();
    assert_eq!(small.height_px, 64);
}

#[tokio::test]
async fn a_rotated_page_is_rendered_as_displayed() {
    let Some(renderer) = renderer() else { return };
    // MediaBox 595 x 842 with /Rotate 90: displayed (crop space) 842 x 595.
    let mut page = Page::new(595.0, 842.0).rotated(90);
    page.ops.fill(200.0, 100.0, 10.0, 10.0);
    page.ops.code128(170.0, 130.0, 1.0, 60.0, "ROT90-42");
    page.ops.text(170.0, 230.0, 12.0, "Gedraaide pagina");
    let document = pdf_document(pdf(&[page], &PdfOptions::default()));

    let inspection = renderer.inspect(&document).await.unwrap();
    let size = inspection.pages[0].size;
    assert_eq!((size.width, size.height), (842.0, 595.0));
    assert!(inspection.pages[0].text.contains("Gedraaide pagina"));

    // A 100 % frame from (150, 50): the 10 pt mark at (200..210, 100..110)
    // lands at label points (50..60, 50..60), dots 141..169.
    let crop = Crop::new(0, Rect::new(150.0, 50.0, 288.0, 432.0), Rotation::Upright).unwrap();
    let label = renderer.render_label(&document, &crop).await.unwrap();
    support::save(&label, "rotate90");
    for (x, y) in [(143, 143), (155, 155), (167, 167)] {
        assert!(label.is_black(x, y), "mark at ({x}, {y})");
    }
    for (x, y) in [(138, 155), (172, 155), (155, 138), (155, 172)] {
        assert!(!label.is_black(x, y), "outside the mark at ({x}, {y})");
    }
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some("ROT90-42")
    );
}

#[tokio::test]
async fn a_landscape_label_on_a4_is_suggested_sideways() {
    let Some(renderer) = renderer() else { return };
    let mut page = Page::new(A4.0, A4.1);
    // A 6 x 4 in label lying in the top half, cut line around it.
    page.ops.outline(80.0, 40.0, 432.0, 288.0, 0.0, 0.0);
    page.ops.text(100.0, 75.0, 14.0, "DHL Paket Retoure");
    page.ops
        .code128(100.0, 95.0, 1.0, 60.0, "JVGL0123456789012345");
    page.ops.qr(380.0, 180.0, 2.5, QR_DATA);
    page.ops
        .text(60.0, 450.0, 11.0, "Knip het label uit langs de lijn.");
    let document = pdf_document(pdf(&[page], &PdfOptions::default()));

    let suggestion = renderer.suggest_crop(&document, 0).await.unwrap().unwrap();
    assert_eq!(suggestion.reason, SuggestionReason::LabelOutline);
    assert_eq!(suggestion.crop.rotation(), Rotation::Clockwise90);
    assert!((suggestion.crop.scale_percent() - 100.0).abs() < 1.5);
    let label = renderer
        .render_label(&document, &suggestion.crop)
        .await
        .unwrap();
    support::save(&label, "landscape");
    assert_eq!(
        decode(&label, BarcodeFormat::QR_CODE).as_deref(),
        Some(QR_DATA)
    );
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some("JVGL0123456789012345")
    );
}

#[tokio::test]
async fn multi_page_documents() {
    let Some(renderer) = renderer() else { return };
    let mut first = Page::new(A4.0, A4.1);
    first.ops.text(50.0, 50.0, 12.0, "Pagina een");
    let mut second = Page::new(288.0, 432.0);
    second.ops.code128(20.0, 40.0, 1.0, 80.0, "PAGE-TWO");
    second.ops.text(20.0, 150.0, 12.0, "Pagina twee");
    let third = Page::new(842.0, 595.0);
    let document = pdf_document(pdf(&[first, second, third], &PdfOptions::default()));

    let inspection = renderer.inspect(&document).await.unwrap();
    let sizes: Vec<(f64, f64)> = inspection
        .pages
        .iter()
        .map(|p| (p.size.width, p.size.height))
        .collect();
    assert_eq!(sizes, [(595.276, 841.89), (288.0, 432.0), (842.0, 595.0)]);
    assert_eq!(
        inspection.pages.iter().map(|p| p.index).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert!(inspection.pages[1].text.contains("Pagina twee"));
    assert!(inspection.pages[2].text.is_empty());

    // Page 2 is a 4 x 6 page: the whole page is the label at 100 %.
    let suggestion = renderer.suggest_crop(&document, 1).await.unwrap().unwrap();
    assert_eq!(suggestion.reason, SuggestionReason::WholePage);
    assert_eq!(
        suggestion.crop,
        Crop::fit(1, Size::new(288.0, 432.0), Rotation::Upright)
    );
    let crop = Crop::fit(1, Size::new(288.0, 432.0), Rotation::Upright);
    let label = renderer.render_label(&document, &crop).await.unwrap();
    assert_eq!(
        decode(&label, BarcodeFormat::CODE_128).as_deref(),
        Some("PAGE-TWO")
    );

    // The empty landscape page: no suggestion, a blank label.
    assert_eq!(renderer.suggest_crop(&document, 2).await.unwrap(), None);
    let crop = Crop::fit(2, Size::new(842.0, 595.0), Rotation::Clockwise90);
    let label = renderer.render_label(&document, &crop).await.unwrap();
    assert!(label.warnings().contains(&Warning::Blank));

    // Pages that do not exist, frames that miss the page.
    let missing = Crop::fit(3, Size::new(288.0, 432.0), Rotation::Upright);
    assert_eq!(
        renderer
            .render_label(&document, &missing)
            .await
            .unwrap_err(),
        RenderError::NoSuchPage {
            page_index: 3,
            pages: 3
        }
    );
    assert!(matches!(
        renderer.page_preview(&document, 7, 600).await,
        Err(RenderError::NoSuchPage {
            page_index: 7,
            pages: 3
        })
    ));
    let away = Crop::actual_size(1, (2000.0, 2000.0), Rotation::Upright);
    assert!(matches!(
        renderer.render_label(&document, &away).await,
        Err(RenderError::InvalidCrop(_))
    ));
}

/// Black where `floor(x / 36) + floor(y / 36)` is odd: the fake renderer's
/// page (`FakeRenderer::ink`).
fn checkerboard_ink(page: Size, x: f64, y: f64) -> bool {
    if !(0.0..page.width).contains(&x) || !(0.0..page.height).contains(&y) {
        return false;
    }
    ((x / 36.0).floor() + (y / 36.0).floor()).rem_euclid(2.0) >= 1.0
}

#[tokio::test]
async fn a_vector_checkerboard_matches_the_shared_geometry() {
    let Some(renderer) = renderer() else { return };
    let size = Size::new(612.0, 792.0);
    for rotate in [0, 90] {
        // The squares are drawn in crop space, so the page looks the same
        // whatever its /Rotate.
        let (mw, mh) = if rotate == 90 {
            (792.0, 612.0)
        } else {
            (612.0, 792.0)
        };
        let mut page = Page::new(mw, mh).rotated(rotate);
        for row in 0..22 {
            for col in 0..17 {
                if (row + col) % 2 == 1 {
                    page.ops
                        .fill(f64::from(col) * 36.0, f64::from(row) * 36.0, 36.0, 36.0);
                }
            }
        }
        let document = pdf_document(pdf(&[page], &PdfOptions::default()));
        let crops = [
            Crop::new(0, Rect::new(10.3, 20.7, 288.0, 432.0), Rotation::Upright).unwrap(),
            Crop::new(
                0,
                Rect::new(10.3, 20.7, 432.0, 288.0),
                Rotation::Clockwise90,
            )
            .unwrap(),
            Crop::new(0, Rect::new(50.0, 60.0, 384.0, 576.0), Rotation::UpsideDown).unwrap(),
            Crop::new(
                0,
                Rect::new(100.0, 400.0, 600.0, 400.0),
                Rotation::Clockwise270,
            )
            .unwrap(),
        ];
        for crop in crops {
            let label = renderer.render_label(&document, &crop).await.unwrap();
            let edge = 0.75 * crop.short_side() / 812.0; // three quarters of a dot, in points
            let mut compared = 0;
            for y in 0..LABEL_HEIGHT_DOTS {
                for x in 0..LABEL_WIDTH_DOTS {
                    let (px, py) = crop.dot_to_page(x, y);
                    let near_edge = |v: f64| {
                        let r = v.rem_euclid(36.0);
                        r < edge || 36.0 - r < edge
                    };
                    let near_page_edge = px.abs() < edge
                        || py.abs() < edge
                        || (px - size.width).abs() < edge
                        || (py - size.height).abs() < edge;
                    if near_edge(px) || near_edge(py) || near_page_edge {
                        continue;
                    }
                    compared += 1;
                    assert_eq!(
                        label.is_black(x, y),
                        checkerboard_ink(size, px, py),
                        "/Rotate {rotate}, {crop:?}, dot ({x}, {y}) = page ({px:.2}, {py:.2})"
                    );
                }
            }
            assert!(compared > 900_000, "{compared}");
        }
    }
}

#[tokio::test]
async fn protected_damaged_and_oversized_pdfs_are_typed_errors() {
    let Some(renderer) = renderer() else { return };
    let mut page = Page::new(A4.0, A4.1);
    page.ops.text(50.0, 50.0, 12.0, "Geheim");
    let encrypted = pdf_document(pdf(&[page.clone()], &PdfOptions { encrypted: true }));
    assert_eq!(
        renderer.inspect(&encrypted).await.unwrap_err(),
        RenderError::Encrypted
    );
    let crop = Crop::fit(0, Size::new(A4.0, A4.1), Rotation::Upright);
    assert_eq!(
        renderer.render_label(&encrypted, &crop).await.unwrap_err(),
        RenderError::Encrypted
    );

    let many: Vec<Page> = (0..25).map(|_| page.clone()).collect();
    let many = pdf_document(pdf(&many, &PdfOptions::default()));
    let too_many = RenderError::TooManyPages { pages: 25, max: 20 };
    assert_eq!(renderer.inspect(&many).await.unwrap_err(), too_many);
    assert_eq!(
        renderer.render_label(&many, &crop).await.unwrap_err(),
        too_many
    );
    assert_eq!(renderer.suggest_crop(&many, 0).await.unwrap_err(), too_many);

    let garbage = pdf_document(b"%PDF-1.7\nthis is not a PDF at all\n%%EOF\n".to_vec());
    assert_eq!(
        renderer.inspect(&garbage).await.unwrap_err(),
        RenderError::Unreadable
    );
    let mut cut = pdf(&[page], &PdfOptions::default());
    cut.truncate(cut.len() / 3);
    let cut = pdf_document(cut);
    assert!(matches!(
        renderer.inspect(&cut).await,
        Err(RenderError::Unreadable) | Ok(_)
    ));

    let huge = pdf_document(pdf(&[Page::new(20_000.0, 500.0)], &PdfOptions::default()));
    assert!(matches!(
        renderer.inspect(&huge).await,
        Err(RenderError::PageTooLarge(_))
    ));
}

/// A rendering bomb: a page that draws form 0, which draws form 1 ten
/// times, which draws form 2 ten times... eight levels deep: 10^8 squares
/// from a 2 KiB file. Far slower than any timeout.
fn heavy_pdf() -> Vec<u8> {
    const DEPTH: usize = 8;
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] \
          /Resources << /XObject << /X 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        support::stream(b"/X Do"),
    ];
    for level in 0..DEPTH {
        let body = if level + 1 == DEPTH {
            "0 g 10 10 20 20 re f".to_owned()
        } else {
            (0..10)
                .map(|i| format!("q 1 0 0 1 {} 0 cm /X Do Q", i * 3))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let resources = if level + 1 == DEPTH {
            String::new()
        } else {
            format!("/Resources << /XObject << /X {} 0 R >> >>", 6 + level)
        };
        let mut object = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 595 842] {resources} /Length {} >>\nstream\n",
            body.len()
        )
        .into_bytes();
        object.extend_from_slice(body.as_bytes());
        object.extend_from_slice(b"\nendstream");
        objects.push(object);
    }
    support::raw_pdf(&objects, "")
}

#[tokio::test]
async fn a_pdf_that_takes_too_long_is_killed() {
    let Some(library) = support::pdfium_library() else {
        return;
    };
    let renderer = renderer_with(library, &[], Duration::from_millis(300));
    let document = pdf_document(heavy_pdf());
    let started = Instant::now();
    let crop = Crop::fit(0, Size::new(A4.0, A4.1), Rotation::Upright);
    let err = renderer.render_label(&document, &crop).await.unwrap_err();
    assert_eq!(err, RenderError::Timeout { seconds: 1 });
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

/// The worker-failure tests need no pdfium: these workers never load it.
fn any_file() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_thuis-render-worker"))
}

fn a_pdf() -> thuis_render::Document {
    pdf_document(pdf(&[Page::new(A4.0, A4.1)], &PdfOptions::default()))
}

#[tokio::test]
async fn a_hanging_worker_times_out_and_waiting_does_not_count() {
    let mut config = thuis_render::PdfiumConfig::new(any_file(), support::worker(&["--test-hang"]));
    config.timeout = Duration::from_millis(400);
    config.max_concurrent = 1;
    let renderer = thuis_render::PdfiumRenderer::new(config);
    let document = a_pdf();
    let started = Instant::now();
    let (a, b) = tokio::join!(renderer.inspect(&document), renderer.inspect(&document));
    assert_eq!(a.unwrap_err(), RenderError::Timeout { seconds: 1 });
    assert_eq!(b.unwrap_err(), RenderError::Timeout { seconds: 1 });
    // One after the other: the second waited for the first's slot, and its
    // own 400 ms started only then.
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(800), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
}

#[tokio::test]
async fn a_crashing_worker_is_an_internal_error() {
    let renderer = renderer_with(any_file(), &["--test-crash"], Duration::from_secs(10));
    let err = renderer.inspect(&a_pdf()).await.unwrap_err();
    assert!(
        matches!(&err, RenderError::Internal(m) if m.contains("signal")),
        "{err:?}"
    );
}

/// A worker that runs out of its memory dies, and the document is too large
/// to render here: a typed error (422), not a server fault (500).
#[tokio::test]
async fn a_worker_over_its_memory_limit_is_too_large() {
    let mut config =
        thuis_render::PdfiumConfig::new(any_file(), support::worker(&["--test-alloc"]));
    config.memory_limit_bytes = 64 * 1024 * 1024;
    let renderer = thuis_render::PdfiumRenderer::new(config);
    let err = renderer.inspect(&a_pdf()).await.unwrap_err();
    assert!(matches!(err, RenderError::PageTooLarge(_)), "{err:?}");
}

#[tokio::test]
async fn a_library_that_is_not_pdfium_is_unavailable() {
    // The real worker, pointed at a file that is not a shared library.
    let renderer = renderer_with(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
        &[],
        Duration::from_secs(10),
    );
    let err = renderer.inspect(&a_pdf()).await.unwrap_err();
    assert!(
        matches!(err, RenderError::RendererUnavailable(_)),
        "{err:?}"
    );
    // The start-up check says the same.
    let err = renderer.self_check().await.unwrap_err();
    assert!(
        matches!(err, RenderError::RendererUnavailable(_)),
        "{err:?}"
    );
}

#[tokio::test]
async fn the_self_check_passes_with_the_real_library() {
    let Some(renderer) = renderer() else { return };
    renderer.self_check().await.unwrap();
}

#[tokio::test]
async fn a_worker_that_cannot_start_is_unavailable() {
    let config = thuis_render::PdfiumConfig::new(
        any_file(),
        thuis_render::WorkerCommand {
            program: "/nonexistent/thuis".into(),
            args: Vec::new(),
        },
    );
    let renderer = thuis_render::PdfiumRenderer::new(config);
    let err = renderer.inspect(&a_pdf()).await.unwrap_err();
    assert!(
        matches!(err, RenderError::RendererUnavailable(_)),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_worker_that_answers_nonsense_is_an_internal_error() {
    // `/bin/echo` "answers" with its arguments.
    let config = thuis_render::PdfiumConfig::new(
        any_file(),
        thuis_render::WorkerCommand {
            program: "/bin/echo".into(),
            args: vec!["nonsense".into()],
        },
    );
    let renderer = thuis_render::PdfiumRenderer::new(config);
    let err = renderer.inspect(&a_pdf()).await.unwrap_err();
    assert!(
        matches!(&err, RenderError::Internal(m) if m.contains("unreadable")),
        "{err:?}"
    );
}

#[test]
fn the_worker_sandbox_shuts_out_files_and_sockets() {
    let worker = env!("CARGO_BIN_EXE_thuis-render-worker");
    let output = std::process::Command::new(worker)
        .args([
            "--test-sandbox",
            "--library",
            worker,
            "--memory-limit-bytes",
        ])
        .arg((512_u64 * 1024 * 1024).to_string())
        .output()
        .unwrap();
    match output.status.code() {
        Some(0) => {}
        Some(4) => eprintln!("note: this kernel has no Landlock; the sandbox is not checked"),
        other => panic!(
            "sandbox check failed ({other:?}): {}",
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

/// Time and peak memory per operation on the A4 label page (numbers for
/// CONVENTIONS.md). Run on a release build:
/// `cargo test -p thuis-render --release --test pdf measure -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn measure_a_typical_a4_label() {
    let Some(library) = support::pdfium_library() else {
        return;
    };
    let report = std::env::temp_dir().join(format!("thuis-render-measure-{}", std::process::id()));
    let time_worker = thuis_render::WorkerCommand {
        program: "/usr/bin/time".into(),
        args: vec![
            "-f".into(),
            "%M".into(),
            "-o".into(),
            report.clone().into(),
            env!("CARGO_BIN_EXE_thuis-render-worker").into(),
        ],
    };
    let renderer =
        thuis_render::PdfiumRenderer::new(thuis_render::PdfiumConfig::new(library, time_worker));
    // The vector A4 label page, and the same page as a 200 dpi gray scan
    // (an image over the whole page).
    let vector = pdf_document(pdf(&[a4_label_page()], &PdfOptions::default()));
    let mut scanned = Page::new(A4.0, A4.1);
    let (sw, sh) = (1654_u32, 2339_u32);
    scanned.images.push(support::GrayImage {
        width: sw,
        height: sh,
        pixels: (0..sw * sh)
            .map(|i| if (i / 7) % 5 == 0 { 40 } else { 250 })
            .collect(),
    });
    scanned.ops.image(0, 0.0, 0.0, A4.0, A4.1);
    let scanned = pdf_document(pdf(&[scanned], &PdfOptions::default()));
    for (name, document) in [("vector", &vector), ("scan", &scanned)] {
        println!("{name}: {} KiB", document.bytes().len() / 1024);
        measure(&renderer, document, &report).await;
    }
    let _ = std::fs::remove_file(report);
}

#[allow(clippy::print_stdout)] // the measurement's report
async fn measure(
    renderer: &thuis_render::PdfiumRenderer,
    document: &thuis_render::Document,
    report: &std::path::Path,
) {
    let fit = renderer
        .suggest_crop(document, 0)
        .await
        .unwrap()
        .unwrap()
        .crop;
    for op in ["inspect", "suggest", "preview", "label"] {
        let mut times = Vec::new();
        let mut peak_kb = 0_u64;
        for _ in 0..5 {
            let started = Instant::now();
            match op {
                "inspect" => drop(renderer.inspect(document).await.unwrap()),
                "suggest" => drop(renderer.suggest_crop(document, 0).await.unwrap()),
                "preview" => drop(renderer.page_preview(document, 0, 1200).await.unwrap()),
                _ => drop(renderer.render_label(document, &fit).await.unwrap()),
            }
            times.push(started.elapsed().as_secs_f64() * 1000.0);
            let kb: u64 = std::fs::read_to_string(report)
                .unwrap()
                .lines()
                .last()
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            peak_kb = peak_kb.max(kb);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{op:8} median {:6.1} ms, max {:6.1} ms, worker peak RSS {:5.1} MiB",
            times[2],
            times[4],
            peak_kb as f64 / 1024.0
        );
    }
}
