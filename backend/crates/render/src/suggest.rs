//! Where is the label on this page? (render.md, "suggest_crop"). Pure
//! functions over a gray rendering of the page, so they are tested without
//! pdfium; the worker renders the page and calls [`suggest`].
//!
//! In order, the first that finds something:
//!
//! 0. **The page is the label**: a page with a short side of at most
//!    320 pt (4 x 6 in, 100 x 150 mm, A6) is printed whole ([`Crop::fit`],
//!    reason `whole_page`).
//! 1. **Label outline**: a drawn rectangle (solid or dashed "cut here"
//!    line) of roughly 2:3 or 3:2 proportions (within 10 %) with a short
//!    side of 200-420 pt. Lines must be thin (white on both sides), so text
//!    lines and barcodes never count. The largest such box wins; the frame
//!    is the smallest 2:3 (or 3:2, turned 90 degrees) frame around it.
//! 2. **Content bounds**: the bounding box of everything dark, grown by
//!    4 pt and to the frame shape that wastes less, but never smaller than
//!    actual size (content is not enlarged), when that frame fits on the
//!    page. Otherwise the same for the quarter or half of the page that
//!    holds most of the ink (a label in one quadrant of an A4 page, the
//!    instructions elsewhere), when it holds at least 60 % of it.
//! 3. **Whole page**: [`Crop::fit`], sideways on a landscape page.
//! 4. `None` when nothing on the page is dark.

use crate::geometry::{Crop, Rect, Rotation, Size};
use crate::limits::{FRAME_WIDTH_PT, MAX_FRAME_SHORT_SIDE_PT, MIN_FRAME_SHORT_SIDE_PT};
use crate::{Suggestion, SuggestionReason};

/// Gray values below this are ink for content bounds (as the label's
/// threshold).
const INK_LEVEL: u8 = 128;
/// Gray values below this count for lines and for "is the page blank"
/// (thin lines are light gray after anti-aliasing).
const LINE_LEVEL: u8 = 200;
/// An outline's short side, in points.
const OUTLINE_SHORT_MIN_PT: f64 = 200.0;
/// See [`OUTLINE_SHORT_MIN_PT`].
const OUTLINE_SHORT_MAX_PT: f64 = 420.0;
/// How far an outline's aspect may be from 1.5.
const OUTLINE_ASPECT_TOLERANCE: f64 = 0.10;
/// Gaps in a dashed line up to this long are bridged, in points.
const DASH_GAP_PT: f64 = 7.0;
/// A line's span must be at least this dark (dashes).
const LINE_MIN_COVERAGE: f64 = 0.4;
/// Lines are at most this thick, in points.
const LINE_MAX_THICKNESS_PT: f64 = 4.0;
/// Next to a line, at most this share of the span may be dark.
const LINE_SIDE_MAX_COVERAGE: f64 = 0.25;
/// The two ends of matching edges may differ this much, in points.
const EDGE_TOLERANCE_PT: f64 = 8.0;
/// Pages with a short side up to this are labels themselves, in points.
const LABEL_PAGE_MAX_SHORT_PT: f64 = 320.0;
/// Content bounds are grown by this much on each side, in points.
const CONTENT_MARGIN_PT: f64 = 4.0;
/// A part of the page must hold this share of the ink to stand for the label.
const REGION_MIN_INK_SHARE: f64 = 0.6;
/// Line candidates kept per direction (the longest).
const MAX_LINES: usize = 400;

/// A gray rendering of a whole page: row by row, `pixels_per_point`
/// pixels per crop-space point, origin top-left.
#[derive(Debug, Clone)]
pub(crate) struct PageRaster<'a> {
    pub gray: &'a [u8],
    pub width: usize,
    pub height: usize,
    pub pixels_per_point: f64,
}

impl PageRaster<'_> {
    fn at(&self, x: usize, y: usize) -> u8 {
        self.gray.get(y * self.width + x).copied().unwrap_or(255)
    }

    fn pt(&self, px: usize) -> f64 {
        to_f64(px) / self.pixels_per_point
    }

    fn px(&self, pt: f64) -> usize {
        to_usize(pt * self.pixels_per_point)
    }
}

