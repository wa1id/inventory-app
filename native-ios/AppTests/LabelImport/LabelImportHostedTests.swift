import AppCore
import Foundation
@testable import Inventory
import LabelEditor
import Testing
import ThuisAPI

/// The label import in the app (docs/thuis/label-editor.md, "Tests"): "Open in Thuis" is declared
/// as release.md asks, a PDF opened in Thuis is routed to the import and its Inbox copy is deleted
/// once uploaded, the demo answers carry the whole flow to a print, and the share extension is
/// in the bundle with its activation rule.
@Suite("Label import (hosted)", .serialized)
@MainActor
struct LabelImportHostedTests {
    @Test("Open in Thuis: PDF, PNG, JPEG and HEIC, as an alternate viewer, never in place")
    func documentTypes() throws {
        let info = try #require(Bundle.main.infoDictionary)
        let types = try #require(info["CFBundleDocumentTypes"] as? [[String: Any]])
        let contentTypes = Set(types.flatMap { $0["LSItemContentTypes"] as? [String] ?? [] })
        #expect(contentTypes == ["com.adobe.pdf", "public.png", "public.jpeg", "public.heic"])
        for type in types {
            #expect(type["LSHandlerRank"] as? String == "Alternate")
            #expect(type["CFBundleTypeRole"] as? String == "Viewer")
        }
        #expect(info["LSSupportsOpeningDocumentsInPlace"] as? Bool == false)
    }

    @Test("a PDF opened in Thuis goes to the import, and its Inbox copy is deleted once uploaded")
    func openInThuisDeletesTheInboxCopy() async throws {
        let documents = try #require(FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first)
        let inbox = documents.appending(path: "Inbox", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: inbox, withIntermediateDirectories: true)
        let copy = inbox.appending(path: "return-label-a4-\(UUID().uuidString.prefix(8)).pdf")
        try LabelImportGallerySetup.file("labelimport-return-label-a4", "pdf").write(to: copy)
        defer { try? FileManager.default.removeItem(at: copy) }

        let config = ThuisConfig(origin: ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        #expect(ThuisRoute(url: copy, config: config) == .labelFile(copy))

        let context = try await Self.demoContext()
        let flow = LabelImportFlowModel(start: .file(copy, isInboxCopy: true), context: context, printer: nil)
        await flow.begin()
        guard case .choosingSpace(let spaces) = flow.step else {
            Issue.record("the demo person may add returns in several spaces: expected the question, got \(flow.step)")
            return
        }
        // Not uploaded yet: the copy stays while the person chooses.
        #expect(FileManager.default.fileExists(atPath: copy.path()))
        await flow.choose(spaceID: try #require(spaces.first).id)
        #expect(flow.step == .editing)
        #expect(!FileManager.default.fileExists(atPath: copy.path()))
        #expect(flow.finish() != nil)
    }

    @Test("cancelling an Open in Thuis import deletes the Inbox copy; other files stay")
    func cancellingDeletesOnlyTheInboxCopy() async throws {
        let documents = try #require(FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first)
        let inbox = documents.appending(path: "Inbox", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: inbox, withIntermediateDirectories: true)
        let copy = inbox.appending(path: "label-\(UUID().uuidString.prefix(8)).pdf")
        let own = documents.appending(path: "label-\(UUID().uuidString.prefix(8)).pdf")
        let pdf = LabelImportGallerySetup.file("labelimport-return-label-a4", "pdf")
        try pdf.write(to: copy)
        try pdf.write(to: own)
        defer {
            try? FileManager.default.removeItem(at: copy)
            try? FileManager.default.removeItem(at: own)
        }
        let context = try await Self.demoContext()
        let cancelled = LabelImportFlowModel(start: .file(copy, isInboxCopy: true), context: context, printer: nil)
        await cancelled.begin()
        _ = cancelled.finish()
        #expect(!FileManager.default.fileExists(atPath: copy.path()))
        let picked = LabelImportFlowModel(start: .file(own, isInboxCopy: true), context: context, printer: nil)
        await picked.begin()
        _ = picked.finish()
        #expect(FileManager.default.fileExists(atPath: own.path()))
    }

    @Test("the demo answers carry an import through the editor, the preview and a print")
    func demoFlowPrints() async throws {
        let context = try await Self.demoContext(remember: true)
        let printer = LabelEditorDevPrinter(client: context.api.client, texts: context.texts, language: "en")
        let flow = LabelImportFlowModel(
            start: .data(LabelImportGallerySetup.file("labelimport-return-label-a4", "pdf"), fileName: "return-label-a4.pdf"),
            context: context,
            printer: printer
        )
        await flow.begin()
        #expect(flow.step == .editing)
        let editor = try #require(flow.editor)
        editor.rotate()
        await editor.fit()
        #expect(editor.crop.rotation == .none)
        editor.actualSize()
        await flow.next()
        #expect(flow.step == .preview)
        guard case .ready = flow.preview else {
            Issue.record("no preview: \(flow.preview)")
            return
        }
        #expect(flow.offersPrint)
        await flow.printLabel()
        guard case .sent = flow.printing else {
            Issue.record("not sent: \(flow.printing)")
            return
        }
    }

    @Test("the share extension is in the bundle: Thuis, one PDF or picture, English and Dutch")
    func shareExtension() throws {
        let plugins = try #require(Bundle.main.builtInPlugInsURL)
        let info = try #require(NSDictionary(contentsOf: plugins.appending(path: "ThuisShare.appex/Info.plist")) as? [String: Any])
        #expect(info["CFBundleDisplayName"] as? String == "Thuis")
        #expect(info["CFBundleLocalizations"] as? [String] == ["en", "nl"])
        let attributes = (info["NSExtension"] as? [String: Any])?["NSExtensionAttributes"] as? [String: Any]
        let rule = try #require(attributes?["NSExtensionActivationRule"] as? String)
        #expect(rule.contains("com.adobe.pdf") && rule.contains("public.image") && rule.contains("@count == 1"))
    }

    /// The label import against the demo answers (core's `/me` of the demo person, an admin
    /// with four spaces).
    static func demoContext(remember: Bool = false) async throws -> LabelEditorContext {
        let config = ThuisConfig(origin: ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        let client = ThuisClientFactory.make(
            config: config,
            session: LabelImportHostedToken(),
            appVersion: "test",
            transport: DemoTransport(responders: [CoreDemoResponder(), LabelImportDemoResponder()])
        )
        let me = try await client.meGet().value { try $0.ok.body.json }
        let suite = "thuis.labelImport.hostedTests"
        UserDefaults.standard.removePersistentDomain(forName: suite)
        let defaults = try #require(UserDefaults(suiteName: suite))
        if remember, let personal = me.personalSpace {
            LabelSpaceMemory(defaults: defaults).remember(personal.id, userID: me.user.id)
        }
        return LabelEditorContext(client: client, problemTexts: ProblemTexts.thuis(language: "en"), account: LabelImportAccount(me: me, client: client), defaults: defaults)
    }
}

private struct LabelImportHostedToken: SessionTokenProvider {
    func currentToken() async -> String? { "thuis_s_demo" }
    func sessionRejected(token: String) async {}
}
