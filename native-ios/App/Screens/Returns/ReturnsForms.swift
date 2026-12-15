import AppCore
import FeatureReturns
import InventoryStrings
import LabelEditor
import SwiftUI
import ThuisAPI

/// "Edit details" (returns.md, "Edit"): every field of the return; Save sends only what changed.
struct ReturnsEditScreen: View {
    let feature: ReturnsFeature
    let value: ReturnsCase
    let done: (ReturnsActionOutcome) -> Void
    @State private var form: ReturnsCaseForm
    @State private var problem: String?
    @State private var fieldError: (field: Field, text: String)?
    @State private var saving = false
    @State private var confirmsDiscard = false
    private let format = ReturnsFormat()

    enum Field { case title, amount, days }

    init(feature: ReturnsFeature, value: ReturnsCase, done: @escaping (ReturnsActionOutcome) -> Void) {
        self.feature = feature
        self.value = value
        self.done = done
        _form = State(initialValue: ReturnsCaseForm(value, format: ReturnsFormat()))
    }

    var body: some View {
        let changed = form.hasChanges(against: value, format: format)
        NavigationStack {
            Form {
                Section {
                    TextField(L10n.Returns.Fields.title, text: $form.title)
                        .accessibilityIdentifier("returns-edit-title")
                    error(.title)
                    TextField(L10n.Returns.Fields.shop, text: $form.shopName)
                        .textContentType(.organizationName)
                        .accessibilityIdentifier("returns-edit-shop")
                } header: {
                    Text(L10n.Returns.Fields.title)
                }
                Section {
                    LabeledContent(L10n.Returns.Fields.expected) {
                        TextField(L10n.Returns.Fields.expected, text: $form.expectedAmount, prompt: Text(verbatim: "0,00"))
                            .keyboardType(.decimalPad)
                            .multilineTextAlignment(.trailing)
                            .accessibilityIdentifier("returns-edit-amount")
                    }
                    error(.amount)
                } footer: {
                    Text(L10n.Returns.Edit.expectedHint)
                }
                Section {
                    TextField(L10n.Returns.Fields.order, text: $form.orderRef)
                        .autocorrectionDisabled()
                        .accessibilityIdentifier("returns-edit-order")
                    TextField(L10n.Returns.Fields.tracking, text: $form.trackingNumber)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.characters)
                        .accessibilityIdentifier("returns-edit-tracking")
                    Picker(L10n.Returns.Fields.carrier, selection: $form.carrier) {
                        Text(format.carrier(nil)).tag(Components.Schemas.ReturnsCarrier?.none)
                        ForEach(Components.Schemas.ReturnsCarrier.allCases, id: \.self) { carrier in
                            Text(format.carrier(carrier)).tag(Optional(carrier))
                        }
                    }
                    .accessibilityIdentifier("returns-edit-carrier")
                }
                Section {
                    ReturnsDayPicker(title: L10n.Returns.Fields.requestedOn, day: $form.requestedOn, upTo: nil, identifier: "returns-edit-requested")
                    Toggle(L10n.Returns.Edit.hasDropOffBy, isOn: $form.hasDropOffBy)
                        .accessibilityIdentifier("returns-edit-has-drop-off-by")
                    if form.hasDropOffBy {
                        ReturnsDayPicker(title: L10n.Returns.Fields.dropOffBy, day: $form.dropOffBy, upTo: nil, identifier: "returns-edit-drop-off-by")
                    }
                    LabeledContent(L10n.Returns.Fields.refundDays) {
                        TextField(L10n.Returns.Fields.refundDays, text: $form.refundDays, prompt: Text(verbatim: "\(value.refundDays)"))
                            .keyboardType(.numberPad)
                            .multilineTextAlignment(.trailing)
                            .accessibilityIdentifier("returns-edit-refund-days")
                    }
                    error(.days)
                } footer: {
                    VStack(alignment: .leading, spacing: 6) {
                        if !value.dropOffBySet, value.dropOffBy != nil {
                            Text(L10n.Returns.Edit.dropOffByFromShop)
                        }
                        Text(L10n.Returns.Edit.refundDaysHint(days: Int(value.refundDays)))
                    }
                }
                if form.droppedOffOn != nil || form.refundedOn != nil {
                    Section {
                        if let dropped = form.droppedOffOn {
                            ReturnsDayPicker(
                                title: L10n.Returns.Fields.droppedOffOn,
                                day: Binding(get: { dropped }, set: { form.droppedOffOn = $0 }),
                                identifier: "returns-edit-dropped-off"
                            )
                        }
                        if let refunded = form.refundedOn {
                            ReturnsDayPicker(
                                title: L10n.Returns.Fields.refundedOn,
                                day: Binding(get: { refunded }, set: { form.refundedOn = $0 }),
                                identifier: "returns-edit-refunded"
                            )
                        }
                    }
                }
                Section(L10n.Returns.Fields.notes) {
                    TextField(L10n.Returns.Fields.notes, text: $form.notes, axis: .vertical)
                        .lineLimit(3...10)
                        .accessibilityIdentifier("returns-edit-notes")
                }
                if let problem { ReturnsSheetProblem(text: problem) }
            }
            .accessibilityIdentifier("screen-returns-edit")
            .navigationTitle(L10n.Returns.Edit.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.Returns.Edit.close) {
                        if changed { confirmsDiscard = true } else { done(.done(message: "")) }
                    }
                    .accessibilityIdentifier("sheet-close")
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button(L10n.Returns.Edit.save) { Task { await save() } }
                            .accessibilityIdentifier("returns-edit-save")
                    }
                }
            }
            .confirmationDialog(L10n.Returns.Edit.discardTitle, isPresented: $confirmsDiscard, titleVisibility: .visible) {
                Button(L10n.Returns.Edit.discard, role: .destructive) { done(.done(message: "")) }
                Button(L10n.Returns.Edit.keepEditing, role: .cancel) {}
            }
        }
        .interactiveDismissDisabled(changed || saving)
    }

    @ViewBuilder
    private func error(_ field: Field) -> some View {
        if let fieldError, fieldError.field == field {
            Text(fieldError.text)
                .font(.footnote)
                .foregroundStyle(DesignColor.signal)
                .accessibilityIdentifier("returns-edit-error")
        }
    }

    private func save() async {
        do throws(ReturnsInputError) {
            _ = try form.body(against: value)
        } catch {
            let field: Field = switch error {
            case .titleEmpty: .title
            case .amountInvalid, .amountZero: .amount
            case .daysInvalid: .days
            }
            fieldError = (field, error.text)
            AccessibilityNotification.Announcement(error.text).post()
            return
        }
        fieldError = nil
        saving = true
        defer { saving = false }
        let outcome = await feature.actions.update(value, form: form)
        if case .refused(let message) = outcome {
            problem = message
        } else {
            done(outcome)
        }
    }
}

