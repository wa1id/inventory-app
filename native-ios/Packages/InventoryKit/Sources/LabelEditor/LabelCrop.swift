import AppCore
import CoreGraphics
import Foundation
import ThuisAPI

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
    public var aspect: CGFloat { isSideways ? 3.0 / 2.0 : 2.0 / 3.0 }

    /// The frame lies on its side (90 or 270): it is 3:2 on the page.
    public var isSideways: Bool { self == .quarter || self == .threeQuarters }

    /// A further 90 degrees clockwise.
    public var clockwise: LabelRotation {
        switch self {
        case .none: .quarter
        case .quarter: .half
        case .half: .threeQuarters
        case .threeQuarters: .none
        }
    }

    /// The server's degrees (0, 90, 180, 270); nil for anything else.
    public init?(degrees: Int) {
        self.init(rawValue: degrees)
    }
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
    /// The frame's centre in crop space.
    public var center: CGPoint { CGPoint(x: rect.midX, y: rect.midY) }

    /// The same frame within `tolerance` points (the server stores doubles; a frame read back
    /// may differ in the last digits from the one sent).
    public func isSame(as other: LabelCrop, tolerance: CGFloat = 0.01) -> Bool {
        pageIndex == other.pageIndex && rotation == other.rotation
            && abs(rect.minX - other.rect.minX) <= tolerance && abs(rect.minY - other.rect.minY) <= tolerance
            && abs(rect.width - other.rect.width) <= tolerance && abs(rect.height - other.rect.height) <= tolerance
    }
}

// MARK: The server's shapes

extension LabelCrop {
    /// The label's stored frame. An unknown rotation (never sent) reads as upright.
    public init(_ crop: Components.Schemas.ReturnsCrop) {
        self.init(
            pageIndex: Int(crop.pageIndex),
            rect: CGRect(crop.rect),
            rotation: LabelRotation(degrees: Int(crop.rotation)) ?? .none
        )
    }

    /// Where Fit puts the frame on `pageIndex`, taken as it is: frame and turn.
    public init(_ suggestion: Components.Schemas.ReturnsPageSuggestion, pageIndex: Int) {
        self.init(
            pageIndex: pageIndex,
            rect: CGRect(suggestion.rect),
            rotation: LabelRotation(degrees: Int(suggestion.rotation)) ?? .none
        )
    }

    /// The body of `returns_label_crop_set`.
    public var input: Components.Schemas.ReturnsCropInput {
        Components.Schemas.ReturnsCropInput(
            pageIndex: Int32(pageIndex),
            rect: Components.Schemas.ReturnsRect(
                height: Double(rect.height),
                width: Double(rect.width),
                x: Double(rect.minX),
                y: Double(rect.minY)
            ),
            rotation: Int32(rotation.rawValue)
        )
    }
}

extension CGRect {
    /// A crop-space rectangle from the server.
    public init(_ rect: Components.Schemas.ReturnsRect) {
        self.init(x: rect.x, y: rect.y, width: rect.width, height: rect.height)
    }
}

/// The reasons the label editor area gives texts for (docs/thuis/README.md, "Strings").
/// `Tests/LabelEditorTests/Fixtures/reasons.txt` is what the server sends; a test keeps the two equal.
public enum LabelEditorReasons {
    public static let all: Set<String> = Set([
        "file_empty", "file_name_invalid", "upload_interrupted", "file_too_large", "file_type",
        "file_encrypted", "file_unreadable", "too_many_pages", "page_too_large", "no_such_page",
        "frame_invalid", "preview_size", "render_timeout", "render_busy", "render_unavailable",
    ].map { "returns.\($0)" })

    /// The reasons that say the file itself is the trouble: the flow offers "Choose another file"
    /// for these (label-editor.md, "Import"), and "Try again" for the rest.
    public static let fileProblems: Set<String> = Set([
        "file_empty", "file_name_invalid", "upload_interrupted", "file_too_large", "file_type",
        "file_encrypted", "file_unreadable", "too_many_pages", "page_too_large",
    ].map { "returns.\($0)" })
}
