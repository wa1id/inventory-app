//! Test fixtures made on the fly: small PDFs written by hand (an xref
//! table, uncompressed content streams), vector barcodes drawn from
//! rxing's encoders, barcode decoding of rendered labels, and the way to
//! the pdfium library.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    // Fixture geometry: small, positive numbers.
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use rxing::{BarcodeFormat, DecodeHints, Writer};
use thuis_render::{Document, LabelBitmap, MediaType, PdfiumConfig, PdfiumRenderer, WorkerCommand};

/// pdfium-binaries release that scripts/fetch-pdfium.sh installs.
pub const PDFIUM_VERSION: &str = "8179";

/// The library for the tests: `THUIS_TEST_PDFIUM_LIBRARY`, else where
/// `scripts/fetch-pdfium.sh` puts it. `None` (the test is skipped, with a
/// note) unless `THUIS_TEST_PDFIUM_REQUIRED=1`, which CI sets: then a
/// missing library fails the test.
pub fn pdfium_library() -> Option<PathBuf> {
    let explicit = std::env::var_os("THUIS_TEST_PDFIUM_LIBRARY").filter(|v| !v.is_empty());
    let path = explicit.map(PathBuf::from).or_else(|| {
        let cache = std::env::var_os("THUIS_PDFIUM_CACHE")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_CACHE_HOME").map(|d| PathBuf::from(d).join("thuis/pdfium"))
            })
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache/thuis/pdfium"))
            })?;
        Some(cache.join(PDFIUM_VERSION).join("lib/libpdfium.so"))
    });
    match path.filter(|p| p.is_file()) {
        Some(path) => Some(path),
        None if std::env::var("THUIS_TEST_PDFIUM_REQUIRED").as_deref() == Ok("1") => {
            panic!("THUIS_TEST_PDFIUM_REQUIRED=1 but no libpdfium: run scripts/fetch-pdfium.sh")
        }
        None => {
            eprintln!(
                "note: skipped, no libpdfium (run scripts/fetch-pdfium.sh or set THUIS_TEST_PDFIUM_LIBRARY)"
            );
            None
        }
    }
}

/// The crate's own worker executable.
pub fn worker(extra: &[&str]) -> WorkerCommand {
    WorkerCommand {
        program: env!("CARGO_BIN_EXE_thuis-render-worker").into(),
        args: extra.iter().map(Into::into).collect(),
    }
}

/// A renderer on the real library, or `None` (skip) when there is none.
pub fn renderer() -> Option<PdfiumRenderer> {
    let library = pdfium_library()?;
    Some(PdfiumRenderer::new(PdfiumConfig::new(library, worker(&[]))))
}

/// A renderer with a custom timeout and worker flags; the "library" is any
/// existing file when the worker never loads it.
pub fn renderer_with(library: PathBuf, extra: &[&str], timeout: Duration) -> PdfiumRenderer {
    let mut config = PdfiumConfig::new(library, worker(extra));
    config.timeout = timeout;
    PdfiumRenderer::new(config)
}

pub fn pdf_document(bytes: Vec<u8>) -> Document {
    Document::new(Bytes::from(bytes), MediaType::Pdf).unwrap()
}

/// A4 in points, exactly (pdfium reports it rounded to f32).
pub const A4: (f64, f64) = (595.276, 841.89);

/// One page: its MediaBox `[0 0 w h]`, `/Rotate`, and drawing operators in
/// **crop space** (points, origin top-left of the page as displayed, y
/// down). The writer adds the matrix from crop space to user space, so the
/// same drawing code works on rotated pages. Draw text with [`Ops::text`].
#[derive(Debug, Clone)]
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub rotate: i32,
    pub ops: Ops,
    /// Gray images, drawn with [`Ops::image`] by index.
    pub images: Vec<GrayImage>,
}

/// An 8-bit gray image XObject (stored uncompressed).
#[derive(Debug, Clone)]
pub struct GrayImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl GrayImage {
    /// A white image with a Code 128 of `data`, `px` pixels a module,
    /// bars `bar_px` high, after a quiet zone.
    pub fn code128(data: &str, px: u32, bar_px: u32) -> Self {
        let modules = code128_modules(data);
        let width = modules.len() as u32 * px;
        let mut pixels = vec![255_u8; (width * bar_px) as usize];
        for (i, black) in modules.iter().enumerate() {
            if *black {
                for y in 0..bar_px {
                    for x in 0..px {
                        pixels[(y * width + i as u32 * px + x) as usize] = 0;
                    }
                }
            }
        }
        Self {
            width,
            height: bar_px,
            pixels,
        }
    }
}

