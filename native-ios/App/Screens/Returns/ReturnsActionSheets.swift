import AppCore
import FeatureReturns
import InventoryStrings
import LabelEditor
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// A day picker for the household's calendar day (Brussels), whatever the phone's time zone.
struct ReturnsDayPicker: View {
    let title: String
    @Binding var day: ReturnsDay
    var upTo: ReturnsDay? = ReturnsDay.today()
    var identifier: String?

    var body: some View {
        let binding = Binding<Date>(get: { day.date }, set: { day = ReturnsDay($0) })
        Group {
            if let upTo {
                DatePicker(title, selection: binding, in: ...upTo.date, displayedComponents: .date)
            } else {
                DatePicker(title, selection: binding, displayedComponents: .date)
            }
        }
        .environment(\.timeZone, ReturnsDay.timeZone)
        .accessibilityIdentifier(identifier ?? "")
    }
}

/// The receipt for a drop-off: a photo taken now, one from the library, or a file. Each is a
/// new upload when saved (returns.md: a receipt is never reused).
struct ReturnsReceiptPicker: View {
    @Binding var upload: LabelUpload?
    @Binding var problem: String?
    @State private var photo: PhotosPickerItem?
    @State private var importsFile = false
    @State private var takesPhoto = false

    var body: some View {
        if let upload {
            Label(L10n.Returns.Receipt.chosen, systemImage: upload.isPicture ? "photo" : "doc")
                .accessibilityIdentifier("returns-receipt-chosen")
            Button(L10n.Returns.Receipt.discard, role: .destructive) { self.upload = nil }
                .accessibilityIdentifier("returns-receipt-discard")
        } else {
            if LabelCameraPicker.isAvailable {
                Button {
                    takesPhoto = true
                } label: {
                    Label(L10n.Returns.Receipt.camera, systemImage: "camera")
                }
                .accessibilityIdentifier("returns-receipt-camera")
            }
            PhotosPicker(selection: $photo, matching: .images, preferredItemEncoding: .current) {
                Label(L10n.Returns.Receipt.photos, systemImage: "photo.on.rectangle")
            }
            .accessibilityIdentifier("returns-receipt-photos")
            Button {
                importsFile = true
            } label: {
                Label(L10n.Returns.Receipt.files, systemImage: "folder")
            }
            .accessibilityIdentifier("returns-receipt-files")
            .fileImporter(isPresented: $importsFile, allowedContentTypes: [.pdf, .image], allowsMultipleSelection: false) { result in
                guard case .success(let urls) = result, let url = urls.first else {
                    problem = L10n.Returns.Receipt.unusable
                    return
                }
                let scoped = url.startAccessingSecurityScopedResource()
                defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                take { () throws(LabelUploadRefusal) in try LabelUploadPreparation.prepare(fileAt: url) }
            }
            .onChange(of: photo) { _, item in
                guard let item else { return }
                photo = nil
                Task {
                    guard let data = try? await item.loadTransferable(type: Data.self), !data.isEmpty else {
                        problem = L10n.Returns.Receipt.unusable
                        return
                    }
                    take { () throws(LabelUploadRefusal) in try LabelUploadPreparation.prepare(data: data, fileName: "\(L10n.Returns.Receipt.photoFileName).jpg") }
                }
            }
            .fullScreenCover(isPresented: $takesPhoto) {
                LabelCameraPicker { data in
                    takesPhoto = false
                    guard let data else { return }
                    take { () throws(LabelUploadRefusal) in try LabelUploadPreparation.prepare(data: data, fileName: "\(L10n.Returns.Receipt.photoFileName).jpg") }
                }
                .ignoresSafeArea()
            }
        }
    }

    private func take(_ make: () throws(LabelUploadRefusal) -> LabelUpload) {
        do {
            upload = try make()
            problem = nil
        } catch {
            problem = L10n.Returns.Receipt.unusable
        }
    }
}

/// A problem line in a sheet, announced when it appears.
struct ReturnsSheetProblem: View {
    let text: String

    var body: some View {
        Section {
            Label(text, systemImage: "exclamationmark.circle.fill")
                .foregroundStyle(DesignColor.signal)
                .accessibilityIdentifier("returns-sheet-problem")
                .onAppear { AccessibilityNotification.Announcement(text).post() }
        }
    }
}

