//! Crop space, the label frame and the mapping between them
//! (render.md, "Geometry"). Pure arithmetic: the real and the fake renderer,
//! the returns module and its tests all use these functions, so the numbers
//! agree everywhere.
//!
//! * **Crop space** (per page): points (1/72 in), origin at the top-left
//!   corner of the page as a viewer shows it, x to the right, y down. A PDF
//!   page's box is its CropBox (MediaBox when absent) after its `/Rotate`.
//!   An image's page is the image after its EXIF orientation, one pixel =
//!   [`IMAGE_POINTS_PER_PIXEL`] points.
//! * **The frame** is a [`Rect`] in crop space with aspect 2:3 (upright) or
//!   3:2 (sideways, when the rotation is 90 or 270 degrees).
//! * **Order**: crop first (the rectangle, on the unrotated page), then turn
//!   the cropped content clockwise by the rotation, then scale it to
//!   812 x 1218 dots. The frame's short side corresponds to the label's 4 in.

use serde::{Deserialize, Serialize};

use crate::error::RenderError;
use crate::limits::{
    ASPECT_TOLERANCE, FRAME_HEIGHT_PT, FRAME_WIDTH_PT, IMAGE_POINTS_PER_PIXEL, LABEL_HEIGHT_DOTS,
    LABEL_PAGE_MAX_SHORT_PT, LABEL_WIDTH_DOTS, MAX_FRAME_SHORT_SIDE_PT, MIN_FRAME_SHORT_SIDE_PT,
    SMALL_SCALE_WARNING_PERCENT,
};
use crate::{MediaType, Warning};

/// A size in crop-space points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Size {
    /// Width in points.
    pub width: f64,
    /// Height in points.
    pub height: f64,
}

impl Size {
    /// A size in points.
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }

    /// An image's crop-space size: one pixel is 72/203 pt.
    pub fn of_image(width_px: u32, height_px: u32) -> Self {
        Self::new(
            f64::from(width_px) * IMAGE_POINTS_PER_PIXEL,
            f64::from(height_px) * IMAGE_POINTS_PER_PIXEL,
        )
    }

    /// Wider than high.
    pub fn is_landscape(self) -> bool {
        self.width > self.height
    }

    /// The page is a label itself: its short side is at most
    /// [`LABEL_PAGE_MAX_SHORT_PT`] (4 x 6 in, 100 x 150 mm, A6).
    pub fn is_label_sized(self) -> bool {
        self.width.min(self.height) <= LABEL_PAGE_MAX_SHORT_PT
    }
}

/// A rectangle in crop-space points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl Rect {
    /// A rectangle.
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Right edge.
    pub fn right(self) -> f64 {
        self.x + self.width
    }

    /// Bottom edge.
    pub fn bottom(self) -> f64 {
        self.y + self.height
    }

    /// The centre point.
    pub fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// Shares some area with the page `(0, 0, page.width, page.height)`.
    pub fn overlaps(self, page: Size) -> bool {
        self.x < page.width && self.y < page.height && self.right() > 0.0 && self.bottom() > 0.0
    }

    /// Lies within the page, allowing `tolerance` points on each side.
    pub fn inside(self, page: Size, tolerance: f64) -> bool {
        self.x >= -tolerance
            && self.y >= -tolerance
            && self.right() <= page.width + tolerance
            && self.bottom() <= page.height + tolerance
    }

    fn is_finite(self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite())
    }
}

/// How far the cropped content is turned, clockwise, to become the upright
/// label. JSON: the degrees as a number (0, 90, 180, 270).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub enum Rotation {
    /// 0 degrees: the frame is upright (2:3).
    #[default]
    Upright,
    /// 90 degrees clockwise: the frame is sideways (3:2).
    Clockwise90,
    /// 180 degrees: the frame is upright (2:3), content upside down.
    UpsideDown,
    /// 270 degrees clockwise (90 counter-clockwise): the frame is sideways.
    Clockwise270,
}

impl Rotation {
    /// Every rotation, in clockwise order.
    pub const ALL: [Self; 4] = [
        Self::Upright,
        Self::Clockwise90,
        Self::UpsideDown,
        Self::Clockwise270,
    ];

