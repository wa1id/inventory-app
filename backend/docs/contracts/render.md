# render: the label renderer (`crates/render`, package `thuis-render`)

Turns a return label (PDF, PNG or JPEG) into exactly what the Zebra GK420d
prints: 812 x 1218 one-bit dots (4 x 6 in at 203 dpi). Also inspects
documents (pages, sizes, text), draws page previews for the crop screen,
suggests where the label is on a page, guesses shop, order reference and
tracking number from the text, and matches saved templates.

Implemented and tested: the types, the trait, all geometry
(`geometry.rs`), `LabelBitmap` (`label.rs`), template signatures
(`template.rs`), the field extractor (`fields.rs`), `FakeRenderer`
(`fake.rs`, feature `testing`), and the production `PdfiumRenderer`
(`pdfium.rs`: pdfium in a sandboxed child process, `worker.rs`, `pdf.rs`,
`protocol.rs`; images in-process, `raster.rs`; crop suggestions,
`suggest.rs`). The public signatures of the first wave are unchanged; the
render builder only added items (marked below).

## Public API

```rust
pub type RenderFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, RenderError>> + Send + 'a>>;

pub trait Renderer: Send + Sync + std::fmt::Debug {
    fn inspect<'a>(&'a self, document: &'a Document) -> RenderFuture<'a, Inspection>;
    fn page_preview<'a>(&'a self, document: &'a Document, page_index: u32, max_px: u32)
        -> RenderFuture<'a, PagePreview>;
    fn render_label<'a>(&'a self, document: &'a Document, crop: &'a Crop)
        -> RenderFuture<'a, LabelBitmap>;
    fn suggest_crop<'a>(&'a self, document: &'a Document, page_index: u32)
        -> RenderFuture<'a, Option<Suggestion>>;
}

pub struct Document;            // Document::new(Bytes, MediaType)?, Document::sniffed(Bytes)?
pub enum MediaType { Pdf, Png, Jpeg }          // from_mime, mime, sniff, is_image
pub struct Inspection { pub media_type: MediaType, pub pages: Vec<PageInfo> }   // .page(i)?
pub struct PageInfo { pub index: u32, pub size: Size, pub text: String, pub source_pixels: Option<PixelSize> }
pub struct PagePreview { pub png: Bytes, pub width_px: u32, pub height_px: u32, pub pixels_per_point: f64 }
pub fn preview_size(page: Size, max_px: u32) -> (u32, u32, f64);
pub struct Suggestion { pub crop: Crop, pub reason: SuggestionReason }  // WholePage | LabelOutline | ContentBounds
pub enum Warning { SmallerThanActualSize { scale_percent: f64 }, LowResolution { source_pixels: u32 },
                   ExtendsBeyondPage, Blank }
pub struct LabelBitmap;         // packed(), png(), scale_percent(), warnings(), black_dots(), is_black(x, y)
                                // LabelBitmap::from_packed(..)?, LabelBitmap::from_gray(..)?
pub mod geometry { Size, Rect, Rotation, Crop }  // see "Geometry"
pub mod fields   { extract_fields(&str) -> Fields; Fields, Guess, Tracking, Carrier }
pub mod template { signature(&PageInfo) -> Signature; score; best_match; constants }
pub mod limits   { every number below }
pub mod pdfium   { PdfiumConfig, PdfiumRenderer, WorkerCommand,
                   DEFAULT_LIBRARY_PATH, LIBRARY_ENV,
                   SELF_CHECK_PDF }                          // "Configuration and deployment"
pub mod worker   { WorkerArgs (+ WorkerArgs::parse), run(&WorkerArgs) -> ExitCode,
                   limit_resources, sandbox() -> Sandboxed, WORKER_CPU_SECONDS }
pub use worker::WorkerArgs;
#[cfg(feature = "testing")] FakeRenderer, FakePage
pub enum RenderError { .. }     // "Errors"
```

**Async, decided.** Every method returns a boxed `Send` future, so the trait
is object safe (`Arc<dyn Renderer>`, which is how returns holds it) without
the `async-trait` crate. The production renderer awaits a child process
(`tokio::process`, `tokio::time::timeout`, a `tokio::sync::Semaphore`);
CPU work it does in-process (decoding PNG/JPEG, thresholding) runs in
`tokio::task::spawn_blocking`. `FakeRenderer` returns ready futures.
Callers never need `spawn_blocking` themselves.