/// What a sheet does with an action's answer: a refusal stays in the sheet with the person's
/// input; anything else closes it and the case shows the words.
@MainActor
private func finish(_ outcome: ReturnsActionOutcome, problem: inout String?, done: (ReturnsActionOutcome) -> Void) {
    if case .refused(let message) = outcome {
        problem = message
    } else {
        done(outcome)
    }
}

/// "Dropped off": the day, and the receipt if there is one.
struct ReturnsDropOffSheet: View {
    let feature: ReturnsFeature
    let value: ReturnsCase
    let done: (ReturnsActionOutcome) -> Void
    @State private var day = ReturnsDay.today()
    /// The day the picker opened on; the day is sent only when it differs.
    @State private var shownToday = ReturnsDay.today()
    @State private var upload: LabelUpload?
    @State private var problem: String?
    @State private var saving = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(L10n.Returns.DropOff.text).foregroundStyle(.secondary)
                }
                Section {
                    ReturnsDayPicker(title: L10n.Returns.DropOff.day, day: $day, identifier: "returns-drop-off-day")
                }
                Section {
                    ReturnsReceiptPicker(upload: $upload, problem: $problem)
                } header: {
                    Text(L10n.Returns.DropOff.receipt)
                } footer: {
                    Text(L10n.Returns.DropOff.receiptHint)
                }
                if let problem { ReturnsSheetProblem(text: problem) }
            }
            .accessibilityIdentifier("screen-returns-drop-off")
            .navigationTitle(L10n.Returns.DropOff.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.Common.cancel) { done(.done(message: "")) }
                        .accessibilityIdentifier("sheet-close")
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button(L10n.Returns.Actions.save) { Task { await save() } }
                            .accessibilityIdentifier("returns-drop-off-save")
                    }
                }
            }
        }
        .interactiveDismissDisabled(saving || upload != nil)
    }

    private func save() async {
        saving = true
        defer { saving = false }
        // Sent only when changed: untouched, the server's Brussels today applies (returns.md).
        let outcome = await feature.actions.dropOff(value, day: day == shownToday ? nil : day, receipt: upload)
        finish(outcome, problem: &problem, done: done)
    }
}

/// "Money received": how much, and when. Part payments add up.
struct ReturnsRefundSheet: View {
    let feature: ReturnsFeature
    let value: ReturnsCase
    let done: (ReturnsActionOutcome) -> Void
    @State private var amount = ""
    @State private var day = ReturnsDay.today()
    /// The day the picker opened on; the day is sent only when it differs.
    @State private var shownToday = ReturnsDay.today()
    @State private var problem: String?
    @State private var amountError: String?
    @State private var saving = false
    @FocusState private var amountFocused: Bool

    var body: some View {
        let format = ReturnsFormat()
        NavigationStack {
            Form {
                Section {
                    Text(L10n.Returns.Refund.text).foregroundStyle(.secondary)
                }
                Section {
                    LabeledContent(L10n.Returns.Refund.amount) {
                        TextField(L10n.Returns.Refund.amount, text: $amount, prompt: Text(verbatim: "0,00"))
                            .keyboardType(.decimalPad)
                            .multilineTextAlignment(.trailing)
                            .focused($amountFocused)
                            .accessibilityIdentifier("returns-refund-amount")
                    }
                    if let amountError {
                        Text(amountError)
                            .font(.footnote)
                            .foregroundStyle(DesignColor.signal)
                    } else if let waiting = value.waitingAmountCents, waiting > 0 {
                        Text(L10n.Returns.Refund.waitingHint(amount: format.money(waiting, currency: value.currency)))
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                    ReturnsDayPicker(title: L10n.Returns.Refund.day, day: $day, identifier: "returns-refund-day")
                }
                if let problem { ReturnsSheetProblem(text: problem) }
            }
            .accessibilityIdentifier("screen-returns-refund")
            .navigationTitle(L10n.Returns.Refund.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.Common.cancel) { done(.done(message: "")) }
                        .accessibilityIdentifier("sheet-close")
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button(L10n.Returns.Actions.save) { Task { await save() } }
                            .accessibilityIdentifier("returns-refund-save")
                    }
                }
            }
            .onAppear {
                if amount.isEmpty, let waiting = value.waitingAmountCents, waiting > 0 { amount = format.amountInput(waiting) }
                amountFocused = true
            }
        }
        .interactiveDismissDisabled(saving)
    }

    private func save() async {
        let cents: Int64
        do throws(ReturnsInputError) {
            guard let parsed = try ReturnsFormat.parseAmount(amount) else { throw .amountInvalid }
            guard parsed > 0 else { throw .amountZero }
            cents = parsed
        } catch {
            amountError = error.text
            AccessibilityNotification.Announcement(error.text).post()
            return
        }
        amountError = nil
        saving = true
        defer { saving = false }
        let outcome = await feature.actions.refund(value, amountCents: cents, day: day == shownToday ? nil : day)
        finish(outcome, problem: &problem, done: done)
    }
}