    /// Degrees clockwise: 0, 90, 180 or 270.
    pub const fn degrees(self) -> u16 {
        match self {
            Self::Upright => 0,
            Self::Clockwise90 => 90,
            Self::UpsideDown => 180,
            Self::Clockwise270 => 270,
        }
    }

    /// From 0, 90, 180 or 270.
    pub const fn from_degrees(degrees: u16) -> Option<Self> {
        match degrees {
            0 => Some(Self::Upright),
            90 => Some(Self::Clockwise90),
            180 => Some(Self::UpsideDown),
            270 => Some(Self::Clockwise270),
            _ => None,
        }
    }

    /// A further 90 degrees clockwise (what the "Rotate" button does).
    pub const fn clockwise(self) -> Self {
        match self {
            Self::Upright => Self::Clockwise90,
            Self::Clockwise90 => Self::UpsideDown,
            Self::UpsideDown => Self::Clockwise270,
            Self::Clockwise270 => Self::Upright,
        }
    }

    /// 90 or 270: the frame on the page is landscape (3:2).
    pub const fn is_sideways(self) -> bool {
        matches!(self, Self::Clockwise90 | Self::Clockwise270)
    }
}

impl From<Rotation> for u16 {
    fn from(rotation: Rotation) -> Self {
        rotation.degrees()
    }
}

impl TryFrom<u16> for Rotation {
    type Error = RenderError;

    fn try_from(degrees: u16) -> Result<Self, Self::Error> {
        Self::from_degrees(degrees).ok_or_else(|| {
            RenderError::InvalidCrop(format!(
                "rotation must be 0, 90, 180 or 270 degrees, not {degrees}"
            ))
        })
    }
}

/// A validated frame on one page: what gets printed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crop {
    page_index: u32,
    rect: Rect,
    rotation: Rotation,
}

