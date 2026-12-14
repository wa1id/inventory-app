import Foundation
import ThuisAPI

/// The pictures of a label's pages and the server's suggestions for them, kept in memory while
/// the flow runs (label-editor.md, "The editor": Fit's suggestion is "cached like the page
/// preview"). Small on purpose: the share extension has little memory, so only the last few
/// pages are kept, and never a page decoded at full size (the server sends PNGs sized to the
/// screen).
public actor LabelPagePreviews {
    /// The server's bounds for `max_px`.
    public static let minPixels = 64
    public static let maxPixels = 2048
    /// The most bytes one picture may have (a 2048 px page is far below).
    static let maxBytes = 16 * 1024 * 1024
    /// Pictures kept at once.
    static let capacity = 8

    struct PageKey: Hashable {
        let labelID: String
        let pageIndex: Int
        let pixels: Int
    }

    struct SuggestionKey: Hashable {
        let labelID: String
        let pageIndex: Int
    }

    private var pictures: [PageKey: Data] = [:]
    private var order: [PageKey] = []
    private var suggestions: [SuggestionKey: Components.Schemas.ReturnsPageSuggestion] = [:]

    public init() {}

    /// `max_px` for a view of `points` on its long side at `scale` pixels per point: rounded up to
    /// a multiple of 256 (so a rotation or a slightly different size reuses the same picture),
    /// within 64-2048.
    public static func pixels(forLongSide points: Double, scale: Double) -> Int {
        let wanted = max(points, 1) * max(scale, 1)
        let rounded = Int((wanted / 256).rounded(.up)) * 256
        return clampedSize(rounded)
    }

    /// `pixels` within the server's 64-2048.
    public static func clampedSize(_ pixels: Int) -> Int {
        min(max(pixels, minPixels), maxPixels)
    }

    /// The picture of a page, from memory or from the server. A label's file never changes (a new
    /// file is a new label), so its pages are kept across frame changes.
    public func page(_ api: LabelEditorAPI, labelID: String, pageIndex: Int, pixels: Int) async throws(LabelEditorFailure) -> Data {
        let key = PageKey(labelID: labelID, pageIndex: pageIndex, pixels: Self.clampedSize(pixels))
        if let data = pictures[key] { return data }
        // A somewhat larger picture of the same page already here serves too (not a full-screen
        // one for a thumbnail: decoding it would cost the extension's memory).
        if let larger = pictures.first(where: {
            $0.key.labelID == labelID && $0.key.pageIndex == pageIndex && $0.key.pixels >= key.pixels && $0.key.pixels <= key.pixels * 2
        }) {
            return larger.value
        }
        let data = try await api.pagePreview(labelID: labelID, pageIndex: pageIndex, maxPixels: key.pixels)
        store(data, for: key)
        return data
    }

    /// The server's suggestion for a page without `suggested`, from memory or from the server.
    public func suggestion(_ api: LabelEditorAPI, labelID: String, pageIndex: Int) async throws(LabelEditorFailure) -> Components.Schemas.ReturnsPageSuggestion {
        let key = SuggestionKey(labelID: labelID, pageIndex: pageIndex)
        if let known = suggestions[key] { return known }
        let suggestion = try await api.suggestion(labelID: labelID, pageIndex: pageIndex)
        suggestions[key] = suggestion
        return suggestion
    }

    /// How many pictures are kept (tests).
    public var pictureCount: Int { pictures.count }

    private func store(_ data: Data, for key: PageKey) {
        pictures[key] = data
        order.removeAll { $0 == key }
        order.append(key)
        while order.count > Self.capacity {
            let oldest = order.removeFirst()
            pictures[oldest] = nil
        }
    }
}