/// Dispute or cancel: the question, an optional note, and the button.
struct ReturnsNoteSheet: View {
    enum Kind { case dispute, cancel }
    let feature: ReturnsFeature
    let value: ReturnsCase
    let kind: Kind
    let done: (ReturnsActionOutcome) -> Void
    @State private var note = ""
    @State private var problem: String?
    @State private var saving = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(text).foregroundStyle(.secondary)
                }
                Section(noteTitle) {
                    TextField(noteTitle, text: $note, axis: .vertical)
                        .lineLimit(3...8)
                        .accessibilityIdentifier("returns-note")
                }
                Section {
                    LoadingButton(
                        label: confirm,
                        variant: kind == .cancel ? .destructive : .primary,
                        isLoading: saving,
                        fullWidth: true,
                        identifier: kind == .cancel ? "returns-cancel-confirm" : "returns-dispute-confirm"
                    ) { Task { await save() } }
                }
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets())
                if let problem { ReturnsSheetProblem(text: problem) }
            }
            .accessibilityIdentifier(kind == .cancel ? "screen-returns-cancel" : "screen-returns-dispute")
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(kind == .cancel ? L10n.Returns.Cancel.keep : L10n.Common.cancel) { done(.done(message: "")) }
                        .accessibilityIdentifier("sheet-close")
                }
            }
        }
        .presentationDetents([.medium, .large])
        .interactiveDismissDisabled(saving)
    }

    private var title: String { kind == .cancel ? L10n.Returns.Cancel.title : L10n.Returns.Dispute.title }
    private var text: String { kind == .cancel ? L10n.Returns.Cancel.text : L10n.Returns.Dispute.text }
    private var noteTitle: String { kind == .cancel ? L10n.Returns.Cancel.note : L10n.Returns.Dispute.note }
    private var confirm: String { kind == .cancel ? L10n.Returns.Cancel.confirm : L10n.Returns.Dispute.confirm }

    private func save() async {
        saving = true
        defer { saving = false }
        let outcome = switch kind {
        case .dispute: await feature.actions.dispute(value, note: note)
        case .cancel: await feature.actions.cancel(value, note: note)
        }
        finish(outcome, problem: &problem, done: done)
    }
}

/// A receipt added to a return that was dropped off without one.
struct ReturnsReceiptSheet: View {
    let feature: ReturnsFeature
    let value: ReturnsCase
    let done: (ReturnsActionOutcome) -> Void
    @State private var upload: LabelUpload?
    @State private var problem: String?
    @State private var saving = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    ReturnsReceiptPicker(upload: $upload, problem: $problem)
                } footer: {
                    Text(L10n.Returns.DropOff.receiptHint)
                }
                if let problem { ReturnsSheetProblem(text: problem) }
            }
            .accessibilityIdentifier("screen-returns-receipt")
            .navigationTitle(L10n.Returns.Receipt.add)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.Common.cancel) { done(.done(message: "")) }
                        .accessibilityIdentifier("sheet-close")
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button(L10n.Returns.Actions.save) { Task { await save() } }
                            .disabled(upload == nil)
                            .accessibilityIdentifier("returns-receipt-save")
                    }
                }
            }
        }
        .presentationDetents([.medium, .large])
        .interactiveDismissDisabled(saving || upload != nil)
    }

    private func save() async {
        guard let upload else { return }
        saving = true
        defer { saving = false }
        let outcome = await feature.actions.setReceipt(value, upload: upload)
        finish(outcome, problem: &problem, done: done)
    }
}