/// "+" > "Without a label": a return typed in, in the space core's rule gives (asked once,
/// then remembered with label editor's key).
struct ReturnsNewCaseScreen: View {
    let feature: ReturnsFeature
    let finished: (String?) -> Void
    @State private var form = ReturnsNewCaseForm()
    @State private var spaceID: String?
    @State private var choices: [String] = []
    @State private var problem: String?
    @State private var titleError: String?
    @State private var amountError: String?
    @State private var saving = false
    @FocusState private var titleFocused: Bool

    var body: some View {
        let me = feature.dependencies.account.me
        NavigationStack {
            Form {
                Section {
                    TextField(L10n.Returns.Fields.title, text: $form.title)
                        .focused($titleFocused)
                        .accessibilityIdentifier("returns-new-title")
                    if let titleError {
                        Text(titleError).font(.footnote).foregroundStyle(DesignColor.signal)
                    }
                    TextField(L10n.Returns.Fields.shop, text: $form.shopName, prompt: Text(L10n.Returns.NewCase.optional))
                        .accessibilityIdentifier("returns-new-shop")
                } header: {
                    Text(L10n.Returns.Fields.title)
                }
                Section {
                    TextField(L10n.Returns.Fields.order, text: $form.orderRef, prompt: Text(L10n.Returns.NewCase.optional))
                        .autocorrectionDisabled()
                        .accessibilityIdentifier("returns-new-order")
                    LabeledContent(L10n.Returns.Fields.expected) {
                        TextField(L10n.Returns.Fields.expected, text: $form.expectedAmount, prompt: Text(verbatim: "0,00"))
                            .keyboardType(.decimalPad)
                            .multilineTextAlignment(.trailing)
                            .accessibilityIdentifier("returns-new-amount")
                    }
                    if let amountError {
                        Text(amountError).font(.footnote).foregroundStyle(DesignColor.signal)
                    }
                } footer: {
                    Text(L10n.Returns.Edit.expectedHint)
                }
                if choices.count > 1, let me {
                    Section {
                        Picker(L10n.Returns.NewCase.space, selection: $spaceID) {
                            ForEach(choices, id: \.self) { id in
                                let space = me.spaces.first { $0.id == id }
                                VStack(alignment: .leading) {
                                    Text(space?.name ?? id)
                                    Text(space?.kind == .personal ? L10n.Returns.NewCase.personal : L10n.Returns.NewCase.shared)
                                }
                                .tag(Optional(id))
                            }
                        }
                        .pickerStyle(.inline)
                        .labelsHidden()
                        .accessibilityIdentifier("returns-new-space")
                    } header: {
                        Text(L10n.Returns.NewCase.space)
                    } footer: {
                        Text(L10n.Returns.NewCase.spaceHint)
                    }
                }
                Section(L10n.Returns.Fields.notes) {
                    TextField(L10n.Returns.Fields.notes, text: $form.notes, prompt: Text(L10n.Returns.NewCase.optional), axis: .vertical)
                        .lineLimit(2...6)
                        .accessibilityIdentifier("returns-new-notes")
                }
                if let problem { ReturnsSheetProblem(text: problem) }
            }
            .accessibilityIdentifier("screen-returns-new")
            .navigationTitle(L10n.Returns.NewCase.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.Returns.NewCase.close) { finished(nil) }
                        .accessibilityIdentifier("sheet-close")
                }
                ToolbarItem(placement: .confirmationAction) {
                    if saving {
                        ProgressView()
                    } else {
                        Button(L10n.Returns.NewCase.create) { Task { await create() } }
                            .disabled(spaceID == nil)
                            .accessibilityIdentifier("returns-new-create")
                    }
                }
            }
            .onAppear {
                resolveSpace()
                titleFocused = true
            }
        }
        .interactiveDismissDisabled(saving || form != ReturnsNewCaseForm())
    }

    /// Core's rule: the switcher's space, else the remembered one, else the only one; with
    /// several the form offers them (personal first), starting at the remembered one.
    private func resolveSpace() {
        let account = feature.dependencies.account
        guard let me = account.me else { return }
        let memory = LabelSpaceMemory(defaults: .standard)
        let remembered = memory.remembered(userID: me.user.id)
        let writable = me.writableSpaces(for: "returns.write")
            .sorted { ($0.kind == .personal ? 0 : 1) < ($1.kind == .personal ? 0 : 1) }
            .map(\.id)
        switch NewThingSpace.resolve(permission: "returns.write", me: me, selection: account.selection, remembered: remembered) {
        case .space(let id):
            spaceID = id
            // Asked by the switcher's space: no choice. Remembered: still offered, so it can change.
            choices = account.selection.spaceID == id ? [] : writable
        case .ask(let ids):
            choices = ids
            spaceID = ids.first
        case .none:
            choices = []
            spaceID = nil
        }
    }

    private func create() async {
        guard let spaceID else { return }
        titleError = nil
        amountError = nil
        do throws(ReturnsInputError) {
            _ = try form.body(spaceID: spaceID)
        } catch {
            if error == .titleEmpty { titleError = error.text } else { amountError = error.text }
            AccessibilityNotification.Announcement(error.text).post()
            return
        }
        saving = true
        defer { saving = false }
        switch await feature.actions.create(form, spaceID: spaceID) {
        case .created(let caseID):
            if let me = feature.dependencies.account.me, choices.count > 1 {
                LabelSpaceMemory(defaults: .standard).remember(spaceID, userID: me.user.id)
            }
            finished(caseID)
        case .refused(let message):
            problem = message
        }
    }
}