/// The suggestion for a page of `page` size rendered as `raster`.
pub(crate) fn suggest(raster: &PageRaster<'_>, page: Size, page_index: u32) -> Option<Suggestion> {
    if !raster.gray.iter().any(|v| *v < LINE_LEVEL) {
        return None;
    }
    if page.width.min(page.height) <= LABEL_PAGE_MAX_SHORT_PT {
        return Some(whole_page(page, page_index));
    }
    if let Some(rect) = find_outline(raster) {
        let crop = frame_around(page_index, rect, 0.0, MIN_FRAME_SHORT_SIDE_PT);
        return Some(Suggestion {
            crop,
            reason: SuggestionReason::LabelOutline,
        });
    }
    if let Some(crop) = content_frame(raster, page, page_index) {
        return Some(Suggestion {
            crop,
            reason: SuggestionReason::ContentBounds,
        });
    }
    Some(whole_page(page, page_index))
}

fn whole_page(page: Size, page_index: u32) -> Suggestion {
    let rotation = if page.is_landscape() {
        Rotation::Clockwise90
    } else {
        Rotation::Upright
    };
    Suggestion {
        crop: Crop::fit(page_index, page, rotation),
        reason: SuggestionReason::WholePage,
    }
}

/// A run of dark pixels along a row (or column): `along` is the row (or
/// column) index, `start..end` the span.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    along: usize,
    thickness: usize,
    start: usize,
    end: usize,
}

impl Line {
    fn len(&self) -> usize {
        self.end - self.start
    }
}

/// The largest drawn box of label proportions, in crop-space points (the
/// middle of its lines).
fn find_outline(raster: &PageRaster<'_>) -> Option<Rect> {
    let min_len = raster.px(OUTLINE_SHORT_MIN_PT * 0.95);
    let horizontal = lines(raster, false, min_len);
    if horizontal.len() < 2 {
        return None;
    }
    let vertical = lines(raster, true, min_len);
    if vertical.len() < 2 {
        return None;
    }
    let tolerance = raster.px(EDGE_TOLERANCE_PT).max(2);
    let mut best: Option<Rect> = None;
    for (i, top) in horizontal.iter().enumerate() {
        for bottom in &horizontal[i + 1..] {
            let (top, bottom) = if top.along < bottom.along {
                (top, bottom)
            } else {
                (bottom, top)
            };
            if top.start.abs_diff(bottom.start) > tolerance
                || top.end.abs_diff(bottom.end) > tolerance
                || bottom.along <= top.along + min_len
            {
                continue;
            }
            let left = top.start.min(bottom.start);
            let right = top.end.max(bottom.end);
            let spans =
                |v: &&Line| v.start <= top.along + tolerance && v.end + tolerance >= bottom.along;
            let has_left = vertical
                .iter()
                .filter(spans)
                .any(|v| v.along.abs_diff(left) <= tolerance);
            let has_right = vertical
                .iter()
                .filter(spans)
                .any(|v| v.along.abs_diff(right) <= tolerance);
            if !(has_left && has_right) {
                continue;
            }
            let rect = Rect::new(
                raster.pt(left),
                raster.pt(top.along),
                raster.pt(right - left),
                raster.pt(bottom.along - top.along),
            );
            if label_shaped(rect)
                && best.is_none_or(|b| rect.width * rect.height > b.width * b.height)
            {
                best = Some(rect);
            }
        }
    }
    best
}

fn label_shaped(rect: Rect) -> bool {
    let short = rect.width.min(rect.height);
    let long = rect.width.max(rect.height);
    (OUTLINE_SHORT_MIN_PT..=OUTLINE_SHORT_MAX_PT).contains(&short)
        && ((long / short) / 1.5 - 1.0).abs() <= OUTLINE_ASPECT_TOLERANCE
}