Methods take the `Document` by reference each time; it holds `bytes::Bytes`
(cheap to clone into the child's request). Page indexes are **0-based**
everywhere (Rust, JSON, database); the apps show "Page 1 of 3".

## Geometry

This is the part every builder relies on, so it is code
(`geometry.rs`, with tests), not just prose.

### Crop space

Per page. Units are **points** (1/72 in). Origin at the **top-left corner of
the page as a viewer shows it**, x to the right, **y down**.

* **PDF**: the page box is the CropBox (the MediaBox when there is none),
  after the page's `/Rotate` is applied: a page with `/Rotate 90` whose
  MediaBox is 595 x 842 has crop space 842 x 595. pdfium's
  `FPDF_GetPageWidthF`/`HeightF` already report the rotated size; the
  renderer must also render with the rotation applied (pdfium `rotate`
  argument 0 together with a matrix built from the displayed page, or
  `FPDF_RenderPageBitmapWithMatrix` after composing `/Rotate`). A fixture
  test with a `/Rotate 90` page is required.
* **PNG / JPEG**: one page, the image **after its EXIF orientation**, one
  source pixel = **72/203 pt** (`IMAGE_POINTS_PER_PIXEL`). So an image
  exactly 812 px wide is 288 pt = 4 in wide, and printing it at 100 % puts
  one source pixel on one printer dot. Image density metadata (pHYs, JFIF)
  is ignored: phone screenshots carry meaningless values.

### The frame (the label rectangle)

A `Crop` is `{ page_index, rect: Rect { x, y, width, height }, rotation }`:

* `rect` is in crop space, on the **unrotated** page.
* `rotation` is 0, 90, 180 or 270: how far the cropped content is turned
  **clockwise** to become the upright label.
* `rect` has aspect **2:3 (width:height) for 0 and 180**, **3:2 for 90 and
  270**: the frame drawn over the page is portrait or landscape. A height
  within 1 % (or 0.5 pt) of the exact value is accepted and snapped
  (`Crop::new`); anything else is `InvalidCrop`.
* The frame's **short side** maps to the label's 4 in. Allowed short side:
  36 pt to 2880 pt (scale 800 % down to 10 %).
* The frame may extend past the page edges (printed white there, warning
  `ExtendsBeyondPage`), but must overlap the page (`Crop::check_page`).

**Order of operations: crop, then rotate, then scale.** Take the content
inside `rect`; turn it clockwise by `rotation`; scale it to 812 x 1218 dots.

### Scale

`scale_percent = 288 / short_side * 100`. **100 % = actual size**: a frame
of 288 x 432 pt (or 432 x 288 when sideways), i.e. 4 x 6 in of the source.
Below 100 % the label is printed smaller than the source. Buttons in the
app: "Fit" (the label found on the page: `suggest_crop` of that page, which
returns stores per page and answers at `GET
/labels/{id}/pages/{i}/suggestion`; on a blank page `Crop::fit`, the largest
upright-for-the-page frame inside it, centred), "Actual size"
(`Crop::actual_size`: 100 %, centred on a point), "Rotate"
(`Crop::rotated_clockwise`: +90 degrees about the frame's centre, scale
kept).

### Label point to page point

Let `k = short_side / 288` and `(u, v)` a point on the upright label in
points (`u` 0..288 across, `v` 0..432 down). Its crop-space point is
`(x + k*a, y + k*b)` with:

| rotation | `(a, b)` |
|---|---|
| 0 | `(u, v)` |
| 90 | `(v, 288 - u)` |
| 180 | `(288 - u, 432 - v)` |
| 270 | `(432 - v, u)` |

Check: at 90 degrees the label's top-left comes from the frame's
bottom-left, its top-right from the frame's top-left (turning clockwise
moves the left edge to the top). `Crop::label_to_page`,
`Crop::page_to_label` (inverse) and `Crop::dot_to_page` (the centre of
printer dot `(x, y)`: `u = (x + 0.5) * 288 / 812`, `v = (y + 0.5) * 432 /
1218`) implement this; renderers sample at dot centres, or build the
equivalent affine matrix for pdfium:

```
dot = S * R * T * page,   T: translate by (-x, -y),  R: rotation into label orientation,
                           S: scale by 812 / (288 * k) = 203 / (72 * k) dots per page point
```

