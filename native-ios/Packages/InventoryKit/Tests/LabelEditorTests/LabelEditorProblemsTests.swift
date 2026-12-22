import AppCore
import Foundation
import InventoryStrings
@testable import LabelEditor
import Testing
import ThuisAPI

@Suite struct LabelEditorProblemsTests {
    /// The reasons the server sends (Fixtures/reasons.txt, from scripts/openapi/reasons.mjs) are
    /// exactly the ones the label editor writes texts for.
    @Test func reasonsMatchTheServer() throws {
        let url = try #require(Bundle.module.url(forResource: "reasons", withExtension: "txt", subdirectory: "Fixtures"))
        let server = Set(try String(contentsOf: url, encoding: .utf8).split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") })
        #expect(LabelEditorReasons.all == server)
        #expect(LabelEditorProblems().reasons == server)
        #expect(LabelEditorReasons.fileProblems.isSubset(of: server))
    }

    @Test func everyReasonHasItsOwnText() {
        let provider = LabelEditorProblems()
        var seen = Set<String>()
        for reason in LabelEditorReasons.all.sorted() {
            let problem = ThuisProblem(status: 422, code: .invalid, reason: reason, params: ["pages": "12", "max": "10"])
            let text = provider.text(for: problem)
            #expect(text?.isEmpty == false, "no text for \(reason)")
            if let text { #expect(seen.insert(text).inserted, "\(reason) repeats another reason's text") }
        }
        #expect(provider.text(for: ThuisProblem(status: 422, code: .invalid, reason: "returns.too_many_pages", params: ["pages": "12", "max": "10"]))
            == "This PDF has 12 pages; labels can have at most 10.")
        #expect(provider.text(for: ThuisProblem(status: 422, code: .invalid, reason: "returns.too_many_pages")) == nil)
        #expect(provider.text(for: ThuisProblem(status: 422, code: .invalid, reason: "returns.shop_changed")) == nil)
    }

    @Test func registeringTwiceClaimsOnce() {
        let texts = ProblemTexts.thuis(language: "en")
        LabelEditorProblems.register(in: texts)
        LabelEditorProblems.register(in: texts)
        #expect(texts.overlappingReasons.isEmpty)
        #expect(texts.claimedReasons == LabelEditorReasons.all.union(IdentityProblemTexts().reasons))
    }

    @Test func recordedRefusalsReadAsTheirTexts() throws {
        let texts = LabelEditorFixtures.texts()
        let fileType = ThuisProblem(try LabelEditorFixtures.decode(Components.Schemas.Problem.self, "returns_case_import.file_type"))
        #expect(texts.text(for: fileType) == L10n.LabelEditor.Problems.fileType)
        let empty = ThuisProblem(try LabelEditorFixtures.decode(Components.Schemas.Problem.self, "returns_case_import.file_empty"))
        #expect(texts.text(for: empty) == L10n.LabelEditor.Problems.fileEmpty)
        #expect(LabelEditorProblems.text(for: .tooLarge, in: texts) == L10n.LabelEditor.Problems.fileTooLarge)
        #expect(LabelEditorProblems.text(for: .unsupported, in: texts) == L10n.LabelEditor.Problems.fileType)
    }
}
