//! Limits and fixed numbers of the label pipeline (render.md, "Limits").
//! Everything a caller may need to validate input before rendering is here.

use std::time::Duration;

/// Largest document the renderer accepts (PDF, PNG or JPEG), in bytes.
pub const MAX_DOCUMENT_BYTES: usize = 20 * 1024 * 1024;

/// Most pages a PDF may have.
pub const MAX_PAGES: u32 = 20;

/// Longest page side, in points (200 in; the PDF format's own limit).
pub const MAX_PAGE_SIDE_PT: f64 = 14_400.0;

/// Longest image side, in pixels (as the printing raster path).
pub const MAX_IMAGE_SIDE_PX: u32 = 10_000;

/// Most pixels an image may have (width x height).
pub const MAX_IMAGE_PIXELS: u64 = 50_000_000;

/// Most memory decoding one image may take, in bytes: its decoded pixels
/// (an 8-bit RGBA image of [`MAX_IMAGE_PIXELS`] is 200 MB; 16-bit channels
/// count double) plus, for a progressive JPEG, its coefficients (2 bytes a
/// sample). Half of [`MEMORY_LIMIT_BYTES`]: the worker's previews and
/// labels never make a second full-size copy, so the rest fits beside it.
pub const MAX_IMAGE_DECODE_BYTES: u64 = 256 * 1024 * 1024;

/// Text kept per page, in characters; the rest is dropped.
pub const MAX_TEXT_CHARS_PER_PAGE: usize = 20_000;

/// Page previews: the longest side in pixels is clamped to this range.
pub const PREVIEW_MIN_PX: u32 = 64;
/// See [`PREVIEW_MIN_PX`].
pub const PREVIEW_MAX_PX: u32 = 2048;
/// The longest side when the caller does not say.
pub const PREVIEW_DEFAULT_PX: u32 = 1200;

/// One render operation (one child process) may take this long.
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// Address-space limit of a worker process (PDF and image alike). A worker
/// that runs out of it fails as [`crate::RenderError::PageTooLarge`].
pub const MEMORY_LIMIT_BYTES: u64 = 512 * 1024 * 1024;

/// Worker processes at once (PDFs and image previews and labels alike);
/// further calls wait, at most [`QUEUE_WAIT`].
pub const MAX_CONCURRENT: usize = 2;

/// How long a render waits for a free worker slot before it is refused as
/// busy (503, "try again"): a burst of uploads queues briefly instead of
/// piling up requests that each hold their upload in memory.
pub const QUEUE_WAIT: Duration = Duration::from_secs(30);

/// Printer resolution, dots per inch (Zebra GK420d).
pub const LABEL_DPI: u32 = 203;
/// Label width in dots (4 in at 203 dpi).
pub const LABEL_WIDTH_DOTS: u32 = 812;
/// Label height in dots (6 in at 203 dpi).
pub const LABEL_HEIGHT_DOTS: u32 = 1218;
/// Bytes per packed row: `ceil(812 / 8)`; the last 4 bits of a row are padding (white).
pub const BYTES_PER_ROW: usize = 102;
/// Length of [`crate::LabelBitmap::packed`]: `102 * 1218`.
pub const PACKED_LEN: usize = BYTES_PER_ROW * LABEL_HEIGHT_DOTS as usize;

/// The label frame at 100 %: 4 in wide, in points.
pub const FRAME_WIDTH_PT: f64 = 288.0;
/// The label frame at 100 %: 6 in high, in points.
pub const FRAME_HEIGHT_PT: f64 = 432.0;

/// Crop space of an image: one source pixel is this many points
/// (72 / 203), so an 812 px wide image is exactly 4 in at 100 %.
pub const IMAGE_POINTS_PER_PIXEL: f64 = 72.0 / 203.0;

/// Below this scale a PDF label gets the "smaller than actual size" warning.
pub const SMALL_SCALE_WARNING_PERCENT: f64 = 90.0;

/// A page whose short side is at most this is a label itself (4 x 6 in,
/// 100 x 150 mm, A6), in points: `suggest_crop` frames it whole, and
/// returns takes it for the label page of a file.
pub const LABEL_PAGE_MAX_SHORT_PT: f64 = 320.0;

/// Smallest frame short side, in points (800 %).
pub const MIN_FRAME_SHORT_SIDE_PT: f64 = 36.0;
/// Largest frame short side, in points (10 %).
pub const MAX_FRAME_SHORT_SIDE_PT: f64 = 2880.0;

/// A frame's height may differ this much (relative, or 0.5 pt) from the
/// exact 2:3 height before it is refused; within it the height is snapped.
pub const ASPECT_TOLERANCE: f64 = 0.01;

/// Gray values below this are black (no dithering), as `printing::raster`.
pub const THRESHOLD: u8 = 128;

/// A label with fewer black dots than this gets the "blank" warning.
pub const BLANK_MAX_BLACK_DOTS: u32 = 100;
