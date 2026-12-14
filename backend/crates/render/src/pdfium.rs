//! The production renderer (render.md, "PdfiumRenderer").
//!
//! PDFs are opened by pdfium in a **child process**, one per operation: the
//! `thuis` binary re-executed as `thuis render-worker --library <path>
//! --memory-limit-bytes <n>` ([`crate::worker`]). The child limits its own
//! address space and sandboxes itself, the parent kills it after
//! [`PdfiumConfig::timeout`], and at most [`PdfiumConfig::max_concurrent`]
//! run at once. A crash, a hang or nonsense on stdout becomes a typed
//! [`RenderError`], never a problem for the server process.
//!
//! PNG and JPEG previews and labels go to the same worker (decoded there
//! with the `image` crate, without pdfium, [`crate::picture`]): a decoded
//! photo can take hundreds of megabytes, which must count against the
//! worker's limit, not the server's. Only an image's header is read in this
//! process (its size, for inspect and suggest).
//!
//! A call waits at most [`PdfiumConfig::queue_wait`] for a free slot, then
//! fails as [`RenderError::Busy`].

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;

use crate::error::RenderError;
use crate::geometry::{Crop, Rotation, Size};
use crate::limits::{MAX_CONCURRENT, MEMORY_LIMIT_BYTES, PACKED_LEN, QUEUE_WAIT, TIMEOUT};
use crate::protocol::{self, Request, Response};
use crate::raster;
use crate::{
    Document, Inspection, LabelBitmap, MediaType, PageInfo, PagePreview, RenderFuture, Renderer,
    Suggestion, SuggestionReason,
};

/// Where the image keeps `libpdfium.so`; the default of
/// `THUIS_PDFIUM_LIBRARY`.
pub const DEFAULT_LIBRARY_PATH: &str = "/usr/local/lib/libpdfium.so";

/// The environment variable `bins/thuis` reads the library path from.
pub const LIBRARY_ENV: &str = "THUIS_PDFIUM_LIBRARY";

/// The first bytes of a worker's stderr that are logged.
const STDERR_LOG_BYTES: usize = 4096;

/// A blank 4 x 6 in one-page PDF with a correct cross-reference table: what
/// [`PdfiumRenderer::self_check`] reads.
pub const SELF_CHECK_PDF: &[u8] = b"%PDF-1.4\n\
1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n\
2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n\
3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 288 432] >>\nendobj\n\
xref\n0 4\n\
0000000000 65535 f \n\
0000000009 00000 n \n\
0000000058 00000 n \n\
0000000115 00000 n \n\
trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n186\n%%EOF\n";

/// How to start a worker process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerCommand {
    /// The executable: in production the `thuis` binary itself
    /// (`std::env::current_exe()`, taken by `bins/thuis`).
    pub program: PathBuf,
    /// Arguments before the worker's own flags: `["render-worker"]` for the
    /// `thuis` binary. The renderer appends `--library <path>
    /// --memory-limit-bytes <n>`.
    pub args: Vec<OsString>,
}

impl WorkerCommand {
    /// The hidden `thuis` subcommand that runs [`crate::worker::run`].
    pub const SUBCOMMAND: &'static str = "render-worker";

    /// `program render-worker`.
    pub fn thuis(program: PathBuf) -> Self {
        Self {
            program,
            args: vec![OsString::from(Self::SUBCOMMAND)],
        }
    }
}

/// Everything the production renderer needs; built by `bins/thuis` from
/// `THUIS_PDFIUM_LIBRARY` (default `/usr/local/lib/libpdfium.so`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfiumConfig {
    /// Absolute path of `libpdfium.so` (pdfium-binaries, pinned).
    pub library_path: PathBuf,
    /// How to start the worker.
    pub worker: WorkerCommand,
    /// Per operation; the child is killed after it.
    pub timeout: Duration,
    /// `RLIMIT_AS` the child sets on itself before loading pdfium.
    pub memory_limit_bytes: u64,
    /// Children at once; further operations wait their turn (the wait
    /// does not count towards `timeout`).
    pub max_concurrent: usize,
    /// The longest wait for a turn; then [`RenderError::Busy`].
    pub queue_wait: Duration,
}