impl Page {
    pub fn new(width: f64, height: f64) -> Self {
        Self {
            width,
            height,
            rotate: 0,
            ops: Ops::default(),
            images: Vec::new(),
        }
    }

    pub fn rotated(mut self, rotate: i32) -> Self {
        self.rotate = rotate;
        self
    }

    /// Crop space to user space for this page's `/Rotate`.
    fn crop_to_user(&self) -> String {
        let (w, h) = (self.width, self.height);
        match self.rotate.rem_euclid(360) {
            0 => format!("1 0 0 -1 0 {h} cm"),
            90 => "0 1 1 0 0 0 cm".to_owned(),
            180 => format!("-1 0 0 1 {w} 0 cm"),
            270 => format!("0 -1 -1 0 {w} {h} cm"),
            other => panic!("rotation {other}"),
        }
    }
}

/// Content-stream operators in crop space.
#[derive(Debug, Clone, Default)]
pub struct Ops(pub String);

impl Ops {
    pub fn fill(&mut self, x: f64, y: f64, w: f64, h: f64) -> &mut Self {
        writeln!(self.0, "{x:.4} {y:.4} {w:.4} {h:.4} re f").unwrap();
        self
    }

    /// Image `index` of the page, upright, in the box `(x, y, w, h)`.
    pub fn image(&mut self, index: usize, x: f64, y: f64, w: f64, h: f64) -> &mut Self {
        writeln!(self.0, "q {w} 0 0 {} {x} {} cm /Im{index} Do Q", -h, y + h).unwrap();
        self
    }

    pub fn gray(&mut self, level: f64) -> &mut Self {
        writeln!(self.0, "{level} g").unwrap();
        self
    }

    /// A rectangle outline, dashed `on`/`off` points (0 for solid).
    pub fn outline(&mut self, x: f64, y: f64, w: f64, h: f64, on: f64, off: f64) -> &mut Self {
        if on > 0.0 {
            writeln!(self.0, "[{on} {off}] 0 d").unwrap();
        }
        writeln!(self.0, "0.8 w {x} {y} {w} {h} re S [] 0 d").unwrap();
        self
    }

    /// Text with its baseline at `y` (upright as displayed).
    pub fn text(&mut self, x: f64, y: f64, size: f64, text: &str) -> &mut Self {
        let escaped = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        writeln!(
            self.0,
            "BT /F1 {size} Tf 1 0 0 -1 {x} {y} Tm ({escaped}) Tj ET"
        )
        .unwrap();
        self
    }

    /// A Code 128 barcode of `data`, modules `module` points wide, bars
    /// `height` points high, its top-left at `(x, y)`; returns its width.
    pub fn code128(&mut self, x: f64, y: f64, module: f64, height: f64, data: &str) -> f64 {
        let modules = code128_modules(data);
        for (start, len) in runs(&modules) {
            self.fill(x + start as f64 * module, y, len as f64 * module, height);
        }
        modules.len() as f64 * module
    }

    /// A Code 128 barcode turned 90 degrees clockwise (bars horizontal,
    /// read from top to bottom): `height` is how wide the bars are.
    pub fn code128_turned(&mut self, x: f64, y: f64, module: f64, height: f64, data: &str) -> f64 {
        let modules = code128_modules(data);
        for (start, len) in runs(&modules) {
            self.fill(x, y + start as f64 * module, height, len as f64 * module);
        }
        modules.len() as f64 * module
    }

    /// A QR code of `data`, modules `module` points, top-left at `(x, y)`;
    /// returns its side.
    pub fn qr(&mut self, x: f64, y: f64, module: f64, data: &str) -> f64 {
        let matrix = rxing::MultiFormatWriter
            .encode(data, &BarcodeFormat::QR_CODE, 0, 0)
            .unwrap();
        for row in 0..matrix.getHeight() {
            let modules: Vec<bool> = (0..matrix.getWidth()).map(|c| matrix.get(c, row)).collect();
            for (start, len) in runs(&modules) {
                self.fill(
                    x + start as f64 * module,
                    y + f64::from(row) * module,
                    len as f64 * module,
                    module,
                );
            }
        }
        f64::from(matrix.getWidth()) * module
    }
}

fn code128_modules(data: &str) -> Vec<bool> {
    let matrix = rxing::MultiFormatWriter
        .encode(data, &BarcodeFormat::CODE_128, 0, 0)
        .unwrap();
    (0..matrix.getWidth()).map(|c| matrix.get(c, 0)).collect()
}