impl Crop {
    /// Checks and normalises a frame: finite numbers, aspect 2:3 (upright)
    /// or 3:2 (sideways) within [`ASPECT_TOLERANCE`] (the height is then
    /// snapped to the exact value), short side within
    /// [`MIN_FRAME_SHORT_SIDE_PT`]..=[`MAX_FRAME_SHORT_SIDE_PT`]. Whether it
    /// touches the page is [`Crop::check_page`].
    pub fn new(page_index: u32, rect: Rect, rotation: Rotation) -> Result<Self, RenderError> {
        if !rect.is_finite() {
            return Err(invalid("the frame must be finite numbers"));
        }
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return Err(invalid("the frame must have a positive width and height"));
        }
        let expected = exact_height(rect.width, rotation);
        let tolerance = (expected * ASPECT_TOLERANCE).max(0.5);
        if (rect.height - expected).abs() > tolerance {
            let shape = if rotation.is_sideways() { "3:2" } else { "2:3" };
            return Err(invalid(format!(
                "the frame must be {shape} (width:height) for a rotation of {} degrees",
                rotation.degrees()
            )));
        }
        let rect = Rect {
            height: expected,
            ..rect
        };
        let short = rect.width.min(rect.height);
        if !(MIN_FRAME_SHORT_SIDE_PT..=MAX_FRAME_SHORT_SIDE_PT).contains(&short) {
            return Err(invalid(format!(
                "the frame's short side must be {MIN_FRAME_SHORT_SIDE_PT}-{MAX_FRAME_SHORT_SIDE_PT} pt \
                 (scale 800 % to 10 %)"
            )));
        }
        Ok(Self {
            page_index,
            rect,
            rotation,
        })
    }

    /// The largest frame of this rotation that fits inside the page,
    /// centred ("Fit"). The short side is clamped to the allowed range, so
    /// on a huge page the frame may be smaller than the page.
    pub fn fit(page_index: u32, page: Size, rotation: Rotation) -> Self {
        let short = if rotation.is_sideways() {
            // Frame is 1.5 short wide and 1 short high.
            (page.width / 1.5).min(page.height)
        } else {
            page.width.min(page.height / 1.5)
        };
        let center = (page.width / 2.0, page.height / 2.0);
        Self::centered(page_index, center, short, rotation)
    }

    /// A 100 % frame (288 x 432 pt, or 432 x 288 sideways) centred on
    /// `center` ("Actual size").
    pub fn actual_size(page_index: u32, center: (f64, f64), rotation: Rotation) -> Self {
        Self::centered(page_index, center, FRAME_WIDTH_PT, rotation)
    }

    /// A frame with the given short side (clamped to the allowed range)
    /// centred on `center`.
    pub fn centered(
        page_index: u32,
        center: (f64, f64),
        short_side: f64,
        rotation: Rotation,
    ) -> Self {
        let short = if short_side.is_finite() {
            short_side.clamp(MIN_FRAME_SHORT_SIDE_PT, MAX_FRAME_SHORT_SIDE_PT)
        } else {
            FRAME_WIDTH_PT
        };
        let (width, height) = if rotation.is_sideways() {
            (short * 1.5, short)
        } else {
            (short, short * 1.5)
        };
        let (cx, cy) = if center.0.is_finite() && center.1.is_finite() {
            center
        } else {
            (0.0, 0.0)
        };
        Self {
            page_index,
            rect: Rect::new(cx - width / 2.0, cy - height / 2.0, width, height),
            rotation,
        }
    }

    /// The page this frame is on (0-based).
    pub const fn page_index(&self) -> u32 {
        self.page_index
    }

    /// The frame in crop space (height exactly 1.5 or 2/3 of the width).
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// The rotation.
    pub const fn rotation(&self) -> Rotation {
        self.rotation
    }

    /// The frame's short side in points (maps to the label's 4 in).
    pub fn short_side(&self) -> f64 {
        self.rect.width.min(self.rect.height)
    }

    /// Printed size relative to the source: `288 / short side * 100`.
    /// 100 = actual size; below 100 the label is printed smaller.
    pub fn scale_percent(&self) -> f64 {
        FRAME_WIDTH_PT / self.short_side() * 100.0
    }

    /// The same frame, centre kept, at another scale.
    pub fn with_scale_percent(&self, percent: f64) -> Result<Self, RenderError> {
        if !percent.is_finite() || percent <= 0.0 {
            return Err(invalid("the scale must be a positive number"));
        }
        let short = FRAME_WIDTH_PT * 100.0 / percent;
        if !(MIN_FRAME_SHORT_SIDE_PT..=MAX_FRAME_SHORT_SIDE_PT).contains(&short) {
            return Err(invalid("the scale must be between 10 % and 800 %"));
        }
        Ok(Self::centered(
            self.page_index,
            self.rect.center(),
            short,
            self.rotation,
        ))
    }

    /// Turned a further 90 degrees clockwise about its centre, scale kept
    /// (the frame switches between upright and sideways).
    pub fn rotated_clockwise(&self) -> Self {
        Self::centered(
            self.page_index,
            self.rect.center(),
            self.short_side(),
            self.rotation.clockwise(),
        )
    }

    /// The frame must share some area with the page.
    pub fn check_page(&self, page: Size) -> Result<(), RenderError> {
        if self.rect.overlaps(page) {
            Ok(())
        } else {
            Err(invalid("the frame is entirely outside the page"))
        }
    }

    /// Label point `(u, v)` (points, `u` in 0..=288 across, `v` in 0..=432
    /// down, on the upright label) to crop space.
    pub fn label_to_page(&self, u: f64, v: f64) -> (f64, f64) {
        let k = self.short_side() / FRAME_WIDTH_PT;
        let (a, b) = match self.rotation {
            Rotation::Upright => (u, v),
            Rotation::Clockwise90 => (v, FRAME_WIDTH_PT - u),
            Rotation::UpsideDown => (FRAME_WIDTH_PT - u, FRAME_HEIGHT_PT - v),
            Rotation::Clockwise270 => (FRAME_HEIGHT_PT - v, u),
        };
        (self.rect.x + k * a, self.rect.y + k * b)
    }

    /// Crop-space point to label point `(u, v)`; the inverse of
    /// [`Crop::label_to_page`]. Outside 0..=288 x 0..=432 means "not on the
    /// label".
    pub fn page_to_label(&self, x: f64, y: f64) -> (f64, f64) {
        let k = self.short_side() / FRAME_WIDTH_PT;
        let a = (x - self.rect.x) / k;
        let b = (y - self.rect.y) / k;
        match self.rotation {
            Rotation::Upright => (a, b),
            Rotation::Clockwise90 => (FRAME_WIDTH_PT - b, a),
            Rotation::UpsideDown => (FRAME_WIDTH_PT - a, FRAME_HEIGHT_PT - b),
            Rotation::Clockwise270 => (b, FRAME_HEIGHT_PT - a),
        }
    }

    /// The crop-space point under the centre of label dot `(x, y)`
    /// (0..812, 0..1218). Renderers sample here.
    pub fn dot_to_page(&self, x_dot: u32, y_dot: u32) -> (f64, f64) {
        let u = (f64::from(x_dot) + 0.5) * FRAME_WIDTH_PT / f64::from(LABEL_WIDTH_DOTS);
        let v = (f64::from(y_dot) + 0.5) * FRAME_HEIGHT_PT / f64::from(LABEL_HEIGHT_DOTS);
        self.label_to_page(u, v)
    }

    /// The warnings that follow from the frame alone (not
    /// [`Warning::Blank`], which needs the rendered dots).
    pub fn warnings(&self, media_type: MediaType, page: Size) -> Vec<Warning> {
        let mut warnings = Vec::new();
        match media_type {
            MediaType::Pdf => {
                let scale = self.scale_percent();
                if scale < SMALL_SCALE_WARNING_PERCENT {
                    warnings.push(Warning::SmallerThanActualSize {
                        scale_percent: (scale * 10.0).round() / 10.0,
                    });
                }
            }
            MediaType::Png | MediaType::Jpeg => {
                let source_px = self.short_side() / IMAGE_POINTS_PER_PIXEL;
                if source_px < f64::from(LABEL_WIDTH_DOTS) - 0.5 {
                    warnings.push(Warning::LowResolution {
                        source_pixels: round_u32(source_px),
                    });
                }
            }
        }
        if !self.rect.inside(page, 0.5) {
            warnings.push(Warning::ExtendsBeyondPage);
        }
        warnings
    }
}