impl PdfiumConfig {
    /// The defaults from [`crate::limits`].
    pub fn new(library_path: PathBuf, worker: WorkerCommand) -> Self {
        Self {
            library_path,
            worker,
            timeout: TIMEOUT,
            memory_limit_bytes: MEMORY_LIMIT_BYTES,
            max_concurrent: MAX_CONCURRENT,
            queue_wait: QUEUE_WAIT,
        }
    }

    /// The library path from the value of [`LIBRARY_ENV`]: unset or empty
    /// means [`DEFAULT_LIBRARY_PATH`]; a relative path is refused (the
    /// message names the variable). Whether the file exists is checked at
    /// first use, so `thuis serve` starts without pdfium in development.
    pub fn library_path_from_env(value: Option<&OsStr>) -> Result<PathBuf, String> {
        match value {
            None => Ok(PathBuf::from(DEFAULT_LIBRARY_PATH)),
            Some(value) if value.is_empty() => Ok(PathBuf::from(DEFAULT_LIBRARY_PATH)),
            Some(value) => {
                let path = PathBuf::from(value);
                if path.is_absolute() {
                    Ok(path)
                } else {
                    Err(format!(
                        "{LIBRARY_ENV} must be an absolute path, not {}",
                        path.display()
                    ))
                }
            }
        }
    }
}

/// pdfium behind a process boundary. Cheap to construct (touches no files);
/// a missing library shows up as [`RenderError::RendererUnavailable`] on
/// first use.
#[derive(Debug)]
pub struct PdfiumRenderer {
    config: PdfiumConfig,
    slots: Arc<Semaphore>,
}

impl PdfiumRenderer {
    /// A renderer with this configuration.
    pub fn new(config: PdfiumConfig) -> Self {
        let slots = Arc::new(Semaphore::new(config.max_concurrent.max(1)));
        Self { config, slots }
    }

    /// Its configuration.
    pub fn config(&self) -> &PdfiumConfig {
        &self.config
    }

    /// Whether PDF labels work here: the library exists, and a worker
    /// starts, loads it, sandboxes itself and reads a built-in one-page PDF
    /// ([`SELF_CHECK_PDF`]). The server runs it once at start-up for the
    /// System page (`render.pdfium`); a missing library is
    /// [`RenderError::RendererUnavailable`] with the reason.
    pub async fn self_check(&self) -> Result<(), RenderError> {
        let document = Document::new(Bytes::from_static(SELF_CHECK_PDF), MediaType::Pdf)?;
        let inspection = self.inspect_pdf(&document).await?;
        if inspection.pages.len() == 1 {
            Ok(())
        } else {
            Err(unexpected())
        }
    }

    async fn inspect_pdf(&self, document: &Document) -> Result<Inspection, RenderError> {
        match self.call(&Request::Inspect, document, true).await? {
            (Response::Inspected { pages }, _) => {
                if pages.is_empty() {
                    return Err(RenderError::Unreadable);
                }
                Ok(Inspection {
                    media_type: MediaType::Pdf,
                    pages: pages.into_iter().map(PageInfo::from).collect(),
                })
            }
            _ => Err(unexpected()),
        }
    }

    /// A page picture from a worker (pdfium for a PDF, the image decoder
    /// for a PNG or JPEG).
    async fn preview_in_worker(
        &self,
        document: &Document,
        page_index: u32,
        max_px: u32,
    ) -> Result<PagePreview, RenderError> {
        let request = Request::Preview { page_index, max_px };
        let pdf = document.media_type() == MediaType::Pdf;
        match self.call(&request, document, pdf).await? {
            (
                Response::Preview {
                    width_px,
                    height_px,
                    pixels_per_point,
                },
                png,
            ) if png.starts_with(b"\x89PNG") => Ok(PagePreview {
                png: Bytes::from(png),
                width_px,
                height_px,
                pixels_per_point,
            }),
            _ => Err(unexpected()),
        }
    }

    /// The label's dots from a worker (as [`Self::preview_in_worker`]).
    async fn label_in_worker(
        &self,
        document: &Document,
        crop: &Crop,
    ) -> Result<LabelBitmap, RenderError> {
        let request = Request::Label {
            page_index: crop.page_index(),
            rect: crop.rect(),
            rotation: crop.rotation(),
        };
        let media_type = document.media_type();
        let pdf = media_type == MediaType::Pdf;
        match self.call(&request, document, pdf).await? {
            (
                Response::Label {
                    page_width,
                    page_height,
                },
                packed,
            ) if packed.len() == PACKED_LEN => {
                let crop = *crop;
                let page = Size::new(page_width, page_height);
                blocking(move || {
                    LabelBitmap::from_packed(
                        packed,
                        crop.scale_percent(),
                        crop.warnings(media_type, page),
                    )
                })
                .await
            }
            _ => Err(unexpected()),
        }
    }