### Warnings

From the frame alone (`Crop::warnings(media_type, page_size)`), in this
order, plus `Blank` from the rendered dots (`LabelBitmap::from_packed`):

| Warning | When | App copy (en / nl) |
|---|---|---|
| `smaller_than_actual_size {scale_percent}` | PDF and scale below **90 %** | "Smaller than actual size (71 %). The barcode may not scan." / "Kleiner dan ware grootte (71 %). De streepjescode scant misschien niet." |
| `low_resolution {source_pixels}` | image and fewer than **812 source pixels** across the frame's short side (it is enlarged) | "Low resolution: the label may print blurry." / "Lage resolutie: het label kan wazig afdrukken." |
| `extends_beyond_page` | part of the frame is outside the page (0.5 pt tolerance) | "Part of the frame is outside the page." / "Een deel van het kader valt buiten de pagina." |
| `blank` | fewer than 100 black dots | "This label is empty. Check the page and the frame." / "Dit label is leeg. Kijk de pagina en het kader na." |

A PDF has no "low resolution" warning (vector content; a PDF that is only a
picture is not detected in this wave). An image has no "smaller than actual
size" warning (its real size is unknown).

### Multi-page documents

Every page has its own crop space and size (`Inspection::pages`). A crop
names one page. Returns stores the page index with the crop; one label
prints one page's frame. Up to `MAX_PAGES` (20) pages.

## Rendering pipeline (PdfiumRenderer)

1. **inspect**: page count (refuse more than 20, `TooManyPages`), per page
   the crop-space size (refuse a side over 14 400 pt, `PageTooLarge`) and
   the text (pdfium text API, characters in pdfium's order, lines joined
   with `\n`, cut at 20 000 characters). A PDF needing a user password is
   `Encrypted` (an owner-password-only PDF opens normally). Images: read
   only the header with `image` in the server (limits: 10 000 px a side,
   50 megapixels, and at most `MAX_IMAGE_DECODE_BYTES` = 256 MiB to
   decode: the pixels, plus a progressive JPEG's coefficients at 2 bytes
   a sample, read from its frame header; over it: `PageTooLarge`), apply
   EXIF orientation to the size, no text. Decoding
   the pixels of a PNG or JPEG (previews, the label, suggestions) happens
   in the worker process, like pdfium, so a crafted or huge picture runs
   into the worker's memory limit and timeout, never the server's. Every
   picture that passes the header check fits the worker's 512 MiB: the
   worker decodes it (at most 256 MiB) and makes no second full-size
   copy. A preview is shrunk first (by averaging whole pixels when the
   picture is more than twice the preview, else the triangle filter),
   then turned upright and flattened on white; a label's picture is made
   gray first (one byte a pixel), then turned upright and sampled.
2. **page_preview**: the whole page, white background, 8-bit RGB PNG, the
   longest side `max_px` clamped to 64..=2048 (`preview_size`).
   `pixels_per_point` is the scale used; preview pixel / scale = crop
   space.
3. **render_label**: render the frame region straight to an 812 x 1218
   bitmap at label resolution (pdfium `FPDF_RenderPageBitmapWithMatrix`
   with the matrix above, white fill first, annotations included, print
   quality so print-only content shows; **anti-aliasing off for paths and
   text** so bar edges are hard, **on for images**, so a 300 dpi barcode
   image reduced to 203 dpi keeps its thin bars as gray instead of losing
   them to point sampling), convert to gray (Rec. 709 luma), then
   threshold: black below 128, **no dithering** (barcodes need clean
   edges), then `LabelBitmap::from_packed`. Images: sample the decoded, oriented image
   (bilinear for downscaling is fine; nearest or bilinear when enlarging)
   into the same 812 x 1218 gray buffer, white outside the image, same
   threshold.