/// Thin straight lines (solid or dashed) at least `min_len` pixels long,
/// rows when `vertical` is false, columns when true; the longest
/// [`MAX_LINES`].
fn lines(raster: &PageRaster<'_>, vertical: bool, min_len: usize) -> Vec<Line> {
    let (count, length) = if vertical {
        (raster.width, raster.height)
    } else {
        (raster.height, raster.width)
    };
    let dark = |along: usize, i: usize| {
        let v = if vertical {
            raster.at(along, i)
        } else {
            raster.at(i, along)
        };
        v < LINE_LEVEL
    };
    let gap = raster.px(DASH_GAP_PT).max(1);
    // Runs per row (or column), then merged across neighbouring rows.
    let mut found: Vec<Line> = Vec::new();
    let mut open: Vec<Line> = Vec::new();
    for along in 0..count {
        let mut runs: Vec<(usize, usize)> = Vec::new();
        let mut i = 0;
        while i < length {
            if !dark(along, i) {
                i += 1;
                continue;
            }
            let start = i;
            let mut last_dark = i;
            let mut dark_count = 0;
            while i < length && i <= last_dark + gap {
                if dark(along, i) {
                    last_dark = i;
                    dark_count += 1;
                }
                i += 1;
            }
            let end = last_dark + 1;
            if end - start >= min_len
                && to_f64(dark_count) >= to_f64(end - start) * LINE_MIN_COVERAGE
            {
                runs.push((start, end));
            }
            i = end;
        }
        let mut still_open = Vec::new();
        for mut line in open.drain(..) {
            if let Some(pos) = runs
                .iter()
                .position(|(s, e)| overlap(*s, *e, line.start, line.end) * 2 >= line.len())
            {
                let (s, e) = runs.swap_remove(pos);
                line.thickness += 1;
                line.start = line.start.min(s);
                line.end = line.end.max(e);
                still_open.push(line);
            } else {
                found.push(line);
            }
        }
        still_open.extend(runs.into_iter().map(|(start, end)| Line {
            along,
            thickness: 1,
            start,
            end,
        }));
        open = still_open;
    }
    found.extend(open);
    let max_thickness = raster.px(LINE_MAX_THICKNESS_PT).max(2);
    let side = raster.px(2.0).max(2);
    let mut kept: Vec<Line> = found
        .into_iter()
        .filter(|line| line.thickness <= max_thickness)
        .filter(|line| {
            // White on both sides: not a text line, not a barcode.
            let before = line.along.checked_sub(side);
            let after = line.along + line.thickness - 1 + side;
            let light = |at: usize| {
                let dark_count = (line.start..line.end).filter(|i| dark(at, *i)).count();
                to_f64(dark_count) <= to_f64(line.len()) * LINE_SIDE_MAX_COVERAGE
            };
            before.is_none_or(light) && (after >= count || light(after))
        })
        .map(|line| Line {
            // The middle of the line.
            along: line.along + line.thickness / 2,
            ..line
        })
        .collect();
    kept.sort_by_key(|line| std::cmp::Reverse(line.len()));
    kept.truncate(MAX_LINES);
    kept
}

fn overlap(a0: usize, a1: usize, b0: usize, b1: usize) -> usize {
    a1.min(b1).saturating_sub(a0.max(b0))
}

/// The frame that contains `rect` grown by `margin` on each side, in the
/// shape (upright 2:3 or sideways 3:2) that wastes less, centred on it,
/// with a short side of at least `min_short`.
fn frame_around(page_index: u32, rect: Rect, margin: f64, min_short: f64) -> Crop {
    let (w, h) = (rect.width + 2.0 * margin, rect.height + 2.0 * margin);
    let limit = |short: f64| short.clamp(min_short, MAX_FRAME_SHORT_SIDE_PT);
    let upright_short = limit(w.max(h / 1.5));
    let sideways_short = limit(h.max(w / 1.5));
    let (short, rotation) = if upright_short <= sideways_short {
        (upright_short, Rotation::Upright)
    } else {
        (sideways_short, Rotation::Clockwise90)
    };
    Crop::centered(page_index, rect.center(), short, rotation)
}

/// The content-bounds frame for the whole page, else for the part of the
/// page holding most of the ink; `None` when neither fits on the page.
fn content_frame(raster: &PageRaster<'_>, page: Size, page_index: u32) -> Option<Crop> {
    let whole = (0, 0, raster.width, raster.height);
    let (total, bounds) = ink(raster, whole);
    if total == 0 {
        return None;
    }
    if let Some(crop) = bounds.and_then(|b| fitted(raster, b, page, page_index)) {
        return Some(crop);
    }
    let (w, h) = (raster.width, raster.height);
    let (hw, hh) = (w / 2, h / 2);
    // Smallest regions first: quadrants, then halves.
    let regions = [
        (0, 0, hw, hh),
        (hw, 0, w, hh),
        (0, hh, hw, h),
        (hw, hh, w, h),
        (0, 0, w, hh),
        (0, hh, w, h),
        (0, 0, hw, h),
        (hw, 0, w, h),
    ];
    regions.into_iter().find_map(|region| {
        let (count, bounds) = ink(raster, region);
        if to_f64(count) < to_f64(total) * REGION_MIN_INK_SHARE {
            return None;
        }
        bounds.and_then(|b| fitted(raster, b, page, page_index))
    })
}