/// The exact frame height for a width and rotation.
fn exact_height(width: f64, rotation: Rotation) -> f64 {
    if rotation.is_sideways() {
        width * 2.0 / 3.0
    } else {
        width * 1.5
    }
}

fn invalid(reason: impl Into<String>) -> RenderError {
    RenderError::InvalidCrop(reason.into())
}

/// Rounds a non-negative, finite value to `u32` (saturating).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=u32::MAX first"
)]
pub(crate) fn round_u32(value: f64) -> u32 {
    if value.is_nan() {
        return 0;
    }
    value.round().clamp(0.0, f64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: Size = Size::new(595.0, 842.0);

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn upright_actual_size_maps_label_corners_to_the_frame() {
        let crop = Crop::actual_size(0, (200.0, 300.0), Rotation::Upright);
        assert_eq!(crop.rect(), Rect::new(56.0, 84.0, 288.0, 432.0));
        assert!((crop.scale_percent() - 100.0).abs() < 1e-9);
        assert!(close(crop.label_to_page(0.0, 0.0), (56.0, 84.0)));
        assert!(close(crop.label_to_page(288.0, 432.0), (344.0, 516.0)));
    }

    #[test]
    fn clockwise_90_puts_the_frame_bottom_left_at_the_label_top_left() {
        let crop = Crop::new(
            0,
            Rect::new(10.0, 20.0, 432.0, 288.0),
            Rotation::Clockwise90,
        )
        .unwrap();
        // Label top-left comes from the frame's bottom-left.
        assert!(close(crop.label_to_page(0.0, 0.0), (10.0, 308.0)));
        // Label top-right comes from the frame's top-left.
        assert!(close(crop.label_to_page(288.0, 0.0), (10.0, 20.0)));
        // Label bottom-left comes from the frame's bottom-right.
        assert!(close(crop.label_to_page(0.0, 432.0), (442.0, 308.0)));
    }

    #[test]
    fn upside_down_and_270_corners() {
        let crop = Crop::new(0, Rect::new(0.0, 0.0, 288.0, 432.0), Rotation::UpsideDown).unwrap();
        assert!(close(crop.label_to_page(0.0, 0.0), (288.0, 432.0)));
        let crop = Crop::new(0, Rect::new(0.0, 0.0, 432.0, 288.0), Rotation::Clockwise270).unwrap();
        // Label top-left comes from the frame's top-right.
        assert!(close(crop.label_to_page(0.0, 0.0), (432.0, 0.0)));
        // Label bottom-left comes from the frame's top-left.
        assert!(close(crop.label_to_page(0.0, 432.0), (0.0, 0.0)));
    }

    #[test]
    fn page_to_label_inverts_label_to_page() {
        for rotation in Rotation::ALL {
            let crop = Crop::fit(0, A4, rotation).with_scale_percent(87.5).unwrap();
            for (u, v) in [(0.0, 0.0), (288.0, 0.0), (17.5, 401.25), (144.0, 216.0)] {
                let (x, y) = crop.label_to_page(u, v);
                assert!(close(crop.page_to_label(x, y), (u, v)), "{rotation:?}");
            }
        }
    }

    #[test]
    fn new_snaps_the_height_and_refuses_the_wrong_shape() {
        let crop = Crop::new(0, Rect::new(0.0, 0.0, 300.0, 450.4), Rotation::Upright).unwrap();
        assert!((crop.rect().height - 450.0).abs() < 1e-9);
        assert!(Crop::new(0, Rect::new(0.0, 0.0, 300.0, 300.0), Rotation::Upright).is_err());
        assert!(Crop::new(0, Rect::new(0.0, 0.0, 300.0, 450.0), Rotation::Clockwise90).is_err());
        assert!(Crop::new(0, Rect::new(0.0, 0.0, 10.0, 15.0), Rotation::Upright).is_err());
        assert!(Crop::new(0, Rect::new(f64::NAN, 0.0, 288.0, 432.0), Rotation::Upright).is_err());
    }

    #[test]
    fn fit_on_a4_and_landscape() {
        let crop = Crop::fit(0, A4, Rotation::Upright);
        // A4 is narrower than 2:3 relative to its height? 595/842 = 0.707 > 0.667: height binds.
        assert!((crop.rect().height - 842.0).abs() < 1e-9);
        assert!(crop.rect().inside(A4, 1e-9));
        let sideways = Crop::fit(0, A4, Rotation::Clockwise90);
        assert!((sideways.rect().width - 595.0).abs() < 1e-9);
        assert!(sideways.rect().inside(A4, 1e-9));
    }

    #[test]
    fn rotate_keeps_centre_and_scale() {
        let crop = Crop::actual_size(1, (300.0, 400.0), Rotation::Upright).rotated_clockwise();
        assert_eq!(crop.rotation(), Rotation::Clockwise90);
        assert_eq!(crop.rect(), Rect::new(84.0, 256.0, 432.0, 288.0));
        assert_eq!(crop.page_index(), 1);
    }

    #[test]
    fn warnings_follow_scale_and_page() {
        let small = Crop::fit(0, A4, Rotation::Upright);
        assert!(matches!(
            small.warnings(MediaType::Pdf, A4).as_slice(),
            [Warning::SmallerThanActualSize { .. }]
        ));
        let actual = Crop::actual_size(0, (297.5, 421.0), Rotation::Upright);
        assert!(actual.warnings(MediaType::Pdf, A4).is_empty());
        // A 600 x 900 px image fitted: 600 source pixels across 4 in.
        let image = Size::of_image(600, 900);
        let fitted = Crop::fit(0, image, Rotation::Upright);
        assert_eq!(
            fitted.warnings(MediaType::Png, image),
            vec![Warning::LowResolution { source_pixels: 600 }]
        );
        let outside = Crop::actual_size(0, (0.0, 0.0), Rotation::Upright);
        assert!(
            outside
                .warnings(MediaType::Pdf, A4)
                .contains(&Warning::ExtendsBeyondPage)
        );
        let away = Crop::actual_size(0, (-1000.0, -1000.0), Rotation::Upright);
        assert!(away.check_page(A4).is_err());
    }

    #[test]
    fn rotation_json_is_degrees() {
        assert_eq!(u16::from(Rotation::Clockwise270), 270);
        assert_eq!(Rotation::try_from(90).unwrap(), Rotation::Clockwise90);
        assert!(Rotation::try_from(45).is_err());
    }
}
