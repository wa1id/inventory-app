import AppCore
import CoreGraphics
import Foundation

// LabelEditor: the 4x6 label frame (docs/thuis/label-editor.md). Owner: label editor.
// Geometry follows backend/docs/contracts/render.md: crop space is in points, origin top-left,
// y down; an image's crop space is 72/203 pt per pixel.

/// The frame's turn, clockwise.
public enum LabelRotation: Int, Sendable, Hashable, CaseIterable, Codable {
    case none = 0
    case quarter = 90
    case half = 180
    case threeQuarters = 270

    /// Width over height of the frame in crop space: 2:3 upright, 3:2 turned.
    public var aspect: CGFloat { self == .none || self == .half ? 2.0 / 3.0 : 3.0 / 2.0 }
}

/// The part of one page that prints, as the server stores it (`PUT /labels/{id}/crop`).
public struct LabelCrop: Sendable, Hashable {
    public var pageIndex: Int
    /// In the page's crop space.
    public var rect: CGRect
    public var rotation: LabelRotation

    public init(pageIndex: Int, rect: CGRect, rotation: LabelRotation) {
        self.pageIndex = pageIndex
        self.rect = rect
        self.rotation = rotation
    }

    /// The frame's short side in points: 288 pt is 100 %.
    public var shortSide: CGFloat { min(rect.width, rect.height) }
    /// `288 / short_side * 100`, what the editor shows as the scale.
    public var scalePercent: CGFloat { shortSide > 0 ? 288 / shortSide * 100 : 0 }
}

/// The reasons the label editor area gives texts for (docs/thuis/README.md, "Strings").
/// `Tests/LabelEditorTests/Fixtures/reasons.txt` is what the server sends; a test keeps the two equal.
public enum LabelEditorReasons {
    public static let all: Set<String> = Set([
        "file_empty", "file_name_invalid", "upload_interrupted", "file_too_large", "file_type",
        "file_encrypted", "file_unreadable", "too_many_pages", "page_too_large", "no_such_page",
        "frame_invalid", "preview_size", "render_timeout", "render_busy", "render_unavailable",
    ].map { "returns.\($0)" })
}