/// The frame around pixel bounds `(x0, y0, x1, y1)`, moved onto the page
/// when it sticks out; `None` when it is larger than the page.
fn fitted(
    raster: &PageRaster<'_>,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
    page: Size,
    page_index: u32,
) -> Option<Crop> {
    let rect = Rect::new(
        raster.pt(x0),
        raster.pt(y0),
        raster.pt(x1 - x0),
        raster.pt(y1 - y0),
    );
    let crop = frame_around(page_index, rect, CONTENT_MARGIN_PT, FRAME_WIDTH_PT);
    let frame = crop.rect();
    if frame.width > page.width + 0.5 || frame.height > page.height + 0.5 {
        return None;
    }
    let x = frame.x.clamp(0.0, (page.width - frame.width).max(0.0));
    let y = frame.y.clamp(0.0, (page.height - frame.height).max(0.0));
    Crop::new(
        page_index,
        Rect::new(x, y, frame.width, frame.height),
        crop.rotation(),
    )
    .ok()
}

/// Ink pixels in the region `(x0, y0, x1, y1)` and their bounding box
/// (exclusive ends).
fn ink(
    raster: &PageRaster<'_>,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
) -> (usize, Option<(usize, usize, usize, usize)>) {
    let mut count = 0;
    let mut bounds: Option<(usize, usize, usize, usize)> = None;
    for y in y0..y1 {
        for x in x0..x1 {
            if raster.at(x, y) < INK_LEVEL {
                count += 1;
                bounds = Some(match bounds {
                    None => (x, y, x + 1, y + 1),
                    Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x + 1), d.max(y + 1)),
                });
            }
        }
    }
    (count, bounds)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "pixel counts of one page raster are far below 2^52"
)]
fn to_f64(value: usize) -> f64 {
    value as f64
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rounded and clamped to a non-negative range first"
)]
fn to_usize(value: f64) -> usize {
    if value.is_nan() {
        return 0;
    }
    value.round().clamp(0.0, f64::from(u32::MAX)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: Size = Size::new(595.0, 842.0);

    /// A white A4 page at `scale` pixels per point to draw on.
    struct Canvas {
        gray: Vec<u8>,
        width: usize,
        height: usize,
        scale: f64,
    }

    impl Canvas {
        fn a4(scale: f64) -> Self {
            let width = to_usize(A4.width * scale);
            let height = to_usize(A4.height * scale);
            Self {
                gray: vec![255; width * height],
                width,
                height,
                scale,
            }
        }

        fn fill(&mut self, x: f64, y: f64, w: f64, h: f64) {
            let px = |v: f64| to_usize(v * self.scale);
            for yy in px(y)..px(y + h).min(self.height) {
                for xx in px(x)..px(x + w).min(self.width) {
                    self.gray[yy * self.width + xx] = 0;
                }
            }
        }

        /// A rectangle outline of 0.75 pt lines, dashed 4 on / 3 off.
        fn dashed_box(&mut self, x: f64, y: f64, w: f64, h: f64) {
            let mut t = 0.0;
            while t < w {
                self.fill(x + t, y, 4.0_f64.min(w - t), 0.75);
                self.fill(x + t, y + h, 4.0_f64.min(w - t), 0.75);
                t += 7.0;
            }
            let mut t = 0.0;
            while t < h {
                self.fill(x, y + t, 0.75, 4.0_f64.min(h - t));
                self.fill(x + w, y + t, 0.75, 4.0_f64.min(h - t));
                t += 7.0;
            }
        }

        /// Lines of "text": 7 pt high strokes with word gaps.
        fn text(&mut self, x: f64, y: f64, w: f64, lines: usize) {
            for line in 0..lines {
                let top = y + to_f64(line) * 12.0;
                let mut t = 0.0;
                while t < w {
                    self.fill(x + t, top, 2.0, 7.0);
                    self.fill(x + t + 3.0, top + 2.0, 1.5, 5.0);
                    t += if (t / 5.0).round() % 7.0 == 6.0 {
                        9.0
                    } else {
                        5.0
                    };
                }
            }
        }

        /// A 1D barcode block.
        fn barcode(&mut self, x: f64, y: f64, w: f64, h: f64) {
            let mut t = 0.0;
            let mut i = 0;
            while t < w {
                let bar = [1.0, 2.0, 1.0, 3.0][i % 4];
                self.fill(x + t, y, bar, h);
                t += bar + [1.0, 1.0, 2.0, 1.0][i % 4];
                i += 1;
            }
        }

        fn raster(&self) -> PageRaster<'_> {
            PageRaster {
                gray: &self.gray,
                width: self.width,
                height: self.height,
                pixels_per_point: self.scale,
            }
        }
    }

    #[test]
    fn a_blank_page_has_no_suggestion() {
        let canvas = Canvas::a4(1.0);
        assert_eq!(suggest(&canvas.raster(), A4, 0), None);
    }

    #[test]
    fn a_label_sized_page_is_the_label() {
        // A 4 x 6 in page with a barcode near the top: the whole page, not
        // a frame around the barcode (which would enlarge it).
        let page = Size::new(288.0, 432.0);
        let mut gray = vec![255_u8; 288 * 432];
        for y in 40..120 {
            for x in (20..200).step_by(3) {
                gray[y * 288 + x] = 0;
            }
        }
        let raster = PageRaster {
            gray: &gray,
            width: 288,
            height: 432,
            pixels_per_point: 1.0,
        };
        let suggestion = suggest(&raster, page, 2).unwrap();
        assert_eq!(suggestion.reason, SuggestionReason::WholePage);
        assert_eq!(suggestion.crop, Crop::fit(2, page, Rotation::Upright));
        // Sideways on a landscape label page (6 x 4 in).
        let page = Size::new(432.0, 288.0);
        let raster = PageRaster {
            width: 432,
            height: 288,
            ..raster
        };
        let suggestion = suggest(&raster, page, 0).unwrap();
        assert_eq!(suggestion.crop.rotation(), Rotation::Clockwise90);
        assert!((suggestion.crop.scale_percent() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn finds_a_dashed_a6_outline_among_text_and_barcodes() {
        let mut canvas = Canvas::a4(1.5);
        // An A6 cut line in the top-left quarter with a label inside.
        canvas.dashed_box(20.0, 20.0, 297.6, 419.5);
        canvas.barcode(40.0, 60.0, 200.0, 60.0);
        canvas.text(40.0, 150.0, 240.0, 8);
        canvas.fill(220.0, 300.0, 70.0, 70.0);
        // Instructions on the right half and at the bottom.
        canvas.text(340.0, 30.0, 230.0, 30);
        canvas.text(30.0, 480.0, 530.0, 25);
        canvas.barcode(340.0, 420.0, 200.0, 40.0);
        let suggestion = suggest(&canvas.raster(), A4, 3).unwrap();
        assert_eq!(suggestion.reason, SuggestionReason::LabelOutline);
        let crop = suggestion.crop;
        assert_eq!(crop.page_index(), 3);
        assert_eq!(crop.rotation(), Rotation::Upright);
        // Snapped around the box: as wide as the box, a little taller.
        let rect = crop.rect();
        assert!((rect.width - 297.6).abs() < 2.0, "{rect:?}");
        assert!(rect.x <= 20.5 && rect.right() >= 317.0, "{rect:?}");
        assert!(rect.y <= 20.5 && rect.bottom() >= 439.0, "{rect:?}");
        assert!(
            (crop.scale_percent() - 96.8).abs() < 0.8,
            "{}",
            crop.scale_percent()
        );
    }

    #[test]
    fn a_landscape_outline_is_turned() {
        let mut canvas = Canvas::a4(1.0);
        canvas.dashed_box(70.0, 400.0, 432.0, 288.0);
        canvas.barcode(100.0, 450.0, 300.0, 80.0);
        let suggestion = suggest(&canvas.raster(), A4, 0).unwrap();
        assert_eq!(suggestion.reason, SuggestionReason::LabelOutline);
        assert_eq!(suggestion.crop.rotation(), Rotation::Clockwise90);
        assert!((suggestion.crop.scale_percent() - 100.0).abs() < 1.5);
    }

    #[test]
    fn text_blocks_and_page_borders_are_not_outlines() {
        let mut canvas = Canvas::a4(1.5);
        // A solid border around the whole page (A4 is too big) and a
        // paragraph of the right proportions.
        canvas.dashed_box(10.0, 10.0, 575.0, 822.0);
        canvas.text(60.0, 60.0, 280.0, 35);
        let suggestion = suggest(&canvas.raster(), A4, 0).unwrap();
        assert_ne!(suggestion.reason, SuggestionReason::LabelOutline);
    }

    #[test]
    fn content_bounds_and_the_densest_quadrant() {
        // A label-sized block of content alone on the page.
        let mut canvas = Canvas::a4(1.0);
        canvas.barcode(300.0, 450.0, 200.0, 100.0);
        canvas.text(300.0, 560.0, 220.0, 10);
        let suggestion = suggest(&canvas.raster(), A4, 0).unwrap();
        assert_eq!(suggestion.reason, SuggestionReason::ContentBounds);
        let rect = suggestion.crop.rect();
        assert!(rect.x <= 296.0 && rect.right() >= 524.0, "{rect:?}");
        assert!(rect.inside(A4, 0.5));

        // A label in the top-left quarter, a line of text across the
        // bottom: the bounds of everything are wider than a 2:3 frame on
        // A4 can be (561 pt), the quarter's are not.
        let mut canvas = Canvas::a4(1.0);
        canvas.barcode(30.0, 40.0, 220.0, 120.0);
        canvas.barcode(30.0, 200.0, 220.0, 150.0);
        canvas.text(12.0, 820.0, 572.0, 1);
        let suggestion = suggest(&canvas.raster(), A4, 0).unwrap();
        assert_eq!(suggestion.reason, SuggestionReason::ContentBounds);
        // The quarter's ink is smaller than a label: actual size, moved
        // onto the page, well clear of the text line.
        let rect = suggestion.crop.rect();
        assert_eq!(rect, Rect::new(0.0, 0.0, 288.0, 432.0));
        assert!((suggestion.crop.scale_percent() - 100.0).abs() < 1e-9);

        // Content everywhere: the whole page.
        let mut canvas = Canvas::a4(1.0);
        canvas.text(20.0, 20.0, 555.0, 66);
        let suggestion = suggest(&canvas.raster(), A4, 0).unwrap();
        assert_eq!(suggestion.reason, SuggestionReason::WholePage);
        assert_eq!(suggestion.crop, Crop::fit(0, A4, Rotation::Upright));
    }

    #[test]
    fn frames_around_boxes_keep_the_label_shape() {
        let crop = frame_around(
            0,
            Rect::new(0.0, 0.0, 297.6, 419.5),
            0.0,
            MIN_FRAME_SHORT_SIDE_PT,
        );
        assert_eq!(crop.rotation(), Rotation::Upright);
        assert!((crop.rect().width - 297.6).abs() < 1e-9);
        let crop = frame_around(
            0,
            Rect::new(0.0, 0.0, 500.0, 100.0),
            0.0,
            MIN_FRAME_SHORT_SIDE_PT,
        );
        assert_eq!(crop.rotation(), Rotation::Clockwise90);
        assert!((crop.rect().width - 500.0).abs() < 1e-9);
        let tiny = frame_around(
            0,
            Rect::new(10.0, 10.0, 1.0, 1.0),
            0.0,
            MIN_FRAME_SHORT_SIDE_PT,
        );
        assert!((tiny.short_side() - MIN_FRAME_SHORT_SIDE_PT).abs() < 1e-9);
        // Content frames are never enlarged: at least actual size, upright.
        let small = frame_around(0, Rect::new(100.0, 100.0, 120.0, 50.0), 4.0, FRAME_WIDTH_PT);
        assert_eq!(small.rotation(), Rotation::Upright);
        assert!((small.scale_percent() - 100.0).abs() < 1e-9);
    }
}