4. **suggest_crop**: on a gray render of the page at 1.5 px/pt (108 dpi,
   at most 1600 px a side, so thin cut lines survive), in this order, the
   first that succeeds:
   * `WholePage` when the page itself is label-sized (short side at most
     320 pt, `LABEL_PAGE_MAX_SHORT_PT`, `Size::is_label_sized`: 4 x 6 in,
     100 x 150 mm, A6 label PDFs).
   * `LabelOutline`: a drawn rectangle (solid or dashed cut line, lines at
     most 4 pt thick with white on both sides, so text and barcodes never
     count) whose aspect is within 10 % of 2:3 or 3:2 and whose short side
     is 200..=420 pt; the frame snapped to it (rotation 90 when it is 3:2;
     landscape shipping labels on A4 are common). The largest wins.
   * `ContentBounds`: the bounding box of everything darker than 128,
     grown by 4 pt on each side and to 2:3 or 3:2 (whichever wastes less),
     **never smaller than actual size** (content is not enlarged), moved
     onto the page; when that does not fit on the page, the same for the
     quarter, then the half, of the page holding at least 60 % of the ink
     (a label in one quadrant of an A4 page, the instructions elsewhere).
   * `WholePage`: `Crop::fit` (sideways on a landscape page). Images always
     get this one.
   * `None` only when the page is blank (nothing darker than 200).
5. **Text for fields**: returns calls `extract_fields` on the chosen page's
   text (and, when nothing is found, on all pages joined).

### The worker process

pdfium is C++ parsing untrusted files, so it never runs in the server
process:

* **One child process per operation**, started from
  `PdfiumConfig::worker` (production: the `thuis` binary itself,
  `WorkerCommand::thuis(std::env::current_exe()?)`, i.e. `thuis
  render-worker`), with `--library <path> --memory-limit-bytes <n>`
  appended. `kill_on_drop(true)`; stdin, stdout piped; stderr piped and
  logged (first 4 KiB, at `warn`), never containing document text.
