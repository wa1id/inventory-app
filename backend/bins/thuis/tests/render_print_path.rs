//! A rendered label reaches the printer dot for dot: the PNG that
//! `thuis_render::LabelBitmap::png` gives (what the returns module hands to
//! the print pipeline) decodes in the kernel's printing raster to exactly
//! the label's packed dots, and the ZPL carries those bytes unchanged.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use thuis_kernel::printing::{raster, zpl};
use thuis_render::LabelBitmap;
use thuis_render::limits::{LABEL_HEIGHT_DOTS, LABEL_WIDTH_DOTS};

/// Thin bars, a checkerboard, single dots at the corners and a gray ramp
/// around the threshold.
fn label() -> LabelBitmap {
    let (w, h) = (LABEL_WIDTH_DOTS as usize, LABEL_HEIGHT_DOTS as usize);
    let mut gray = vec![255_u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let ink = match y {
                // One-dot bars and gaps: the finest a barcode can be.
                0..200 => x % 2 == 0 && x > 20 && x < 790,
                200..600 => (x / 7 + y / 7) % 2 == 1,
                600..900 => (x + y) % 5 == 0,
                _ => false,
            };
            if ink {
                gray[y * w + x] = 0;
            }
        }
        // A ramp: values 0..=255 across the row, from y 900.
        if (900..1000).contains(&y) {
            for (x, value) in (0..=255_u8).enumerate() {
                gray[y * w + 300 + x] = value;
            }
        }
    }
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        gray[y * w + x] = 0;
    }
    LabelBitmap::from_gray(&gray, 100.0, Vec::new()).unwrap()
}

#[test]
fn the_label_png_is_the_printed_bitmap() {
    let label = label();
    let bitmap = raster::image_to_bitmap(label.png()).unwrap();
    assert_eq!((bitmap.width(), bitmap.height()), (812, 1218));
    assert_eq!(bitmap.as_bytes(), label.packed());
    for (x, y) in [
        (0, 0),
        (811, 0),
        (0, 1217),
        (811, 1217),
        (22, 100),
        (427, 950),
    ] {
        assert_eq!(
            bitmap.is_black(x, y),
            label.is_black(x, y),
            "dot ({x}, {y})"
        );
    }
    // The ramp: values below 128 print, 128 and up do not, in both.
    assert!(label.is_black(300 + 127, 950) && !label.is_black(300 + 128, 950));

    let zpl = zpl::graphic_label(&bitmap, 1).unwrap();
    let hex: String = label.packed().iter().map(|b| format!("{b:02X}")).collect();
    assert!(
        zpl.to_uppercase().contains(&hex),
        "the ^GFA data is the packed label"
    );
    assert!(zpl.contains("^GFA,124236,124236,102,"));
    zpl::validate(zpl.as_bytes()).unwrap();
}

/// The pdfium library for tests (as in `crates/render/tests/support`):
/// `THUIS_TEST_PDFIUM_LIBRARY`, else `scripts/fetch-pdfium.sh`'s cache;
/// skipped without it unless `THUIS_TEST_PDFIUM_REQUIRED=1`.
fn pdfium_library() -> Option<std::path::PathBuf> {
    let explicit = std::env::var_os("THUIS_TEST_PDFIUM_LIBRARY").filter(|v| !v.is_empty());
    let path = explicit.map(std::path::PathBuf::from).or_else(|| {
        let cache = std::env::var_os("THUIS_PDFIUM_CACHE")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_CACHE_HOME")
                    .map(|d| std::path::PathBuf::from(d).join("thuis/pdfium"))
            })
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| std::path::PathBuf::from(h).join(".cache/thuis/pdfium"))
            })?;
        Some(cache.join("8179/lib/libpdfium.so"))
    });
    match path.filter(|p| p.is_file()) {
        Some(path) => Some(path),
        None if std::env::var("THUIS_TEST_PDFIUM_REQUIRED").as_deref() == Ok("1") => {
            panic!("THUIS_TEST_PDFIUM_REQUIRED=1 but no libpdfium: run scripts/fetch-pdfium.sh")
        }
        None => {
            eprintln!("note: skipped, no libpdfium (run scripts/fetch-pdfium.sh)");
            None
        }
    }
}

/// A 4 x 6 in page with a black square 1 in from the top-left corner.
fn square_pdf() -> Vec<u8> {
    let content = "0 g 72 288 72 72 re f\n";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 288 432] /Contents 4 0 R >>".to_owned(),
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ),
    ];
    let mut out = String::from("%PDF-1.7\n");
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{object}\nendobj\n", i + 1));
    }
    let xref = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for offset in offsets {
        out.push_str(&format!("{offset:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
        objects.len() + 1
    ));
    out.into_bytes()
}

#[tokio::test]
async fn the_thuis_binary_is_the_render_worker() {
    use thuis_render::{
        Crop, Document, MediaType, PdfiumConfig, PdfiumRenderer, Renderer, Rotation, Size,
        WorkerCommand,
    };
    let Some(library) = pdfium_library() else {
        return;
    };
    let worker = WorkerCommand::thuis(env!("CARGO_BIN_EXE_thuis").into());
    let renderer = PdfiumRenderer::new(PdfiumConfig::new(library, worker));
    let document = Document::new(square_pdf().into(), MediaType::Pdf).unwrap();
    let inspection = renderer.inspect(&document).await.unwrap();
    assert_eq!(inspection.pages[0].size, Size::new(288.0, 432.0));

    let crop = Crop::fit(0, Size::new(288.0, 432.0), Rotation::Upright);
    let label = renderer.render_label(&document, &crop).await.unwrap();
    // The square is 1 in (203 dots) from the left and top, 203 dots wide.
    for (x, y, black) in [
        (202, 300, false),
        (204, 300, true),
        (300, 202, false),
        (300, 204, true),
        (404, 404, true),
        (407, 300, false),
    ] {
        assert_eq!(label.is_black(x, y), black, "dot ({x}, {y})");
    }
    let bitmap = raster::image_to_bitmap(label.png()).unwrap();
    assert_eq!(bitmap.as_bytes(), label.packed());
}