    async fn suggest_pdf(
        &self,
        document: &Document,
        page_index: u32,
    ) -> Result<Option<Suggestion>, RenderError> {
        match self
            .call(&Request::Suggest { page_index }, document, true)
            .await?
        {
            (Response::Suggested { suggestion: None }, _) => Ok(None),
            (
                Response::Suggested {
                    suggestion: Some(found),
                },
                _,
            ) => Ok(Some(Suggestion {
                crop: Crop::new(found.page_index, found.rect, found.rotation)?,
                reason: found.reason,
            })),
            _ => Err(unexpected()),
        }
    }

    /// A turn: one of [`PdfiumConfig::max_concurrent`] slots, waited for at
    /// most [`PdfiumConfig::queue_wait`].
    async fn turn(&self) -> Result<tokio::sync::OwnedSemaphorePermit, RenderError> {
        match tokio::time::timeout(self.config.queue_wait, self.slots.clone().acquire_owned()).await
        {
            Ok(Ok(permit)) => Ok(permit),
            Ok(Err(_)) => Err(RenderError::Internal(
                "the renderer is shutting down".to_owned(),
            )),
            Err(_) => {
                tracing::warn!(
                    wait_ms = millis(self.config.queue_wait),
                    "every render slot stayed busy; refused"
                );
                Err(RenderError::Busy)
            }
        }
    }

    /// One worker process for one request: start it, send the request,
    /// read the response, within the timeout. `pdf`: the worker loads
    /// pdfium, so the library must be there (an image needs none).
    async fn call(
        &self,
        request: &Request,
        document: &Document,
        pdf: bool,
    ) -> Result<(Response, Vec<u8>), RenderError> {
        let library = &self.config.library_path;
        if pdf
            && !tokio::fs::metadata(library)
                .await
                .is_ok_and(|meta| meta.is_file())
        {
            return Err(RenderError::RendererUnavailable(format!(
                "libpdfium not found at {}",
                library.display()
            )));
        }
        let _slot = self.turn().await?;
        let head = protocol::frame_head(request, document.bytes().len())
            .map_err(|err| RenderError::Internal(format!("request: {err}")))?;
        let mut child = worker_command(&self.config).spawn().map_err(|err| {
            RenderError::RendererUnavailable(format!(
                "the render worker {} could not start: {err}",
                self.config.worker.program.display()
            ))
        })?;
        let (Some(mut stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(RenderError::Internal(
                "the render worker has no pipes".to_owned(),
            ));
        };
        let document_bytes = document.bytes().clone();
        let started = Instant::now();
        let exchange = async {
            let write = async move {
                // A worker that dies early closes its stdin: the result
                // then comes from its exit status, not from this write.
                let _ = stdin.write_all(&head).await;
                let _ = stdin.write_all(&document_bytes).await;
                let _ = stdin.shutdown().await;
            };
            let ((), out, err) = tokio::join!(
                write,
                read_capped(stdout, protocol::MAX_RESPONSE_FRAME_BYTES),
                read_capped(stderr, STDERR_LOG_BYTES),
            );
            let status = child.wait().await;
            (out, err, status)
        };
        let outcome = tokio::time::timeout(self.config.timeout, exchange).await;
        let op = op_name(request);
        let Ok((out, err, status)) = outcome else {
            let _ = child.start_kill();
            let _ = child.wait().await;
            tracing::warn!(
                op,
                timeout_ms = millis(self.config.timeout),
                "render worker killed after its timeout"
            );
            return Err(RenderError::Timeout {
                seconds: self
                    .config
                    .timeout
                    .as_millis()
                    .div_ceil(1000)
                    .try_into()
                    .unwrap_or(u64::MAX),
            });
        };
        if !err.bytes.is_empty() {
            tracing::warn!(op, stderr = %String::from_utf8_lossy(&err.bytes), "render worker wrote to stderr");
        }
        let status = status
            .map_err(|e| RenderError::Internal(format!("waiting for the render worker: {e}")))?;
        if !status.success() {
            let reason = describe(status);
            tracing::warn!(op, %reason, "render worker failed");
            if out_of_memory(&err.bytes) {
                return Err(RenderError::PageTooLarge(
                    "rendering it needs more memory than a render may use".to_owned(),
                ));
            }
            return Err(RenderError::Internal(format!("the render worker {reason}")));
        }
        if out.overflowed {
            return Err(RenderError::Internal(
                "the render worker's answer was too large".to_owned(),
            ));
        }
        let (response, payload) = protocol::parse_response(&out.bytes).map_err(|e| {
            tracing::warn!(op, error = %e, "render worker answered nonsense");
            RenderError::Internal(format!("the render worker's answer was unreadable: {e}"))
        })?;
        tracing::debug!(
            op,
            elapsed_ms = millis(started.elapsed()),
            "render worker done"
        );
        match response {
            Response::Failed { error } => Err(error.into()),
            response => Ok((response, payload)),
        }
    }

    /// An image's header, read here (no pixels are decoded).
    async fn image_header(&self, bytes: Bytes) -> Result<PageInfo, RenderError> {
        blocking(move || image_page(&bytes)).await
    }
}

impl Renderer for PdfiumRenderer {
    fn inspect<'a>(&'a self, document: &'a Document) -> RenderFuture<'a, Inspection> {
        Box::pin(async move {
            match document.media_type() {
                MediaType::Pdf => self.inspect_pdf(document).await,
                media_type @ (MediaType::Png | MediaType::Jpeg) => {
                    let page = self.image_header(document.bytes().clone()).await?;
                    Ok(Inspection {
                        media_type,
                        pages: vec![page],
                    })
                }
            }
        })
    }

