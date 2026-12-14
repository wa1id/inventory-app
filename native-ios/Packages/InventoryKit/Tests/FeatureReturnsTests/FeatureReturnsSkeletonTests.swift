import FeatureReturns
import Foundation
import LabelEditor
import Testing

@Suite struct FeatureReturnsSkeletonTests {
    /// The reasons the server sends (Fixtures/reasons.txt, from scripts/openapi/reasons.mjs) are
    /// exactly the ones returns writes texts for, and none is also label editor's.
    @Test func reasonsMatchTheServer() throws {
        let url = try #require(Bundle.module.url(forResource: "reasons", withExtension: "txt", subdirectory: "Fixtures"))
        let server = Set(try String(contentsOf: url, encoding: .utf8).split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") })
        #expect(ReturnsReasons.all == server)
        #expect(ReturnsReasons.all.isDisjoint(with: LabelEditorReasons.all))
    }
}
