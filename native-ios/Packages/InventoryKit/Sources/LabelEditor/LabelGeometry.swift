import CoreGraphics
import Foundation

/// The frame's geometry, exactly as the server's (`backend/crates/render/src/geometry.rs`,
/// render.md "Geometry"): crop space in points, origin top-left, y down; the frame is 2:3 upright
/// and 3:2 turned; its short side maps to the label's 4 in and may be 36 to 2880 pt. The editor
/// only chooses the frame: what prints is rendered by the server.
public enum LabelGeometry {
    /// The frame's short side at 100 % (4 in).
    public static let actualShortSide: CGFloat = 288
    /// The frame's long side at 100 % (6 in).
    public static let actualLongSide: CGFloat = 432
    /// The smallest short side the server takes (800 %).
    public static let minShortSide: CGFloat = 36
    /// The largest short side the server takes (10 %).
    public static let maxShortSide: CGFloat = 2880
    /// One source pixel of a picture in crop space: printing it at 100 % puts one pixel on one dot.
    public static let imagePointsPerPixel: CGFloat = 72.0 / 203.0
    /// The printer's dots across the label: a picture with fewer pixels across the frame is enlarged.
    public static let labelWidthDots: CGFloat = 812
    /// Below this scale a PDF label prints smaller than the shop made it.
    public static let smallScaleWarningPercent: CGFloat = 90
    /// How far the frame may stick out of the page before it counts (render.md, 0.5 pt).
    public static let pageTolerance: CGFloat = 0.5

    /// A frame of `shortSide` (clamped to 36-2880 pt) centred on `center`.
    public static func centered(pageIndex: Int, center: CGPoint, shortSide: CGFloat, rotation: LabelRotation) -> LabelCrop {
        let short = shortSide.isFinite ? min(max(shortSide, minShortSide), maxShortSide) : actualShortSide
        let size = rotation.isSideways ? CGSize(width: short * 1.5, height: short) : CGSize(width: short, height: short * 1.5)
        let c = center.x.isFinite && center.y.isFinite ? center : .zero
        return LabelCrop(
            pageIndex: pageIndex,
            rect: CGRect(x: c.x - size.width / 2, y: c.y - size.height / 2, width: size.width, height: size.height),
            rotation: rotation
        )
    }

    /// The largest frame of `rotation` inside the page, centred (`Crop::fit`).
    public static func fit(page: CGSize, pageIndex: Int, rotation: LabelRotation) -> LabelCrop {
        let short = rotation.isSideways ? min(page.width / 1.5, page.height) : min(page.width, page.height / 1.5)
        return centered(pageIndex: pageIndex, center: CGPoint(x: page.width / 2, y: page.height / 2), shortSide: short, rotation: rotation)
    }

    /// Fit when the server cannot say where the label is: the largest frame inside the page,
    /// upright for the page's shape (sideways on a landscape page), centred. The server's own
    /// fallback for a blank page.
    public static func fit(page: CGSize, pageIndex: Int) -> LabelCrop {
        fit(page: page, pageIndex: pageIndex, rotation: page.width > page.height ? .quarter : .none)
    }

    /// Actual size: 100 % (288 x 432 pt, or 432 x 288 turned) centred on the current frame.
    public static func actualSize(around crop: LabelCrop) -> LabelCrop {
        centered(pageIndex: crop.pageIndex, center: crop.center, shortSide: actualShortSide, rotation: crop.rotation)
    }

    /// Actual size centred on the page.
    public static func actualSize(page: CGSize, pageIndex: Int, rotation: LabelRotation) -> LabelCrop {
        centered(pageIndex: pageIndex, center: CGPoint(x: page.width / 2, y: page.height / 2), shortSide: actualShortSide, rotation: rotation)
    }

    /// Rotate: a further 90 degrees clockwise about the frame's centre, same scale
    /// (`Crop::rotated_clockwise`).
    public static func rotated(_ crop: LabelCrop) -> LabelCrop {
        centered(pageIndex: crop.pageIndex, center: crop.center, shortSide: crop.shortSide, rotation: crop.rotation.clockwise)
    }

