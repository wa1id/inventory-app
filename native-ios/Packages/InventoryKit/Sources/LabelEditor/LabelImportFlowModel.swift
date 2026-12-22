import AppCore
import Foundation
import InventoryStrings
import Observation
import ThuisAPI

/// The import flow (label-editor.md, "Import" and "Print step"): a file in; the space; the upload;
/// the editor; the 1-bit preview; Print through ``LabelPrinting``; Done, reporting the return. The
/// same flow edits an existing label (`.label(id)`: "Edit label" on the case screen).
@MainActor
@Observable
public final class LabelImportFlowModel {
    /// What the flow starts from.
    public enum Start: Sendable, Hashable {
        /// A file: Files, "Open in Thuis" (`isInboxCopy`), a drop.
        case file(URL, isInboxCopy: Bool)
        /// Bytes with a name: Photos, the camera, Paste, the share extension.
        case data(Data, fileName: String)
        /// A label that exists: the editor alone.
        case label(id: String)
    }

    /// Where the file goes.
    public enum Target: Sendable, Hashable {
        /// A new return, titled by the server from the label unless `title` is given.
        case newCase(title: String?)
        /// A new label for this return.
        case newLabel(caseID: String)
    }

    public enum Step: Equatable {
        /// Reading the file (a photo may be made into a JPEG).
        case preparing
        /// Several spaces are possible: ask (personal first).
        case choosingSpace([Components.Schemas.MeSpace])
        /// The person may add returns nowhere.
        case noSpace
        case uploading
        /// The upload or the file failed; `isFileProblem` offers "Choose another file", the rest
        /// "Try again".
        case failed(text: String, isFileProblem: Bool)
        case editing
        /// "This is exactly what prints." and the print step.
        case preview
    }

    public enum PreviewState: Equatable {
        case loading
        case ready(Data)
        case failed(String)
    }

    public enum PrintState: Equatable {
        case idle
        case sending
        /// The printer's words; Done closes.
        case sent(String)
        /// "Print anyway?": the printer or its computer is off; nothing was sent.
        case askingOff(question: String, detail: String)
        /// "Print again?": yes prints with a new request.
        case asking(question: String, detail: String)
        /// The printer's words; Print stays.
        case failed(String)
    }

    public private(set) var step: Step = .preparing
    /// The editor, once there is a label.
    public private(set) var editor: LabelEditorModel?
    /// "This file was uploaded before. This is its return."
    public private(set) var notice: String?
    public private(set) var preview: PreviewState = .loading
    public private(set) var printing: PrintState = .idle
    /// The printer's state under Print ("The printer's computer is off..."), nil when ready.
    public private(set) var statusLine: String?

    public let start: Start
    public let target: Target
    @ObservationIgnored public let printer: (any LabelPrinting)?
    @ObservationIgnored let context: LabelEditorContext
    @ObservationIgnored let inbox: LabelInbox
    @ObservationIgnored private var upload: LabelUpload?
    /// ``begin()`` runs once (a view's task and a host may both call it).
    @ObservationIgnored private var started = false
    @ObservationIgnored private var spaceID: String?
    /// The return once the server has one (created, found again, or the label's).
    @ObservationIgnored public private(set) var caseID: String?

    public init(start: Start, target: Target = .newCase(title: nil), context: LabelEditorContext, printer: (any LabelPrinting)?, inbox: LabelInbox = LabelInbox()) {
        self.start = start
        self.target = target
        self.context = context
        self.printer = printer
        self.inbox = inbox
        if case .newLabel(let caseID) = target { self.caseID = caseID }
    }

    /// The return the label belongs to, as the editor knows it.
    public var caseInfo: LabelCaseInfo? { editor?.caseInfo }

    /// Print is offered: a printer was given and the server lists `print` for the return.
    public var offersPrint: Bool { printer != nil && caseInfo?.mayPrint == true }

    // MARK: Start

    /// Reads the file, then uploads it to the space `NewThingSpace` gives (or asks).
    public func begin() async {
        guard step == .preparing, !started else { return }
        started = true
        switch start {
        case .label(let id):
            let editor = LabelEditorModel(labelID: id, api: context.api, texts: context.texts, previews: context.previews)
            self.editor = editor
            step = .editing
            await editor.load()
            caseID = editor.caseInfo?.id ?? caseID
            return
        case .file, .data:
            break
        }
        let prepared = await Self.prepare(start)
        switch prepared {
        case .failure(let refusal):
            deleteInboxCopy()
            step = .failed(text: LabelEditorProblems.text(for: refusal, in: context.texts), isFileProblem: true)
            return
        case .success(let upload):
            self.upload = upload
        }
        switch target {
        case .newLabel:
            await send()
        case .newCase:
            await chooseSpace()
        }
    }

    /// Reading and converting happen off the main actor (a large photo takes a moment).
    nonisolated static func prepare(_ start: Start) async -> Result<LabelUpload, LabelUploadRefusal> {
        await Task.detached(priority: .userInitiated) { () -> Result<LabelUpload, LabelUploadRefusal> in
            do throws(LabelUploadRefusal) {
                switch start {
                case .file(let url, _): return .success(try LabelUploadPreparation.prepare(fileAt: url))
                case .data(let data, let name): return .success(try LabelUploadPreparation.prepare(data: data, fileName: name))
                case .label: return .failure(.unsupported)
                }
            } catch {
                return .failure(error)
            }
        }.value
    }

