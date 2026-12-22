import AppCore
import FeatureReturns
import InventoryStrings
import LabelEditor
import LabelEditorUI
import SwiftUI
import ThuisAPI

/// What a case screen presents over itself.
enum ReturnsCaseSheet: String, Identifiable {
    case edit, editLabel, addLabel
    var id: String { rawValue }
}

/// A sheet over a case with the copy of the case it opened on (returns.md, "Notices"). The
/// sheet's form, its prefilled amount and the `If-Match` it sends come from that copy, never from
/// a newer one an event brings while it is open: a change made meanwhile on another phone is then
/// a 412 ("This changed on another device. Here is the latest."), not overwritten.
struct ReturnsOpenSheet: Identifiable {
    let kind: ReturnsCaseSheet
    let opened: ReturnsCase
    var id: String { kind.id }
}

/// One return (returns.md, "Case"): its label with Print, the refund and the note. "More" edits
/// the note and the amount, or deletes the return.
struct ReturnsCaseScreen: View {
    let feature: ReturnsFeature
    let caseID: String
    @Environment(\.dismiss) private var dismiss
    @State private var sheet: ReturnsOpenSheet?
    @State private var notice: (text: String, warning: Bool)?
    @State private var markingRefund = false
    @State private var confirmsDelete = false
    // Print
    @State private var printerLine: String?
    @State private var printMessage: (text: String, failed: Bool)?
    @State private var askOff: (question: String, detail: String)?
    @State private var askAgain: (question: String, detail: String)?
    @State private var printing = false

    private var store: ReturnsStore { feature.store }