    fn page_preview<'a>(
        &'a self,
        document: &'a Document,
        page_index: u32,
        max_px: u32,
    ) -> RenderFuture<'a, PagePreview> {
        Box::pin(async move {
            if document.media_type() != MediaType::Pdf {
                only_page(page_index)?;
            }
            self.preview_in_worker(document, page_index, max_px).await
        })
    }

    fn render_label<'a>(
        &'a self,
        document: &'a Document,
        crop: &'a Crop,
    ) -> RenderFuture<'a, LabelBitmap> {
        Box::pin(async move {
            if document.media_type() != MediaType::Pdf {
                only_page(crop.page_index())?;
            }
            self.label_in_worker(document, crop).await
        })
    }

    fn suggest_crop<'a>(
        &'a self,
        document: &'a Document,
        page_index: u32,
    ) -> RenderFuture<'a, Option<Suggestion>> {
        Box::pin(async move {
            match document.media_type() {
                MediaType::Pdf => self.suggest_pdf(document, page_index).await,
                MediaType::Png | MediaType::Jpeg => {
                    only_page(page_index)?;
                    let page = self.image_header(document.bytes().clone()).await?;
                    let rotation = if page.size.is_landscape() {
                        Rotation::Clockwise90
                    } else {
                        Rotation::Upright
                    };
                    Ok(Some(Suggestion {
                        crop: Crop::fit(0, page.size, rotation),
                        reason: SuggestionReason::WholePage,
                    }))
                }
            }
        })
    }
}

fn worker_command(config: &PdfiumConfig) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(&config.worker.program);
    command
        .args(&config.worker.args)
        .arg("--library")
        .arg(&config.library_path)
        .arg("--memory-limit-bytes")
        .arg(config.memory_limit_bytes.to_string())
        // The worker needs nothing from the server's environment (database
        // URLs, key file paths): it gets none of it.
        .env_clear()
        .current_dir(Path::new("/"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

/// What a pipe delivered: the first `cap` bytes; the rest is read and
/// dropped (so the child never blocks on a full pipe).
struct Captured {
    bytes: Vec<u8>,
    overflowed: bool,
}

async fn read_capped(mut pipe: impl AsyncRead + Unpin, cap: usize) -> Captured {
    let mut bytes = Vec::new();
    let mut overflowed = false;
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        match pipe.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = cap.saturating_sub(bytes.len());
                if n > room {
                    overflowed = true;
                }
                bytes.extend_from_slice(&buffer[..n.min(room)]);
            }
        }
    }
    Captured { bytes, overflowed }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, RenderError> + Send + 'static,
) -> Result<T, RenderError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|err| RenderError::Internal(format!("image work failed: {err}")))?
}