    private func chooseSpace() async {
        let account = context.account
        if account.me == nil { await account.refreshMe() }
        guard let me = account.me else {
            step = .failed(text: LabelEditorProblems.offlineText, isFileProblem: false)
            return
        }
        let remembered = context.spaces.remembered(userID: account.userID)
        switch NewThingSpace.resolve(permission: "returns.write", me: me, selection: account.selection, remembered: remembered) {
        case .space(let id):
            spaceID = id
            await send()
        case .ask(let ids):
            step = .choosingSpace(ids.compactMap { id in me.spaces.first { $0.id == id } })
        case .none:
            deleteInboxCopy()
            step = .noSpace
        }
    }

    /// The person chose a space: remembered for next time, then the upload.
    public func choose(spaceID: String) async {
        guard case .choosingSpace = step else { return }
        context.spaces.remember(spaceID, userID: context.account.userID)
        self.spaceID = spaceID
        await send()
    }

    /// Try again after a failure that was not the file's.
    public func retry() async {
        guard case .failed(_, false) = step else { return }
        if upload == nil {
            step = .preparing
            started = false
            await begin()
        } else if case .newCase = target, spaceID == nil {
            await chooseSpace()
        } else {
            await send()
        }
    }

    private func send() async {
        guard let upload else { return }
        step = .uploading
        do throws(LabelEditorFailure) {
            switch target {
            case .newCase(let title):
                guard let spaceID else { throw LabelEditorFailure.problem(ThuisProblem(status: 500, code: .internal)) }
                let result = try await context.api.importCase(upload, spaceID: spaceID, title: title)
                caseID = result.caseInfo.id
                notice = result.alreadyImported ? L10n.LabelEditor.Upload.alreadyImported : nil
                guard let label = result.label else {
                    // A return without a label (never for an import): nothing to frame.
                    step = .failed(text: context.texts.text(for: ThuisProblem(status: 500, code: .internal)), isFileProblem: false)
                    return
                }
                openEditor(label: label, caseInfo: result.caseInfo)
            case .newLabel(let caseID):
                let label = try await context.api.createLabel(upload, caseID: caseID)
                openEditor(label: label, caseInfo: nil)
                await editor?.load()
            }
            deleteInboxCopy()
            self.upload = nil
        } catch {
            if case .problem(let problem) = error, problem.code == .forbidden { await context.account.refreshMe() }
            let isFileProblem = error.reason.map(LabelEditorReasons.fileProblems.contains) ?? false
            if isFileProblem { deleteInboxCopy() }
            step = .failed(text: error.text(context.texts), isFileProblem: isFileProblem)
        }
    }

    private func openEditor(label: Components.Schemas.ReturnsLabel, caseInfo: LabelCaseInfo?) {
        let editor = LabelEditorModel(labelID: label.id, api: context.api, texts: context.texts, previews: context.previews, label: label, caseInfo: caseInfo)
        self.editor = editor
        step = .editing
    }

    // MARK: Next, preview, print

    /// Next in the editor: saves, then shows the preview and the printer's state.
    public func next() async {
        guard step == .editing, let editor, await editor.save() else { return }
        step = .preview
        printing = .idle
        await loadPreview()
    }

    /// Back from the preview to the editor ("Change the frame").
    public func changeFrame() {
        guard step == .preview else { return }
        step = .editing
    }

    /// The 1-bit preview of the saved frame (and the printer's state when Print is offered).
    public func loadPreview() async {
        guard let editor else { return }
        preview = .loading
        do throws(LabelEditorFailure) {
            preview = .ready(try await context.api.labelPreview(labelID: editor.labelID))
        } catch {
            preview = .failed(error.text(context.texts))
        }
        await refreshPrinterState()
    }

    /// The printer's state again (the preview step asks every ``LabelPrinterCheck/interval``).
    public func refreshPrinterState() async {
        guard offersPrint, let printer else { return }
        statusLine = await printer.statusLine()
    }

    /// Print: the printer's outcome as it words it.
    public func printLabel() async {
        guard offersPrint, let printer, let caseID = caseInfo?.id, printing != .sending else { return }
        printing = .sending
        show(await printer.print(caseID: caseID))
    }

    /// "Print anyway?" answered yes.
    public func printLabelAnyway() async {
        guard let printer, let caseID = caseInfo?.id, case .askingOff = printing else { return }
        printing = .sending
        show(await printer.printAnyway(caseID: caseID))
    }

    /// "Print again?" answered yes.
    public func printLabelAgain() async {
        guard let printer, let caseID = caseInfo?.id, case .asking = printing else { return }
        printing = .sending
        show(await printer.printAgain(caseID: caseID))
    }

    /// "Print anyway?" or "Print again?" answered no.
    public func dontPrint() {
        switch printing {
        case .askingOff, .asking: printing = .idle
        case .idle, .sending, .sent, .failed: break
        }
    }

    private func show(_ outcome: LabelPrintOutcome) {
        switch outcome {
        case .sent(let message): printing = .sent(message)
        case .printerOff(let question, let detail):
            printing = .askingOff(question: question, detail: detail)
            statusLine = detail
        case .askAgain(let question, let detail): printing = .asking(question: question, detail: detail)
        case .failed(let message): printing = .failed(message)
        }
    }

    // MARK: Leaving

    /// Done or Cancel: the Inbox copy goes; the return, when there is one, is reported.
    public func finish() -> String? {
        deleteInboxCopy()
        return caseID
    }

    private func deleteInboxCopy() {
        if case .file(let url, true) = start { inbox.delete(url) }
    }
}