    var body: some View {
        let view = store.details[caseID]
        let format = ReturnsFormat()
        ScreenFrame(.detail) {
            if let view {
                content(view, format: format)
            } else if store.gone.contains(caseID) {
                List {
                    EmptyStateView(title: L10n.Returns.Detail.gone, message: "", identifier: "returns-case-gone")
                }
                .accessibilityIdentifier("screen-returns-case")
            } else if let failure = store.detailStates[caseID]?.failure {
                List {
                    EmptyStateView(
                        title: L10n.Returns.Detail.loadFailed,
                        message: failure.text(feature.dependencies.problemTexts),
                        primary: StateAction(label: L10n.Common.tryAgain, identifier: "error-retry") { Task { await store.loadCase(caseID) } },
                        identifier: "returns-case-failed"
                    )
                }
                .accessibilityIdentifier("screen-returns-case")
            } else {
                List {
                    ProgressView().frame(maxWidth: .infinity).listRowBackground(Color.clear)
                }
                .accessibilityIdentifier("screen-returns-case")
            }
        }
        .navigationTitle(view.map { ReturnsFormat.name(of: $0.value) } ?? "")
        .toolbar {
            if let c = view?.value, c.actions.contains(.edit) {
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        Button {
                            open(.edit, c)
                        } label: {
                            Label(L10n.Returns.Detail.edit, systemImage: "pencil")
                        }
                        .accessibilityIdentifier("returns-edit")
                        Button(role: .destructive) {
                            confirmsDelete = true
                        } label: {
                            Label(L10n.Returns.Detail.delete, systemImage: "trash")
                        }
                        .accessibilityIdentifier("returns-delete")
                    } label: {
                        Label(L10n.Returns.Detail.more, systemImage: "ellipsis.circle")
                    }
                    .accessibilityIdentifier("returns-case-more")
                }
            }
        }
        .task(id: caseID) {
            store.caseScreen(caseID, visible: true)
            await store.loadCase(caseID)
        }
        .task(id: view?.value.actions.contains(.print) == true) {
            guard view?.value.actions.contains(.print) == true else { return }
            // Again and again while the screen is open: a printer goes off, and comes back.
            repeat {
                printerLine = await feature.printer.statusLine()
            } while (try? await Task.sleep(for: LabelPrinterCheck.interval)) != nil
        }
        .onDisappear { store.caseScreen(caseID, visible: false) }
        .sheet(item: $sheet) { sheet in
            sheetView(sheet.kind, sheet.opened)
        }
        .confirmationDialog(L10n.Returns.Detail.deleteTitle, isPresented: $confirmsDelete, titleVisibility: .visible) {
            Button(L10n.Returns.Detail.delete, role: .destructive) { Task { await delete() } }
                .accessibilityIdentifier("returns-case-delete-confirm")
        } message: {
            Text(L10n.Returns.Detail.deleteText)
        }
        .alert(askOff?.question ?? "", isPresented: Binding(get: { askOff != nil }, set: { if !$0 { askOff = nil } }), presenting: askOff) { _ in
            Button(L10n.Returns.Print.printAnyway) { Task { await print(.anyway) } }
                .accessibilityIdentifier("returns-print-anyway")
            Button(L10n.Common.cancel, role: .cancel) {}
        } message: { question in
            Text(question.detail)
        }
        .alert(askAgain?.question ?? "", isPresented: Binding(get: { askAgain != nil }, set: { if !$0 { askAgain = nil } }), presenting: askAgain) { question in
            Button(question.question == L10n.Returns.Print.againPrintedTitle ? L10n.Returns.Print.printAgain : L10n.Returns.Print.sendAgain) {
                Task { await print(.again) }
            }
            .accessibilityIdentifier("returns-print-again-confirm")
            Button(L10n.Common.cancel, role: .cancel) {}
        } message: { question in
            Text(question.detail)
        }
        #if DEBUG
        .task(id: view != nil) {
            guard view != nil else { return }
            if let c = view?.value, let kind = ReturnsDevLaunch.caseSheet() { open(kind, c) }
            if let (question, detail) = ReturnsDevLaunch.askAgain() { askAgain = (question, detail) }
        }
        #endif
    }

    // MARK: Content

    @ViewBuilder
    private func content(_ view: ReturnsCaseView, format: ReturnsFormat) -> some View {
        let c = view.value
        List {
            header(c, format: format)
            labelSection(view, format: format)
            refundSection(c, format: format)
            noteSection(c)
        }
        .accessibilityIdentifier("screen-returns-case")
        .refreshable { await store.refreshCase(caseID) }
        // Pinned above the list: the answer to an action is seen wherever the list is scrolled.
        .pinnedNotice {
            if let notice {
                BannerView(tone: notice.warning ? .warning : .info, message: notice.text, onDismiss: { self.notice = nil }, identifier: "returns-case-notice")
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
            }
        }
    }

    /// "<title> · <space>" when the note names the return, else the space; and the copy's age
    /// when it could not be loaded again.
    @ViewBuilder
    private func header(_ c: ReturnsCase, format: ReturnsFormat) -> some View {
        let parts = [ReturnsFormat.noteIsName(c) ? c.title : nil, spaceName(c.spaceId)].compactMap { $0 }
        let updatedAt = store.detailStates[caseID]?.failure != nil ? store.details[caseID]?.fetchedAt : nil
        if !parts.isEmpty || updatedAt != nil {
            Section {
                VStack(alignment: .leading, spacing: 4) {
                    if !parts.isEmpty {
                        Text(parts.joined(separator: " · "))
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    if let updatedAt {
                        Text(L10n.Returns.List.lastUpdated(when: format.ago(updatedAt)))
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .accessibilityIdentifier("returns-case-last-updated")
                    }
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("returns-case-header")
            }
        }
    }

    @ViewBuilder
    private func labelSection(_ view: ReturnsCaseView, format: ReturnsFormat) -> some View {
        let c = view.value
        let mayEdit = c.actions.contains(.edit)
        Section(L10n.Returns.Label.title) {
            if let label = view.label {
                ReturnsLabelPreview(feature: feature, labelID: label.id, version: label.version)
                    .listRowInsets(EdgeInsets(top: 12, leading: 16, bottom: 12, trailing: 16))
                if c.actions.contains(.print) {
                    VStack(alignment: .leading, spacing: 8) {
                        LoadingButton(
                            label: c.printedAt == nil ? L10n.Returns.Print.print : L10n.Returns.Print.printAgain,
                            glyph: nil,
                            variant: .primary,
                            isLoading: printing,
                            fullWidth: true,
                            identifier: "returns-print"
                        ) { Task { await print(.tap) } }
                        if let printerLine {
                            Label(printerLine, systemImage: "exclamationmark.triangle")
                                .font(.footnote)
                                .foregroundStyle(ReturnsColor.warning)
                                .accessibilityIdentifier("returns-printer-state")
                        }
                        if let printMessage {
                            Label(printMessage.text, systemImage: printMessage.failed ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
                                .font(.subheadline)
                                .foregroundStyle(printMessage.failed ? DesignColor.signal : ReturnsColor.good)
                                .accessibilityIdentifier("returns-print-message")
                        }
                    }
                }
                if let last = c.lastPrint, c.lastPrintCurrent {
                    LabeledContent(L10n.Returns.Print.lastPrint) {
                        VStack(alignment: .trailing, spacing: 2) {
                            Text(format.printState(last.status))
                            Text(format.ago(last.updatedAt))
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .accessibilityIdentifier("returns-last-print")
                }
                if mayEdit {
                    Button {
                        open(.editLabel, c)
                    } label: {
                        Label(L10n.Returns.Label.edit, systemImage: "crop")
                    }
                    .accessibilityIdentifier("returns-label-edit")
                    Button {
                        open(.addLabel, c)
                    } label: {
                        Label(L10n.Returns.Label.addNew, systemImage: "doc.badge.plus")
                    }
                    .accessibilityIdentifier("returns-label-add")
                }
            } else {
                VStack(alignment: .leading, spacing: 4) {
                    Text(L10n.Returns.Label.none)
                        .font(.body.weight(.semibold))
                    Text(L10n.Returns.Label.noneHint)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .accessibilityElement(children: .combine)
                if mayEdit {
                    Button {
                        open(.addLabel, c)
                    } label: {
                        Label(L10n.Returns.Label.addNew, systemImage: "doc.badge.plus")
                    }
                    .accessibilityIdentifier("returns-label-add")
                }
            }
        }
    }

    /// The amount, and the refund's mark: "Mark refund as received", or the day it came with Undo.
    @ViewBuilder
    private func refundSection(_ c: ReturnsCase, format: ReturnsFormat) -> some View {
        let mayEdit = c.actions.contains(.edit)
        Section {
            LabeledContent(L10n.Returns.Refund.amount, value: c.expectedAmountCents.map { format.money($0, currency: c.currency) } ?? L10n.Returns.Refund.noAmount)
                .accessibilityIdentifier("returns-refund-amount")
            if let received = c.refundReceivedOn {
                let day = ReturnsDay(received).map { format.fullDay($0) } ?? received
                // The tick says nothing the words don't ("Selected", VoiceOver would read).
                Label {
                    Text(L10n.Returns.Refund.receivedOn(day: day))
                } icon: {
                    Image(systemName: "checkmark.circle.fill")
                        .accessibilityHidden(true)
                }
                .foregroundStyle(ReturnsColor.good)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("returns-refund-received")
                if mayEdit {
                    LoadingButton(
                        label: L10n.Returns.Refund.undo,
                        variant: .secondary,
                        isLoading: markingRefund,
                        accessibilityLabel: L10n.Returns.Refund.undoA11y,
                        identifier: "returns-refund-undo"
                    ) { Task { await setRefundReceived(c, false) } }
                }
            } else if mayEdit {
                LoadingButton(
                    label: L10n.Returns.Refund.markReceived,
                    glyph: .check,
                    variant: .secondary,
                    isLoading: markingRefund,
                    identifier: "returns-refund-mark"
                ) { Task { await setRefundReceived(c, true) } }
            }
        } header: {
            // On the header, not the section: a section's identifier would replace its rows'.
            Text(L10n.Returns.Refund.title)
                .accessibilityIdentifier("returns-refund")
        }
    }

    /// The whole note, selectable; "Add a note" for someone who may edit, else "No note yet."
    @ViewBuilder
    private func noteSection(_ c: ReturnsCase) -> some View {
        Section {
            if let notes = c.notes, !notes.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(notes)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            } else if c.actions.contains(.edit) {
                Button {
                    open(.edit, c)
                } label: {
                    Label(L10n.Returns.Note.add, systemImage: "square.and.pencil")
                }
                .accessibilityIdentifier("returns-note-add")
            } else {
                Text(L10n.Returns.Note.none)
                    .foregroundStyle(.secondary)
            }
        } header: {
            Text(L10n.Returns.Note.title)
                .accessibilityIdentifier("returns-note")
        }
    }

    // MARK: Sheets

    @ViewBuilder
    private func sheetView(_ sheet: ReturnsCaseSheet, _ c: ReturnsCase) -> some View {
        switch sheet {
        case .edit:
            ReturnsEditScreen(feature: feature, value: c) { outcome in
                self.sheet = nil
                show(outcome)
            }
        case .editLabel:
            if let labelID = c.labelId {
                NavigationStack {
                    LabelCropEditor(labelID: labelID, context: LabelEditorContext(dependencies: feature.dependencies), printer: feature.printer) { _ in
                        self.sheet = nil
                        store.changed(caseIDs: [caseID])
                    }
                }
            }
        case .addLabel:
            ReturnsImportHost(feature: feature, start: .choose, target: .newLabel(caseID: c.id)) {
                self.sheet = nil
                store.changed(caseIDs: [caseID])
            }
        }
    }

    // MARK: Doing things

    /// Opens a sheet on `c`, the copy of the case the person sees now.
    private func open(_ kind: ReturnsCaseSheet, _ c: ReturnsCase) {
        sheet = ReturnsOpenSheet(kind: kind, opened: c)
    }

    /// Print itself, or a yes to one of its questions.
    private enum PrintRequest {
        case tap, anyway, again
    }

    private func print(_ request: PrintRequest) async {
        printing = true
        defer { printing = false }
        printMessage = nil
        let outcome = switch request {
        case .tap: await feature.printer.print(caseID: caseID)
        case .anyway: await feature.printer.printAnyway(caseID: caseID)
        case .again: await feature.printer.printAgain(caseID: caseID)
        }
        switch outcome {
        case .sent(let message): printMessage = (message, false)
        case .printerOff(let question, let detail):
            printerLine = detail
            askOff = (question, detail)
        case .askAgain(let question, let detail): askAgain = (question, detail)
        case .failed(let message): printMessage = (message, true)
        }
    }

    private func setRefundReceived(_ c: ReturnsCase, _ received: Bool) async {
        guard !markingRefund else { return }
        markingRefund = true
        defer { markingRefund = false }
        show(await feature.actions.setRefundReceived(c, received))
    }

    private func show(_ outcome: ReturnsActionOutcome) {
        switch outcome {
        case .done(let message):
            notice = message.isEmpty ? nil : (message, false)
        case .refused(let message), .changed(let message), .gone(let message), .invalid(_, let message):
            notice = (message, true)
        }
    }

    private func delete() async {
        guard let c = store.value(caseID) else { return }
        let outcome = await feature.actions.delete(c)
        if outcome.succeeded {
            feature.navigation.lastDeleted = c
            dismiss()
        } else {
            show(outcome)
        }
    }

    private func spaceName(_ spaceID: String) -> String? {
        guard let me = feature.dependencies.account.me, me.spaces.count > 1 else { return nil }
        return me.spaces.first { $0.id == spaceID }?.name
    }
}

/// The label exactly as it prints: the server's 1-bit 812 × 1218 preview.
struct ReturnsLabelPreview: View {
    let feature: ReturnsFeature
    let labelID: String
    let version: Int32
    @State private var image: UIImage?
    @State private var failed = false

    var body: some View {
        ZStack {
            Rectangle()
                .fill(Color.white)
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .interpolation(.none)
                    .aspectRatio(contentMode: .fit)
            } else if failed {
                Text(L10n.Returns.Label.previewFailed)
                    .font(.footnote)
                    .foregroundStyle(Color.black.opacity(0.6))
                    .padding()
            } else {
                ProgressView().tint(.black)
            }
        }
        .aspectRatio(812.0 / 1218.0, contentMode: .fit)
        .frame(maxWidth: 200, maxHeight: 300)
        .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(Color(.separator)))
        .frame(maxWidth: .infinity)
        .accessibilityElement()
        .accessibilityLabel(failed ? L10n.Returns.Label.previewFailed : L10n.Returns.Label.previewA11y)
        .accessibilityAddTraits(.isImage)
        .accessibilityIdentifier("returns-label-preview")
        .task(id: "\(labelID)-\(version)") {
            failed = false
            do {
                let data = try await LabelEditorAPI(client: feature.dependencies.client).labelPreview(labelID: labelID)
                image = UIImage(data: data)
                failed = image == nil
            } catch {
                failed = image == nil
            }
        }
    }
}