fn image_page(bytes: &[u8]) -> Result<PageInfo, RenderError> {
    let pixels = raster::image_size(bytes)?;
    Ok(PageInfo {
        index: 0,
        size: Size::of_image(pixels.width, pixels.height),
        text: String::new(),
        source_pixels: Some(pixels),
    })
}

/// Images have one page.
fn only_page(page_index: u32) -> Result<(), RenderError> {
    if page_index == 0 {
        Ok(())
    } else {
        Err(RenderError::NoSuchPage {
            page_index,
            pages: 1,
        })
    }
}

/// Whether a failed worker ran out of its address space: Rust's allocation
/// failure handler writes "memory allocation of N bytes failed" to stderr
/// before it aborts. Such a document or picture is too large to render
/// here (a typed 422), not a fault of the server (500).
fn out_of_memory(stderr: &[u8]) -> bool {
    const MESSAGE: &[u8] = b"memory allocation of ";
    stderr.windows(MESSAGE.len()).any(|w| w == MESSAGE)
}

fn describe(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited with status {code}"),
        (None, Some(signal)) => format!("was killed by signal {signal}"),
        (None, None) => "ended without a status".to_owned(),
    }
}

fn op_name(request: &Request) -> &'static str {
    match request {
        Request::Inspect => "inspect",
        Request::Preview { .. } => "preview",
        Request::Label { .. } => "label",
        Request::Suggest { .. } => "suggest",
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn unexpected() -> RenderError {
    RenderError::Internal("the render worker answered another question".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_path_comes_from_the_environment_value() {
        assert_eq!(
            PdfiumConfig::library_path_from_env(None).unwrap(),
            PathBuf::from(DEFAULT_LIBRARY_PATH)
        );
        assert_eq!(
            PdfiumConfig::library_path_from_env(Some(OsStr::new(""))).unwrap(),
            PathBuf::from(DEFAULT_LIBRARY_PATH)
        );
        assert_eq!(
            PdfiumConfig::library_path_from_env(Some(OsStr::new("/opt/pdfium/libpdfium.so")))
                .unwrap(),
            PathBuf::from("/opt/pdfium/libpdfium.so")
        );
        let err =
            PdfiumConfig::library_path_from_env(Some(OsStr::new("libpdfium.so"))).unwrap_err();
        assert!(err.contains(LIBRARY_ENV), "{err}");
    }

    #[tokio::test]
    async fn a_missing_library_is_unavailable_without_starting_a_worker() {
        let renderer = PdfiumRenderer::new(PdfiumConfig::new(
            "/nonexistent/libpdfium.so".into(),
            WorkerCommand::thuis("/nonexistent/thuis".into()),
        ));
        let document = Document::new(Bytes::from_static(b"%PDF-1.7\n"), MediaType::Pdf).unwrap();
        let err = renderer.inspect(&document).await.unwrap_err();
        assert!(matches!(err, RenderError::RendererUnavailable(_)), "{err}");
    }

    #[test]
    fn the_self_check_pdf_has_a_correct_cross_reference_table() {
        let pdf = SELF_CHECK_PDF;
        for (offset, head) in [
            (9, &b"1 0 obj"[..]),
            (58, b"2 0 obj"),
            (115, b"3 0 obj"),
            (186, b"xref"),
        ] {
            assert!(pdf[offset..].starts_with(head), "offset {offset}");
        }
        assert!(pdf.ends_with(b"startxref\n186\n%%EOF\n"));
        Document::new(Bytes::from_static(pdf), MediaType::Pdf).unwrap();
    }

    #[tokio::test]
    async fn the_self_check_names_a_missing_library() {
        let renderer = PdfiumRenderer::new(PdfiumConfig::new(
            "/nonexistent/libpdfium.so".into(),
            WorkerCommand::thuis("/nonexistent/thuis".into()),
        ));
        let err = renderer.self_check().await.unwrap_err();
        assert!(
            matches!(&err, RenderError::RendererUnavailable(why) if why.contains("/nonexistent/libpdfium.so")),
            "{err}"
        );
    }

    #[tokio::test]
    async fn read_capped_keeps_the_head_and_drains_the_rest() {
        let data = vec![7_u8; 200_000];
        let captured = read_capped(data.as_slice(), 1000).await;
        assert_eq!(captured.bytes.len(), 1000);
        assert!(captured.overflowed);
        let captured = read_capped(&data[..10], 1000).await;
        assert_eq!(captured.bytes.len(), 10);
        assert!(!captured.overflowed);
    }
}
