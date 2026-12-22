import AppCore
import Foundation
import InventoryStrings
@testable import LabelEditor
import Testing
import ThuisAPI

/// The import flow (label-editor.md, "Import" and "Print step"): the space, the upload and its
/// refusals, the Inbox copy, the editor, the preview and the print step against a test printer.
@MainActor
@Suite struct LabelEditorFlowTests {
    static let pdf = Data("%PDF-1.7\n%%EOF\n".utf8)

    func flow(
        _ transport: LabelEditorReplayTransport,
        start: LabelImportFlowModel.Start = .data(pdf, fileName: "return-label-a4.pdf"),
        target: LabelImportFlowModel.Target = .newCase(title: nil),
        me: Components.Schemas.Me? = nil,
        defaults: UserDefaults = LabelEditorFixtures.defaults(),
        printer: (any LabelPrinting)? = nil,
        inbox: LabelInbox = LabelInbox(documents: nil)
    ) throws -> LabelImportFlowModel {
        let context = LabelEditorFixtures.context(transport, me: try me ?? LabelEditorFixtures.me(writableSpaces: 1), defaults: defaults)
        return LabelImportFlowModel(start: start, target: target, context: context, printer: printer, inbox: inbox)
    }

    func importing() throws -> LabelEditorReplayTransport {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_case_import", with: try .fixture("returns_case_import.created", status: .created, etag: "\"2\""))
        return transport
    }

    // MARK: Space

    @Test func oneWritableSpaceIsUsedWithoutAsking() async throws {
        let transport = try importing()
        let model = try flow(transport)
        await model.begin()
        #expect(model.step == .editing)
        let me = try LabelEditorFixtures.me()
        let personal = try #require(me.personalSpace)
        #expect(transport.sent("returns_case_import").first?.request.path?.contains("space_id=\(personal.id)") == true)
        let created = try LabelEditorFixtures.detail("returns_case_import.created")
        #expect(model.caseID == created._case.id)
        #expect(model.editor?.labelID == created.label?.id)
        #expect(model.notice == nil)
        #expect(model.caseInfo?.title == "Zalando")
    }

    @Test func severalSpacesAskOnceAndAreRemembered() async throws {
        let defaults = LabelEditorFixtures.defaults()
        let me = try LabelEditorFixtures.me()
        let transport = try importing()
        let model = try flow(transport, me: me, defaults: defaults)
        await model.begin()
        guard case .choosingSpace(let spaces) = model.step else {
            Issue.record("expected the space question, got \(model.step)")
            return
        }
        #expect(spaces.map(\.kind) == [.personal, .shared])
        #expect(transport.sent.isEmpty)
        let house = try #require(spaces.last)
        await model.choose(spaceID: house.id)
        #expect(model.step == .editing)
        #expect(transport.sent("returns_case_import").first?.request.path?.contains("space_id=\(house.id)") == true)
        #expect(LabelSpaceMemory(defaults: defaults).remembered(userID: me.user.id) == house.id)

        // The next import goes there without asking.
        let next = try importing()
        let again = try flow(next, me: me, defaults: defaults)
        await again.begin()
        #expect(again.step == .editing)
        #expect(next.sent("returns_case_import").first?.request.path?.contains("space_id=\(house.id)") == true)
    }

    @Test func withoutReturnsWriteNothingIsImported() async throws {
        let transport = try importing()
        let model = try flow(transport, me: try LabelEditorFixtures.me(writableSpaces: 0))
        await model.begin()
        #expect(model.step == .noSpace)
        #expect(transport.sent.isEmpty)
    }

    // MARK: Upload

    @Test func aFileProblemOffersAnotherFile() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_case_import", with: try .fixture("returns_case_import.file_type", status: .unsupportedMediaType))
        let model = try flow(transport)
        await model.begin()
        #expect(model.step == .failed(text: L10n.LabelEditor.Problems.fileType, isFileProblem: true))
        #expect(model.editor == nil)
        // Retry is for the rest.
        await model.retry()
        #expect(transport.sent("returns_case_import").count == 1)
    }

    @Test func aFileRefusedOnThePhoneIsNeverSent() async throws {
        let transport = try importing()
        let model = try flow(transport, start: .data(Data(), fileName: "empty.pdf"))
        await model.begin()
        #expect(model.step == .failed(text: L10n.LabelEditor.Problems.fileEmpty, isFileProblem: true))
        #expect(transport.sent.isEmpty)
    }

    @Test func offlineOffersTryAgain() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_case_import", with: .offline, try .fixture("returns_case_import.created", status: .created))
        let model = try flow(transport)
        await model.begin()
        #expect(model.step == .failed(text: LabelEditorProblems.offlineText, isFileProblem: false))
        await model.retry()
        #expect(model.step == .editing)
        #expect(transport.sent("returns_case_import").count == 2)
    }

    @Test func theSameFileAgainSaysSo() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_case_import", with: try .fixture("returns_case_import.already_imported"))
        let model = try flow(transport)
        await model.begin()
        #expect(model.step == .editing)
        #expect(model.notice == L10n.LabelEditor.Upload.alreadyImported)
    }

    @Test func theInboxCopyGoesOnceUploadedAndNothingElse() async throws {
        let documents = FileManager.default.temporaryDirectory.appending(path: "labelEditor-docs-\(UUID().uuidString)", directoryHint: .isDirectory)
        let inboxFolder = documents.appending(path: "Inbox", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: inboxFolder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: documents) }
        let copy = inboxFolder.appending(path: "return-label-a4.pdf")
        try Self.pdf.write(to: copy)
        let inbox = LabelInbox(documents: documents)
        #expect(inbox.holds(copy))

        let model = try flow(try importing(), start: .file(copy, isInboxCopy: true), inbox: inbox)
        await model.begin()
        #expect(model.step == .editing)
        #expect(!FileManager.default.fileExists(atPath: copy.path()))

        // A file that is not in the Inbox stays, even when called one.
        let own = documents.appending(path: "mine.pdf")
        try Self.pdf.write(to: own)
        let other = try flow(try importing(), start: .file(own, isInboxCopy: true), inbox: inbox)
        await other.begin()
        _ = other.finish()
        #expect(FileManager.default.fileExists(atPath: own.path()))
    }

    @Test func cancellingDeletesTheInboxCopyToo() async throws {
        let documents = FileManager.default.temporaryDirectory.appending(path: "labelEditor-docs-\(UUID().uuidString)", directoryHint: .isDirectory)
        let inboxFolder = documents.appending(path: "Inbox", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: inboxFolder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: documents) }
        let copy = inboxFolder.appending(path: "label.pdf")
        try Self.pdf.write(to: copy)
        let model = try flow(try importing(), start: .file(copy, isInboxCopy: true), me: try LabelEditorFixtures.me(), inbox: LabelInbox(documents: documents))
        await model.begin()
        guard case .choosingSpace = model.step else {
            Issue.record("expected the space question")
            return
        }
        #expect(FileManager.default.fileExists(atPath: copy.path()))
        #expect(model.finish() == nil)
        #expect(!FileManager.default.fileExists(atPath: copy.path()))
    }

    @Test func aNewLabelForAReturn() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_create", with: try .fixture("returns_label_create.created", status: .created))
        transport.answer("returns_case_get", with: try .fixture("returns_case_get.ok"))
        let created = try LabelEditorFixtures.detail("returns_case_import.created")
        let model = try flow(transport, target: .newLabel(caseID: created._case.id))
        await model.begin()
        #expect(model.step == .editing)
        #expect(model.editor?.phase == .ready)
        #expect(model.caseInfo?.id == created._case.id)
        #expect(model.editor?.pages.count == 2)
        // No position is saved for the two pages' layout yet: the switch starts on.
        #expect(model.editor?.label?.hasSavedPosition == false)
        #expect(model.editor?.remembers == true)
        #expect(model.finish() == created._case.id)
    }

    @Test func editingALabelThatExists() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_get", with: try .fixture("returns_label_get.ok"))
        transport.answer("returns_case_get", with: try .fixture("returns_case_get.ok"))
        let label = try LabelEditorFixtures.label("returns_label_get.ok")
        let model = try flow(transport, start: .label(id: label.id))
        await model.begin()
        #expect(model.step == .editing)
        #expect(model.editor?.phase == .ready)
        #expect(model.caseID == label.caseId)
        #expect(transport.sent("returns_case_import").isEmpty)
    }

    // MARK: Preview and print

    func atPreview(printer: LabelEditorTestPrinter?) async throws -> (LabelImportFlowModel, LabelEditorReplayTransport) {
        let transport = try importing()
        transport.answer("returns_template_create", with: try .fixture("returns_template_create.created", status: .created))
        transport.answer("returns_label_get", with: try .fixture("returns_label_get.ok"))
        transport.answer("returns_label_preview", with: try .png("returns_label_preview.ok"))
        let model = try flow(transport, printer: printer)
        await model.begin()
        await model.next()
        return (model, transport)
    }

    @Test func nextShowsExactlyWhatPrints() async throws {
        let printer = LabelEditorTestPrinter(status: "The printer’s computer is off.")
        let (model, transport) = try await atPreview(printer: printer)
        #expect(model.step == .preview)
        let png = try LabelEditorFixtures.data("returns_label_preview.ok", ext: "png")
        #expect(model.preview == .ready(png))
        #expect(model.offersPrint)
        #expect(model.statusLine == "The printer’s computer is off.")
        #expect(transport.sent("returns_label_preview").count == 1)
        model.changeFrame()
        #expect(model.step == .editing)
    }

    @Test func printSent() async throws {
        let printer = LabelEditorTestPrinter(outcomes: [.sent(message: "Sent to the printer.")])
        let (model, _) = try await atPreview(printer: printer)
        await model.printLabel()
        #expect(model.printing == .sent("Sent to the printer."))
        let created = try LabelEditorFixtures.detail("returns_case_import.created")
        #expect(printer.printed == [created._case.id])
        #expect(model.finish() == created._case.id)
    }

    @Test func printAskAgain() async throws {
        let printer = LabelEditorTestPrinter(
            outcomes: [.askAgain(question: "Print again?", detail: "This label was printed 2 minutes ago.")],
            againOutcomes: [.sent(message: "Sent again.")]
        )
        let (model, _) = try await atPreview(printer: printer)
        await model.printLabel()
        #expect(model.printing == .asking(question: "Print again?", detail: "This label was printed 2 minutes ago."))
        model.dontPrint()
        #expect(model.printing == .idle)
        await model.printLabel()
        await model.printLabelAgain()
        #expect(model.printing == .sent("Sent again."))
        #expect(printer.printed.count == 2)
        #expect(printer.printedAgain.count == 1)
    }

    @Test func printerOffAsksFirst() async throws {
        let off = LabelPrintOutcome.printerOff(question: "Print anyway?", detail: "The printer is off.")
        let printer = LabelEditorTestPrinter(outcomes: [off, off, .sent(message: "Sent.")])
        let (model, _) = try await atPreview(printer: printer)
        #expect(model.statusLine == nil)
        await model.printLabel()
        #expect(model.printing == .askingOff(question: "Print anyway?", detail: "The printer is off."))
        #expect(model.statusLine == "The printer is off.")
        // No: nothing was printed, and Print stays.
        model.dontPrint()
        #expect(model.printing == .idle)
        await model.printLabelAnyway()
        #expect(printer.printedAnyway.isEmpty)
        // Yes: sent anyway, not as a "print again".
        await model.printLabel()
        await model.printLabelAnyway()
        #expect(model.printing == .sent("Sent."))
        #expect(printer.printed.count == 2)
        #expect(printer.printedAnyway.count == 1)
        #expect(printer.printedAgain.isEmpty)
    }

    @Test func printerStateIsReadAgain() async throws {
        let printer = LabelEditorTestPrinter(status: "The printer is off.")
        let (model, _) = try await atPreview(printer: printer)
        #expect(model.statusLine == "The printer is off.")
        printer.status = nil
        await model.refreshPrinterState()
        #expect(model.statusLine == nil)
    }

    @Test func printFailedKeepsPrint() async throws {
        let printer = LabelEditorTestPrinter(outcomes: [.failed(message: "No printer is set up."), .sent(message: "Sent.")])
        let (model, _) = try await atPreview(printer: printer)
        await model.printLabel()
        #expect(model.printing == .failed("No printer is set up."))
        #expect(model.offersPrint)
        await model.printLabel()
        #expect(model.printing == .sent("Sent."))
        // "Print again?" was never asked: answering it does nothing.
        await model.printLabelAgain()
        #expect(printer.printedAgain.isEmpty)
    }

    @Test func noPrinterNoPrint() async throws {
        let (model, _) = try await atPreview(printer: nil)
        #expect(model.step == .preview)
        #expect(!model.offersPrint)
        await model.printLabel()
        #expect(model.printing == .idle)
    }

    @Test func noPrintActionNoPrint() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_get", with: try .fixture("returns_label_get.ok"))
        let label = try LabelEditorFixtures.label("returns_label_get.ok")
        // A viewer's return: the server lists no actions.
        var detail = try LabelEditorFixtures.detail("returns_case_get.ok")
        detail._case.actions = []
        let printer = LabelEditorTestPrinter()
        let context = LabelEditorFixtures.context(transport, me: try LabelEditorFixtures.me(), defaults: LabelEditorFixtures.defaults())
        let model = LabelImportFlowModel(start: .label(id: label.id), context: context, printer: printer)
        transport.answer("returns_case_get", with: LabelEditorAnswer(status: .ok, contentType: "application/json", body: try ThuisJSON.encoder.encode(detail), etag: nil))
        await model.begin()
        #expect(model.caseInfo?.actions == [])
        #expect(!model.offersPrint)
    }
}