* The child is started with an **empty environment** and `/` as its
  working directory. It first keeps the protocol's stdout to itself (a
  duplicate of fd 1) and points fd 1 at stderr, so nothing pdfium prints
  can corrupt a response. Then it limits itself with
  `rustix::process::setrlimit` (no `unsafe`, no `pre_exec`):
  **`RLIMIT_AS`** = `memory_limit_bytes` (default 512 MiB), `RLIMIT_CORE`
  0, `RLIMIT_FSIZE` 0, `RLIMIT_CPU` 60 s (a backstop if the parent is
  gone), `SIGKILL` when the parent dies, and `oom_score_adj` 1000 (in a
  container's memory limit the OOM killer takes a worker, not the
  server). It reads one request from
  stdin, loads pdfium with `pdfium-render`'s dynamic binding from
  `--library`, then **sandboxes itself with Landlock** (best effort, as
  far as the kernel supports it: no file access from Linux 5.13, no TCP
  bind/connect from 6.7, no abstract Unix sockets or signals outside the
  process from 6.12; a kernel or container without Landlock still has
  the limits), starts pdfium (which therefore never reads system fonts:
  every machine renders with pdfium's built-in fonts), writes one
  response to stdout, exits 0. A typed failure (encrypted, unreadable,
  no such page, library missing) is a response, not an exit code.
* `thuis render-worker` runs **before the async runtime starts** (`main`
  is synchronous and builds the runtime only for the other commands): a
  runtime's threads and malloc arenas would eat the address-space limit.
* The parent waits at most `timeout` (default **20 s**) for the whole
  exchange, then kills the child: `RenderError::Timeout`. A child that
  runs out of its memory (Rust's "memory allocation of N bytes failed" on
  its stderr before it aborts): `RenderError::PageTooLarge` (the document
  needs more than a render may use; 422, not a server fault). A child
  that otherwise dies or answers garbage: `RenderError::Internal`. A child that cannot
  start or cannot load the library: `RendererUnavailable`.
* At most `max_concurrent` (default **2**) children at once (semaphore).
  Waiting for a slot does not count towards the timeout, but is bounded
  by `queue_wait` (default **30 s**, `limits::QUEUE_WAIT`): after that the
  call gives up with `RenderError::Busy` (503, "Many labels are being
  prepared right now. Try again in a minute."), so a burst of uploads
  cannot pile up requests (and their documents in memory) without end.
* PNG and JPEG go through the same workers (`picture.rs` in the worker;
  no pdfium needed, so they still work when the library is missing).
* The framing (request and response encoding) is private to the crate
  (`protocol.rs`): both sides live in the same binary. Each direction is
  one frame: `u32` big-endian header length, a JSON header (at most
  8 MiB), `u64` big-endian payload length, the payload (request: the
  document; response: PNG or packed dots, at most 32 MiB). The parent
  reads at most one frame's worth of stdout and drains the rest.
* `bins/thuis/src/main.rs` gets a hidden subcommand (`#[command(hide =
  true)]`) `render-worker --library <PATH> --memory-limit-bytes <N>` that
  calls `thuis_render::worker::run` and exits with its code. It must not
  start logging to stdout (stdout is the protocol).
* For the crate's own tests, add a `[[bin]] name = "thuis-render-worker"`
  (`src/bin/worker.rs` calling `worker::run`) and point
  `WorkerCommand { program: env!("CARGO_BIN_EXE_thuis-render-worker"), args: [] }`
  at it. Its `--test-hang`, `--test-crash`, `--test-alloc` and
  `--test-sandbox` flags (first argument) stand in for broken workers and
  check the sandbox. Tests that need real pdfium find it through
  `THUIS_TEST_PDFIUM_LIBRARY`, else in `scripts/fetch-pdfium.sh`'s cache
  (`~/.cache/thuis/pdfium/<version>/lib/libpdfium.so`), and are skipped
  (pass with a note) without it, unless `THUIS_TEST_PDFIUM_REQUIRED=1`
  (CI sets it; `scripts/ci.sh` fetches the library first).

### Configuration and deployment

```rust
pub struct WorkerCommand { pub program: PathBuf, pub args: Vec<OsString> }
impl WorkerCommand { pub const SUBCOMMAND: &str = "render-worker"; pub fn thuis(program: PathBuf) -> Self }
pub struct PdfiumConfig {
    pub library_path: PathBuf,      // THUIS_PDFIUM_LIBRARY, default /usr/local/lib/libpdfium.so
    pub worker: WorkerCommand,
    pub timeout: Duration,          // limits::TIMEOUT = 20 s
    pub memory_limit_bytes: u64,    // limits::MEMORY_LIMIT_BYTES = 512 MiB
    pub max_concurrent: usize,      // limits::MAX_CONCURRENT = 2
    pub queue_wait: Duration,       // limits::QUEUE_WAIT = 30 s
}
impl PdfiumConfig {
    pub fn new(library_path: PathBuf, worker: WorkerCommand) -> Self;
    // The value of THUIS_PDFIUM_LIBRARY: unset or empty -> DEFAULT_LIBRARY_PATH;
    // a relative path is an error naming the variable.
    pub fn library_path_from_env(value: Option<&OsStr>) -> Result<PathBuf, String>;
}
pub const DEFAULT_LIBRARY_PATH: &str = "/usr/local/lib/libpdfium.so";
pub const LIBRARY_ENV: &str = "THUIS_PDFIUM_LIBRARY";
impl PdfiumRenderer {
    pub fn new(config: PdfiumConfig) -> Self;
    pub fn config(&self) -> &PdfiumConfig;
    // Added at integration: a real worker reads SELF_CHECK_PDF (a blank
    // 4 x 6 in one-page PDF). Ok, or the error a PDF label would get.
    pub async fn self_check(&self) -> Result<(), RenderError>;
}
pub const SELF_CHECK_PDF: &[u8];
```

Wiring in `bins/thuis/src/registry.rs` (as integrated):

```rust
// for_serving(): THUIS_PDFIUM_LIBRARY through the kernel's config Source.
let library = PdfiumConfig::library_path_from_env(src.get(LIBRARY_ENV).as_deref().map(OsStr::new))
    .map_err(|reason| ConfigError::Invalid { var: LIBRARY_ENV, reason })?;
let program = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("thuis"));
let labels = Arc::new(PdfiumRenderer::new(PdfiumConfig::new(library, WorkerCommand::thuis(program))));
ModuleRegistry::new()
    .register(thuis_inventory::InventoryModule)?
    .register(ReturnsModule::new(labels.clone()))?      // Arc<PdfiumRenderer> as Arc<dyn Renderer>
    .register(RecognizeModule::new(recognize))?;
```

`registry::modules()` (for `migrate`, `verify`, `openapi`) reads no
environment and uses the default path; those commands never render.

`PdfiumRenderer::new` touches no files; a missing library is
`RendererUnavailable` at first use (returns answers 503 "Label printing
isn't set up on the server."; PNG and JPEG labels still work: the worker
decodes them without pdfium), so `thuis serve` starts without pdfium in
development. A relative `THUIS_PDFIUM_LIBRARY` stops `serve` with a
message naming the variable. **Start-up check**: `thuis serve` runs
`self_check` once in the background (`bins/thuis/src/render_check.rs`)
and records the system check `render.pdfium` ("Label printing" on the
console's System page, `GET /api/v1/system/status`): `ok` with
`details.library`, or `failed` with the reason ("PDF labels can't be
printed: libpdfium not found at ... (set THUIS_PDFIUM_LIBRARY)"). It also
logs the result. `/readyz` does not depend on it (the container stays
healthy without PDF labels). No admin alert: nothing changes without a
restart.

Docker (done): `deploy/docker/Dockerfile` has a `pdfium` stage that
downloads the pinned [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries)
release (`chromium/8179`, `pdfium-linux-x64.tgz`, version and SHA-256 in
`ARG PDFIUM_VERSION` / `PDFIUM_SHA256`, checked by BuildKit's `ADD
--checksum`) and the runtime stage copies `libpdfium.so` to
`/usr/local/lib/libpdfium.so` (its licence to
`/usr/local/share/doc/pdfium/`) and sets `THUIS_PDFIUM_LIBRARY` to it.
The library needs only glibc (libc++ is linked in). `scripts/fetch-pdfium.sh`
pins the same build for development and CI; `deploy/ci/check-deploy.sh`
fails when the two pins differ. `/tmp` is a 64 MB tmpfs: the worker needs
no temporary files (documents go through stdin).

Measured (release build, one worker process per operation, including
process start and loading pdfium): a vector A4 return-label page (10 KiB)
takes 1-2 ms to inspect, 5 ms to suggest or preview (1200 px), 8 ms to
render the label, at 8-17 MiB peak RSS in the worker; the same page as a
full-page 200 dpi gray scan (3.8 MiB) 3 / 15 / 18 / 16 ms at 15-32 MiB.
A form-XObject "rendering bomb" (10^7 squares from 2 KiB) is killed by
the timeout.

## LabelBitmap and the print path

```
LabelBitmap::packed()  1218 rows x 102 bytes = 124 236 bytes, MSB first, set bit = black,
                       the last 4 bits of each row 0. Byte for byte the layout of
                       thuis_kernel::printing::zpl::Bitmap (bytes_per_row = ceil(812 / 8)).
LabelBitmap::png()     8-bit grayscale PNG, 812 x 1218, values only 0 and 255.
```

Returns prints with `printing::submit(.., Source::Image(label.png().to_vec()), ..)`.
The kernel's raster path decodes the PNG, sees it is already 812 x 1218
and copies it (no scaling), then thresholds at 128: the result is exactly
`packed()`, which `zpl::graphic_label` encodes as `^GFA,124236,124236,102`.
**Contract test (returns):** `raster::image_to_bitmap(label.png())?.as_bytes()
== label.packed()` for a `FakeRenderer` label. No kernel change; when the
kernel later gains a packed-bitmap source, returns can pass `packed()`
directly.

The PNG doubles as the **exact one-bit preview** the app shows before
printing (GET `/api/v1/returns/labels/{id}/preview`).

## Extracted fields

`extract_fields(text) -> Fields { shop, order_ref, tracking }`, each
optional, each with `confidence` 0.0-1.0. The app pre-fills a field at
**0.6 or more** and otherwise offers it as a suggestion. Baseline
(implemented, deterministic):

* **tracking**: candidates are tokens and runs of up to six tokens joined
  (numbers are printed in groups), upper case, letters and digits only.
  UPS `1Z` + 16 (0.95); PostNL `3S` + 4 letters + digits, 13-15 long
  (0.9); DHL `JVGL` + digits (0.9), `JJD` + digits (0.85), 10 digits with
  "DHL" in the text (0.7); bpost UPU `AA123456789BE` (0.9) or 24 digits
  starting `32` (0.85); another UPU S10 number (`other`, 0.6); DPD 14
  digits (0.8 with "DPD" in the text, else 0.5); FedEx 12 digits with
  "FedEx" (0.75); GLS 11-12 digits (0.75 with "GLS", else 0.4); Mondial
  Relay 8 digits with "Mondial Relay" in the text (`other`, 0.55). A
  number after a tracking label ("Tracking (number)", "Track & Trace",
  "Zendingnummer", "Pakketnummer", "Sendungsnummer", "Suivi", "N°
  d'expédition"; 8-35 letters and digits, at least 6 digits): 0.65 with
  the carrier when the text names exactly one carrier, else 0.55 without
  one. Carrier names are matched as whole words ("groups" is not UPS).
  Highest confidence wins.
* **Carriers without a `Carrier` value** (Mondial Relay, Vinted Go,
  Homerr) are `Carrier::Other`: returns stores the carrier in a fixed
  list (`returns.carrier` CHECK, `ReturnsCarrier`), so new values would
  be a returns migration; none was added.
* **shop**: a known shop name as a whole word (Zalando, bol, Amazon,
  Coolblue, H&M, Zara, ASOS, Decathlon, IKEA, MediaMarkt, Vinted, ABOUT
  YOU, SHEIN, Temu, AliExpress, Wehkamp, Vanden Borre, Torfs, JBC, OTTO,
  Lidl, HEMA, Primark, C&A, Uniqlo, Nike, adidas; words are runs of
  letters, digits and `&`, so "Amazon.com.be" counts and "Hamazonia" does
  not): 0.8.
* **order_ref**: the token after "Bestelnummer", "Ordernummer", "Order
  (number/no)", "Bestelling", "Commande", "Referentie", "Reference",
  "Retournummer", "Retournr", "Retourcode", "RMA", "Bestellnummer",
  "Auftragsnummer", "Order-ID", "Ordernumber" with at least 5 characters
  including a digit: 0.7; else an Amazon order number anywhere
  (`123-1234567-1234567`): 0.8; never equal to the tracking number.

The types and the meaning of `confidence` stay; patterns may be added.

## Templates

A template is a saved crop plus the `Signature` of the page it was made on
(`template.rs`): page size in whole points and up to 40 distinct words of
4+ letters (no digits), lower case, in order of first appearance.
`score` is 0 unless versions match, sizes agree within 2 pt and both have
words; then the Jaccard share of common words. `best_match` returns the
best candidate scoring **0.6** or more (pass candidates newest first; the
first wins a tie). Images never match (no text). Applying a template means
using its `rect` and `rotation` on the matching page (same size, so the
same coordinates).

## Limits (`limits.rs`)

| Constant | Value |
|---|---|
| `MAX_DOCUMENT_BYTES` | 20 MiB |
| `MAX_PAGES` | 20 |
| `MAX_PAGE_SIDE_PT` | 14 400 pt (200 in) |
| `MAX_IMAGE_SIDE_PX` / `MAX_IMAGE_PIXELS` | 10 000 / 50 000 000 |
| `MAX_IMAGE_DECODE_BYTES` | 256 MiB (decoded pixels, plus a progressive JPEG's coefficients) |
| `MAX_TEXT_CHARS_PER_PAGE` | 20 000 |
| `PREVIEW_MIN_PX` / `PREVIEW_MAX_PX` / `PREVIEW_DEFAULT_PX` | 64 / 2048 / 1200 |
| `TIMEOUT` / `MEMORY_LIMIT_BYTES` / `MAX_CONCURRENT` / `QUEUE_WAIT` | 20 s / 512 MiB / 2 / 30 s |
| `LABEL_DPI`, `LABEL_WIDTH_DOTS`, `LABEL_HEIGHT_DOTS` | 203, 812, 1218 |
| `BYTES_PER_ROW`, `PACKED_LEN` | 102, 124 236 |
| `FRAME_WIDTH_PT`, `FRAME_HEIGHT_PT` | 288, 432 |
| `IMAGE_POINTS_PER_PIXEL` | 72 / 203 |
| `SMALL_SCALE_WARNING_PERCENT` | 90 |
| `MIN_FRAME_SHORT_SIDE_PT` / `MAX_FRAME_SHORT_SIDE_PT` | 36 / 2880 |
| `LABEL_PAGE_MAX_SHORT_PT` | 320 (a page this small is a label itself: `Size::is_label_sized`) |
| `ASPECT_TOLERANCE` | 1 % (or 0.5 pt) |
| `THRESHOLD` | 128 |
| `BLANK_MAX_BLACK_DOTS` | 100 |

## Errors

`RenderError` is `#[non_exhaustive]`; `code()` gives a stable string.
Returns maps them (it owns the HTTP layer; the render crate has no Thuis
dependency), each with a `reason` (returns.md, "Reasons"):

| Variant | HTTP | Problem code | Detail (plain words, shown to people) |
|---|---|---|---|
| `UnsupportedType(_)` | 415 | `unsupported_media_type` | "Use a PDF, PNG or JPEG file." |
| `Encrypted` | 422 | `invalid` | "This PDF is protected with a password. Save a copy without one and try again." |
| `Unreadable` | 422 | `invalid` | "This file can't be opened. It may be damaged." |
| `TooManyPages {pages, max}` | 422 | `invalid` | "This PDF has {pages} pages; labels can have at most {max}." |
| `TooLarge {..}` | 413 | `payload_too_large` | "This file is too large (at most 20 MB)." |
| `PageTooLarge(_)` | 422 | `invalid` | "This page or image is too large to print." (also a picture over the decoding budget, and a worker that ran out of memory) |
| `NoSuchPage {..}` | 422 | `invalid` | "That page doesn't exist." |
| `InvalidCrop(_)` | 422 | `invalid` | the variant's text (it names the rule) |
| `Timeout {..}` | 503 | `unavailable` | "This file took too long to prepare. Try again." |
| `Busy` | 503 | `unavailable` | "Many labels are being prepared right now. Try again in a minute." |
| `RendererUnavailable(_)` | 503 | `unavailable` | "This label can't be opened right now. Try a picture of it, or try again later." |
| `Internal(_)` | 500 | `internal` | (generic; logged) |

## FakeRenderer (feature `testing`)

Deterministic, no pdfium, ready futures. PDFs have the configured pages
(`FakeRenderer::new()`: one A4 page 595 x 842 pt, no text;
`.with_pdf_pages(vec![FakePage::new(size, text)])`); the bytes are only
sniffed. Images have one page of their real pixel size. Every page shows
a checkerboard of 36 pt squares (black where `floor(x/36) + floor(y/36)`
is odd, white outside the page; `FakeRenderer::ink(page, x, y)`), sampled
through the shared geometry, so tests can check rotations and scales to
the dot. `suggest_crop` is `WholePage` unless the page was configured
otherwise: `FakePage::with_outline(rect)` (`LabelOutline`),
`.with_content(rect)` (`ContentBounds`), `.with_suggest_error(err)` (that
page's suggestion fails, everything else about it works).
`FakeRenderer::failing(err)` fails every call with `err`;
`label_renders()` counts successful renders (to test caching),
`suggest_calls()` the suggestions asked for. Use it from other crates with
`thuis-render = { workspace = true, features = ["testing"] }` in
`[dev-dependencies]`.

## Done when (render builder)

Done (December 2026); kept as the record of what the tests cover:

* `PdfiumRenderer` implements all four methods as above; the worker and
  the hidden subcommand exist; `cargo test -p thuis-render --all-features`
  passes without pdfium and, with `THUIS_TEST_PDFIUM_LIBRARY` set, runs
  fixture tests: a one-page A4 label, a `/Rotate 90` page, a landscape
  label on A4 (suggest sideways), a password-protected PDF (`Encrypted`),
  a 25-page PDF (`TooManyPages`), a PDF that loops (killed by `Timeout`
  with a short test timeout), and render output equal to the fake's
  geometry for a vector checkerboard fixture.
* Beyond that list, the tests decode the printed barcodes (Code 128 and QR,
  with `rxing`) from the one-bit output at 100 % and at the suggested A6
  fit (97 %), a 300 dpi raster barcode embedded in a PDF, PNG and JPEG
  labels (dot for dot at 203 dpi, reduced from 300 dpi, sideways photos),
  crop mapping (a mark at known page coordinates lands on the expected
  dots), hanging, crashing, over-memory, nonsense-answering and
  unstartable workers, the Landlock sandbox (no file or TCP access), and
  in `bins/thuis/tests/render_print_path.rs` that `label.png()` through
  the kernel's raster path is exactly `packed()` and is what
  `zpl::graphic_label` encodes, and that `thuis render-worker` itself
  renders.
* The Dockerfile ships a pinned, checksum-verified `libpdfium.so`;
  `deploy/README.md` names its version.
* Clippy with `-D warnings`, `cargo fmt`, no `unsafe` in this crate.