/// Runs of `true`: (start, length).
fn runs(modules: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < modules.len() {
        if modules[i] {
            let start = i;
            while i < modules.len() && modules[i] {
                i += 1;
            }
            out.push((start, i - start));
        } else {
            i += 1;
        }
    }
    out
}

/// Options for the whole file.
#[derive(Debug, Clone, Default)]
pub struct PdfOptions {
    /// Add a standard-security `/Encrypt` dictionary whose user password is
    /// not empty (the content is never decrypted: opening must fail first).
    pub encrypted: bool,
}

/// Writes a PDF with these pages (Helvetica as /F1 on every page).
pub fn pdf(pages: &[Page], options: &PdfOptions) -> Vec<u8> {
    // 1 catalog, 2 pages, 3 font, then (page, content) per page, then the
    // pages' images, then encrypt.
    let mut objects: Vec<Vec<u8>> = Vec::new();
    let mut next_image = 4 + 2 * pages.len();
    let image_ids: Vec<Vec<usize>> = pages
        .iter()
        .map(|page| {
            let ids: Vec<usize> = (next_image..next_image + page.images.len()).collect();
            next_image += page.images.len();
            ids
        })
        .collect();
    let page_ids: Vec<usize> = (0..pages.len()).map(|i| 4 + 2 * i).collect();
    let kids: String = page_ids.iter().map(|id| format!("{id} 0 R ")).collect();
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()).into_bytes());
    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    for (i, page) in pages.iter().enumerate() {
        let content_id = 5 + 2 * i;
        let xobjects: String = image_ids[i]
            .iter()
            .enumerate()
            .map(|(n, id)| format!("/Im{n} {id} 0 R "))
            .collect();
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Rotate {} \
                 /Resources << /Font << /F1 3 0 R >> /XObject << {xobjects}>> >> \
                 /Contents {content_id} 0 R >>",
                page.width, page.height, page.rotate
            )
            .into_bytes(),
        );
        let body = format!("q {}\n{}Q\n", page.crop_to_user(), page.ops.0);
        objects.push(stream(body.as_bytes()));
    }
    for page in pages {
        for image in &page.images {
            let mut object = format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} \
                 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {} >>\nstream\n",
                image.width,
                image.height,
                image.pixels.len()
            )
            .into_bytes();
            object.extend_from_slice(&image.pixels);
            object.extend_from_slice(b"\nendstream");
            objects.push(object);
        }
    }
    let encrypt_id = objects.len() + 1;
    if options.encrypted {
        let hex32 = "5A".repeat(16) + &"C3".repeat(16);
        objects.push(
            format!(
                "<< /Filter /Standard /V 1 /R 2 /Length 40 /O <{hex32}> /U <{hex32}> /P -3904 >>"
            )
            .into_bytes(),
        );
    }
    let encrypt = if options.encrypted {
        format!(
            " /Encrypt {encrypt_id} 0 R /ID [<00112233445566778899AABBCCDDEEFF> <00112233445566778899AABBCCDDEEFF>]"
        )
    } else {
        String::new()
    };
    raw_pdf(&objects, &encrypt)
}

/// A PDF of these objects (numbered from 1; object 1 is the catalog), the
/// cross-reference table and a trailer with `trailer_extra` added.
pub fn raw_pdf(objects: &[Vec<u8>], trailer_extra: &str) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(object);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for offset in offsets {
        writeln!(table, "{offset:010} 00000 n ").unwrap();
    }
    out.extend_from_slice(table.as_bytes());
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R{trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// A stream object with this body.
pub fn stream(body: &[u8]) -> Vec<u8> {
    let mut out = format!("<< /Length {} >>\nstream\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Decodes one barcode of `format` from a rendered label (its 1-bit dots,
/// with a white border so the quiet zone is never cut off).
pub fn decode(label: &LabelBitmap, format: BarcodeFormat) -> Option<String> {
    let (w, h) = (812_u32, 1218_u32);
    let border = 40;
    let (bw, bh) = (w + 2 * border, h + 2 * border);
    let mut luma = vec![255_u8; (bw * bh) as usize];
    for y in 0..h {
        for x in 0..w {
            if label.is_black(x, y) {
                luma[((y + border) * bw + x + border) as usize] = 0;
            }
        }
    }
    let mut hints = DecodeHints::default();
    rxing::helpers::detect_in_luma_with_hints(luma, bw, bh, Some(format), &mut hints)
        .ok()
        .map(|r| r.getText().to_owned())
}

/// The label as a PNG file next to the test binary, for looking at it.
pub fn save(label: &LabelBitmap, name: &str) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let _ = std::fs::write(dir.join(format!("{name}.png")), label.png());
}
