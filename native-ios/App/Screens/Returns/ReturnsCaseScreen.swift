import AppCore
import FeatureReturns
import InventoryStrings
import LabelEditor
import LabelEditorUI
import QuickLook
import SwiftUI
import ThuisAPI

/// What a case screen presents over itself.
enum ReturnsCaseSheet: String, Identifiable {
    case dropOff, refund, dispute, cancel, edit, editLabel, addLabel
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

/// One return (returns.md, "Case"): everything in it, its label with Print, the actions exactly
/// as `ReturnsCase.actions` lists them, the money, the receipt and what happened.
struct ReturnsCaseScreen: View {
    let feature: ReturnsFeature
    let caseID: String
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var sheet: ReturnsOpenSheet?
    @State private var notice: (text: String, warning: Bool)?
    @State private var busy: String?
    @State private var confirmsDelete = false
    @State private var confirmsRemoveReceipt = false
    @State private var receiptURL: URL?
    @State private var receiptUpload = false
    // Print
    @State private var printerLine: String?
    @State private var printMessage: (text: String, failed: Bool)?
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
        .navigationTitle(view?.value.title ?? "")
        .toolbar {
            if let c = view?.value, !c.actions.isEmpty {
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        Button {
                            open(.edit, c)
                        } label: {
                            Label(L10n.Returns.Detail.edit, systemImage: "pencil")
                        }
                        .accessibilityIdentifier("returns-case-edit")
                        Button(role: .destructive) {
                            confirmsDelete = true
                        } label: {
                            Label(L10n.Returns.Detail.delete, systemImage: "trash")
                        }
                        .accessibilityIdentifier("returns-case-delete")
                    } label: {
                        Label(L10n.Returns.Detail.more, systemImage: "ellipsis")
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
            printerLine = await feature.printer.statusLine()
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
        .confirmationDialog(L10n.Returns.Receipt.removeTitle, isPresented: $confirmsRemoveReceipt, titleVisibility: .visible) {
            Button(L10n.Returns.Receipt.remove, role: .destructive) { Task { await removeReceipt() } }
        } message: {
            Text(L10n.Returns.Receipt.removeText)
        }
        .alert(askAgain?.question ?? "", isPresented: Binding(get: { askAgain != nil }, set: { if !$0 { askAgain = nil } }), presenting: askAgain) { question in
            Button(question.question == L10n.Returns.Print.againPrintedTitle ? L10n.Returns.Print.printAgain : L10n.Returns.Print.sendAgain) {
                Task { await print(again: true) }
            }
            .accessibilityIdentifier("returns-print-again-confirm")
            Button(L10n.Common.cancel, role: .cancel) {}
        } message: { question in
            Text(question.detail)
        }
        .quickLookPreview($receiptURL)
        .sheet(isPresented: $receiptUpload) {
            if let c = store.value(caseID) {
                ReturnsReceiptSheet(feature: feature, value: c) { outcome in
                    receiptUpload = false
                    show(outcome)
                }
            }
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
            actionsSection(c)
            moneySection(c, format: format)
            detailsSection(c, format: format)
            receiptSection(c)
            timelineSection(view, format: format)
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

    private func header(_ c: ReturnsCase, format: ReturnsFormat) -> some View {
        Section {
            VStack(alignment: .leading, spacing: 6) {
                Text(c.shop?.name ?? L10n.Returns.List.noShop)
                    .font(.headline)
                Text(format.status(c.status))
                    .font(.subheadline.weight(.semibold))
                if let due = format.due(c) {
                    Text(due.text)
                        .font(.subheadline)
                        .foregroundStyle(ReturnsRow.color(due.tone))
                }
                Text(L10n.Returns.Detail.handledBy(name: c.owner.displayName))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                if let space = spaceName(c.spaceId) {
                    Text(space)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                if let at = store.details[caseID]?.fetchedAt, store.detailStates[caseID]?.failure != nil {
                    Text(L10n.Returns.List.lastUpdated(when: format.ago(at)))
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .accessibilityIdentifier("returns-case-last-updated")
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("returns-case-header")
        }
    }

    @ViewBuilder
    private func labelSection(_ view: ReturnsCaseView, format: ReturnsFormat) -> some View {
        let c = view.value
        let mayWrite = !c.actions.isEmpty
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
                        ) { Task { await print(again: false) } }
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
                } else if c.status == .refunded || c.status == .cancelled {
                    Text(L10n.Returns.Print.closed)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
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
                if mayWrite {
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
                if mayWrite {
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

    @ViewBuilder
    private func actionsSection(_ c: ReturnsCase) -> some View {
        let actions = c.actions.filter { $0 != .print }
        Section(L10n.Returns.Actions.title) {
            if actions.isEmpty {
                Text(L10n.Returns.Actions.nothing)
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("returns-actions-none")
            }
            ForEach(actions, id: \.self) { action in
                actionButton(action, c)
            }
        }
    }

    @ViewBuilder
    private func actionButton(_ action: Components.Schemas.ReturnsAction, _ c: ReturnsCase) -> some View {
        switch action {
        case .dropOff:
            Button { open(.dropOff, c) } label: { Label(L10n.Returns.Actions.dropOff, systemImage: "shippingbox") }
                .accessibilityIdentifier("returns-action-drop-off")
        case .refund:
            Button { open(.refund, c) } label: { Label(L10n.Returns.Actions.refund, systemImage: "eurosign.circle") }
                .accessibilityIdentifier("returns-action-refund")
        case .dispute:
            Button { open(.dispute, c) } label: { Label(L10n.Returns.Actions.dispute, systemImage: "exclamationmark.bubble") }
                .accessibilityIdentifier("returns-action-dispute")
        case .cancel:
            Button(role: .destructive) { open(.cancel, c) } label: { Label(L10n.Returns.Actions.cancel, systemImage: "xmark.circle") }
                .accessibilityIdentifier("returns-action-cancel")
        case .reopen:
            LoadingButton(label: L10n.Returns.Actions.reopen, glyph: .refresh, variant: .secondary, isLoading: busy == "reopen", identifier: "returns-action-reopen") {
                Task { await run("reopen") { await feature.actions.reopen(c) } }
            }
        case .print:
            EmptyView()
        }
    }

    @ViewBuilder
    private func moneySection(_ c: ReturnsCase, format: ReturnsFormat) -> some View {
        Section(L10n.Returns.Detail.money) {
            LabeledContent(L10n.Returns.Detail.expected, value: c.expectedAmountCents.map { format.money($0, currency: c.currency) } ?? L10n.Returns.List.amountUnknown)
            if c.refundedAmountCents > 0 {
                LabeledContent(L10n.Returns.Detail.received, value: format.money(c.refundedAmountCents, currency: c.currency))
            }
            if let waiting = c.waitingAmountCents, waiting > 0 {
                LabeledContent(L10n.Returns.Detail.stillWaiting, value: format.money(waiting, currency: c.currency))
            }
            if c.status != .refunded, c.status != .cancelled {
                if let due = ReturnsDay(c.refundDueOn) {
                    Text(L10n.Returns.Detail.refundDueLine(day: format.day(due), days: Int(c.refundDays)))
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                } else {
                    Text(L10n.Returns.Detail.refundDueAfterDropOff(days: Int(c.refundDays)))
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .accessibilityIdentifier("returns-money")
    }

    @ViewBuilder
    private func detailsSection(_ c: ReturnsCase, format: ReturnsFormat) -> some View {
        Section(L10n.Returns.Detail.details) {
            if let shop = c.shop {
                NavigationLink(value: ReturnsRoute.shops) {
                    LabeledContent(L10n.Returns.Fields.shop, value: shop.name)
                }
                .accessibilityHint(L10n.Returns.Shops.title)
                .accessibilityIdentifier("returns-case-shop")
            }
            if let order = c.orderRef { LabeledContent(L10n.Returns.Fields.order, value: order).textSelection(.enabled) }
            if let tracking = c.trackingNumber {
                LabeledContent(L10n.Returns.Fields.tracking, value: tracking).textSelection(.enabled)
                if let url = ReturnsFormat.trackingURL(carrier: c.carrier, number: tracking) {
                    Button {
                        openURL(url)
                    } label: {
                        Label(L10n.Returns.Detail.trackParcel, systemImage: "location")
                    }
                    .accessibilityIdentifier("returns-track")
                }
            }
            if c.carrier != nil { LabeledContent(L10n.Returns.Fields.carrier, value: format.carrier(c.carrier)) }
            if let day = ReturnsDay(c.requestedOn) { LabeledContent(L10n.Returns.Fields.requestedOn, value: format.longDay(day)) }
            if let day = ReturnsDay(c.dropOffBy) { LabeledContent(L10n.Returns.Fields.dropOffBy, value: format.longDay(day)) }
            if let day = ReturnsDay(c.droppedOffOn) { LabeledContent(L10n.Returns.Fields.droppedOffOn, value: format.longDay(day)) }
            if let day = ReturnsDay(c.refundedOn) { LabeledContent(L10n.Returns.Fields.refundedOn, value: format.longDay(day)) }
            if let notes = c.notes {
                VStack(alignment: .leading, spacing: 4) {
                    Text(L10n.Returns.Fields.notes).font(.subheadline).foregroundStyle(.secondary)
                    Text(notes)
                }
                .accessibilityElement(children: .combine)
            }
        }
    }

    @ViewBuilder
    private func receiptSection(_ c: ReturnsCase) -> some View {
        if c.receiptFileId != nil || c.droppedOffOn != nil {
            Section(L10n.Returns.Receipt.title) {
                if let fileID = c.receiptFileId {
                    LoadingButton(label: L10n.Returns.Receipt.open, glyph: nil, variant: .secondary, isLoading: busy == "receipt-open", identifier: "returns-receipt-open") {
                        Task { await openReceipt(fileID) }
                    }
                    if !c.actions.isEmpty {
                        Button(L10n.Returns.Receipt.remove, role: .destructive) { confirmsRemoveReceipt = true }
                            .accessibilityIdentifier("returns-receipt-remove")
                    }
                } else {
                    Text(L10n.Returns.Receipt.none).foregroundStyle(.secondary)
                    if !c.actions.isEmpty {
                        Button {
                            receiptUpload = true
                        } label: {
                            Label(L10n.Returns.Receipt.add, systemImage: "doc.badge.plus")
                        }
                        .accessibilityIdentifier("returns-receipt-add")
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func timelineSection(_ view: ReturnsCaseView, format: ReturnsFormat) -> some View {
        if !view.timeline.isEmpty {
            Section(L10n.Returns.Timeline.title) {
                ForEach(view.timeline.reversed(), id: \.id) { entry in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(format.timeline(entry))
                        if let note = entry.note {
                            Text(note)
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                        }
                        Text(verbatim: "\(format.actor(entry)) · \(format.ago(entry.occurredAt))")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
            .accessibilityIdentifier("returns-timeline")
        }
    }

    // MARK: Sheets

    @ViewBuilder
    private func sheetView(_ sheet: ReturnsCaseSheet, _ c: ReturnsCase) -> some View {
        let done: (ReturnsActionOutcome) -> Void = { outcome in
            self.sheet = nil
            show(outcome)
        }
        switch sheet {
        case .dropOff:
            ReturnsDropOffSheet(feature: feature, value: c, done: done)
        case .refund:
            ReturnsRefundSheet(feature: feature, value: c, done: done)
        case .dispute:
            ReturnsNoteSheet(feature: feature, value: c, kind: .dispute, done: done)
        case .cancel:
            ReturnsNoteSheet(feature: feature, value: c, kind: .cancel, done: done)
        case .edit:
            ReturnsEditScreen(feature: feature, value: c, done: done)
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

    func print(again: Bool) async {
        printing = true
        defer { printing = false }
        printMessage = nil
        let outcome = again ? await feature.printer.printAgain(caseID: caseID) : await feature.printer.print(caseID: caseID)
        switch outcome {
        case .sent(let message): printMessage = (message, false)
        case .askAgain(let question, let detail): askAgain = (question, detail)
        case .failed(let message): printMessage = (message, true)
        }
    }

    private func run(_ key: String, _ action: () async -> ReturnsActionOutcome) async {
        busy = key
        defer { busy = nil }
        show(await action())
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

    private func removeReceipt() async {
        guard let c = store.value(caseID) else { return }
        await run("receipt-remove") { await feature.actions.removeReceipt(c) }
    }

    private func openReceipt(_ fileID: String) async {
        busy = "receipt-open"
        defer { busy = nil }
        do {
            let data = try await store.api.fileContent(fileID: fileID)
            let ext = data.starts(with: Data("%PDF-".utf8)) ? "pdf" : (data.starts(with: [0x89, 0x50, 0x4E, 0x47]) ? "png" : "jpg")
            let folder = FileManager.default.temporaryDirectory.appending(path: "returns-receipt-\(fileID)", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let url = folder.appending(path: "\(L10n.Returns.Receipt.photoFileName).\(ext)")
            try data.write(to: url, options: .atomic)
            receiptURL = url
        } catch let failure as ReturnsFailure {
            notice = (failure.text(feature.dependencies.problemTexts), true)
        } catch {
            notice = (L10n.Returns.Receipt.openFailed, true)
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