    /// The frame moved by `delta` (crop-space points). Its centre stays on the page, so the frame
    /// always overlaps it (the server refuses a frame entirely outside the page).
    public static func moved(_ crop: LabelCrop, by delta: CGSize, page: CGSize) -> LabelCrop {
        let center = CGPoint(x: crop.center.x + delta.width, y: crop.center.y + delta.height)
        return centered(pageIndex: crop.pageIndex, center: clampedToPage(center, page: page), shortSide: crop.shortSide, rotation: crop.rotation)
    }

    /// The frame grown (`factor` above 1) or shrunk about its centre, aspect kept, short side
    /// clamped to 36-2880 pt.
    public static func scaled(_ crop: LabelCrop, by factor: CGFloat, page: CGSize) -> LabelCrop {
        let factor = factor.isFinite && factor > 0 ? factor : 1
        return centered(pageIndex: crop.pageIndex, center: clampedToPage(crop.center, page: page), shortSide: crop.shortSide * factor, rotation: crop.rotation)
    }

    /// A frame at another print scale (`with_scale_percent`), centre kept.
    public static func withScalePercent(_ crop: LabelCrop, _ percent: CGFloat) -> LabelCrop {
        guard percent.isFinite, percent > 0 else { return crop }
        return centered(pageIndex: crop.pageIndex, center: crop.center, shortSide: actualShortSide * 100 / percent, rotation: crop.rotation)
    }

    /// Part of the frame is outside the page (0.5 pt tolerance).
    public static func extendsBeyondPage(_ crop: LabelCrop, page: CGSize) -> Bool {
        let r = crop.rect
        let t = pageTolerance
        return !(r.minX >= -t && r.minY >= -t && r.maxX <= page.width + t && r.maxY <= page.height + t)
    }

    /// The frame shares some area with the page.
    public static func overlapsPage(_ crop: LabelCrop, page: CGSize) -> Bool {
        let r = crop.rect
        return r.minX < page.width && r.minY < page.height && r.maxX > 0 && r.maxY > 0
    }

    /// A picture's crop-space size: one pixel is 72/203 pt.
    public static func imagePageSize(widthPixels: Int, heightPixels: Int) -> CGSize {
        CGSize(width: CGFloat(widthPixels) * imagePointsPerPixel, height: CGFloat(heightPixels) * imagePointsPerPixel)
    }

    /// How many source pixels of a picture lie across the frame's short side.
    public static func sourcePixelsAcrossShortSide(_ crop: LabelCrop) -> CGFloat {
        crop.shortSide / imagePointsPerPixel
    }

    /// The warnings that follow from the frame alone, in the server's order (`Crop::warnings`):
    /// a PDF below 90 %, a picture with fewer than 812 pixels across the frame, a frame that
    /// sticks out of the page. `blank` needs the rendered dots and comes from the server only.
    public static func warnings(for crop: LabelCrop, page: CGSize, isPicture: Bool) -> [LabelWarning] {
        var warnings: [LabelWarning] = []
        if isPicture {
            if sourcePixelsAcrossShortSide(crop) < labelWidthDots - 0.5 { warnings.append(.lowResolution) }
        } else if crop.scalePercent < smallScaleWarningPercent {
            warnings.append(.smallerThanActualSize)
        }
        if extendsBeyondPage(crop, page: page) { warnings.append(.extendsBeyondPage) }
        return warnings
    }

    private static func clampedToPage(_ point: CGPoint, page: CGSize) -> CGPoint {
        CGPoint(x: min(max(point.x, 0), max(page.width, 0)), y: min(max(point.y, 0), max(page.height, 0)))
    }
}

/// What the editor and the preview warn about (render.md, "Warnings").
public enum LabelWarning: String, Sendable, Hashable, CaseIterable {
    /// A PDF below 90 %: "Smaller than actual size. The barcode may not scan."
    case smallerThanActualSize = "smaller_than_actual_size"
    /// A picture with fewer than 812 pixels across the frame: "The picture may print blurry."
    case lowResolution = "low_resolution"
    /// "Part of the frame is outside the page."
    case extendsBeyondPage = "extends_beyond_page"
    /// "This label is empty. Check the page and the frame." (server only: it needs the dots)
    case blank
}
