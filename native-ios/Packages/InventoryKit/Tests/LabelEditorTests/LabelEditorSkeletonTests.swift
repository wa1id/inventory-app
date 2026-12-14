import CoreGraphics
import Foundation
import LabelEditor
import Testing

@Suite struct LabelEditorSkeletonTests {
    @Test func actualSizeIsAHundredPercent() {
        let crop = LabelCrop(pageIndex: 0, rect: CGRect(x: 0, y: 0, width: 288, height: 432), rotation: .none)
        #expect(crop.scalePercent == 100)
        #expect(LabelRotation.quarter.aspect == 1.5)
    }

    /// The reasons the server sends (Fixtures/reasons.txt, from scripts/openapi/reasons.mjs) are
    /// exactly the ones the label editor writes texts for.
    @Test func reasonsMatchTheServer() throws {
        let url = try #require(Bundle.module.url(forResource: "reasons", withExtension: "txt", subdirectory: "Fixtures"))
        let server = Set(try String(contentsOf: url, encoding: .utf8).split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") })
        #expect(LabelEditorReasons.all == server)
    }
}
