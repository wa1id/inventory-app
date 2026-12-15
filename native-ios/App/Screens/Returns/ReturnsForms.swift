import AppCore
import FeatureReturns
import InventoryStrings
import LabelEditor
import SwiftUI
import ThuisAPI

/// "Edit details" (returns.md, "Edit"): every field of the return under its own label; Save
/// sends only what changed, against the case the sheet opened on. A refusal of one field shows
/// under that field; the text fields take at most the console's number of characters.
struct ReturnsEditScreen: View {
    let feature: ReturnsFeature
    /// The case as it was when the sheet opened (``ReturnsCaseScreen``'s sheet holds it).
    let value: ReturnsCase
    let done: (ReturnsActionOutcome) -> Void
    @State private var form: ReturnsCaseForm
    @State private var problem: String?
    @State private var fieldError: (field: ReturnsFormField, text: String)?
    @State private var saving = false
    @State private var confirmsDiscard = false
    private let format = ReturnsFormat()

    init(feature: ReturnsFeature, value: ReturnsCase, done: @escaping (ReturnsActionOutcome) -> Void) {
        self.feature = feature
        self.value = value
        self.done = done
        _form = State(initialValue: ReturnsCaseForm(value, format: ReturnsFormat()))
    }

    var body: some View {
        let changed = form.hasChanges(format: format)
        NavigationStack {
            Form {
                Section {
                    textField(.title, L10n.Returns.Fields.title, $form.title, required: true, identifier: "returns-edit-title")
                    textField(.shop, L10n.Returns.Fields.shop, $form.shopName, identifier: "returns-edit-shop")
                        .textContentType(.organizationName)
                }
                Section {
                    textField(
                        .expectedAmount, L10n.Returns.Fields.expected, $form.expectedAmount,
                        placeholder: "0,00", hint: L10n.Returns.Edit.expectedHint,
                        input: LabeledFieldInput(keyboard: .decimalPad), identifier: "returns-edit-amount"
                    )
                }
                Section {
                    textField(.orderRef, L10n.Returns.Fields.order, $form.orderRef, input: LabeledFieldInput(disablesAutocorrection: true), identifier: "returns-edit-order")
                    textField(
                        .trackingNumber, L10n.Returns.Fields.tracking, $form.trackingNumber,
                        input: LabeledFieldInput(capitalization: .characters, disablesAutocorrection: true), identifier: "returns-edit-tracking"
                    )
                    Picker(L10n.Returns.Fields.carrier, selection: $form.carrier) {
                        Text(format.carrier(nil)).tag(Components.Schemas.ReturnsCarrier?.none)
                        ForEach(Components.Schemas.ReturnsCarrier.allCases, id: \.self) { carrier in
                            Text(format.carrier(carrier)).tag(Optional(carrier))
                        }
                    }
                    .accessibilityIdentifier("returns-edit-carrier")
                    message(.carrier)
                }
                Section {
                    ReturnsDayPicker(title: L10n.Returns.Fields.requestedOn, day: $form.requestedOn, upTo: nil, identifier: "returns-edit-requested")
                    message(.requestedOn)
                    Toggle(L10n.Returns.Edit.hasDropOffBy, isOn: $form.hasDropOffBy)
                        .accessibilityIdentifier("returns-edit-has-drop-off-by")
                    if form.hasDropOffBy {
                        ReturnsDayPicker(title: L10n.Returns.Fields.dropOffBy, day: $form.dropOffBy, upTo: nil, identifier: "returns-edit-drop-off-by")
                    }
                    message(.dropOffBy)
                    textField(
                        .refundDays, L10n.Returns.Fields.refundDays, $form.refundDays,
                        placeholder: "\(value.refundDays)", input: LabeledFieldInput(keyboard: .numberPad), identifier: "returns-edit-refund-days"
                    )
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
                            message(.droppedOffOn)
                        }
                        if let refunded = form.refundedOn {
                            ReturnsDayPicker(
                                title: L10n.Returns.Fields.refundedOn,
                                day: Binding(get: { refunded }, set: { form.refundedOn = $0 }),
                                identifier: "returns-edit-refunded"
                            )
                            message(.refundedOn)
                        }
                    }
                }
                Section {
                    textField(.notes, L10n.Returns.Fields.notes, $form.notes, multiline: true, identifier: "returns-edit-notes")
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

    /// A text field of the form: its label above, its error under it, its length limit.
    private func textField(
        _ field: ReturnsFormField,
        _ label: String,
        _ text: Binding<String>,
        placeholder: String? = nil,
        hint: String? = nil,
        required: Bool = false,
        multiline: Bool = false,
        input: LabeledFieldInput = LabeledFieldInput(),
        identifier: String
    ) -> some View {
        ReturnsFormTextField(field: field, label: label, text: text, placeholder: placeholder, error: fieldError?.field == field ? fieldError?.text : nil, hint: hint, required: required, multiline: multiline, input: input, identifier: identifier)
    }

    /// The error of a field that is not typed (a day, the carrier), under it.
    @ViewBuilder
    private func message(_ field: ReturnsFormField) -> some View {
        if let fieldError, fieldError.field == field {
            FieldMessage(text: fieldError.text)
                .accessibilityIdentifier("returns-edit-error")
        }
    }

    private func save() async {
        fieldError = nil
        problem = nil
        do throws(ReturnsInputError) {
            _ = try form.body()
        } catch {
            show(error.field, error.text)
            return
        }
        saving = true
        defer { saving = false }
        let outcome = await feature.actions.update(form)
        switch outcome {
        case .invalid(let field, let message): show(field, message)
        case .refused(let message): problem = message
        case .done, .changed, .gone: done(outcome)
        }
    }

    private func show(_ field: ReturnsFormField, _ text: String) {
        fieldError = (field, text)
        // A text field says its own error; a day or the carrier is said here.
        if !ReturnsFormTextField.typed.contains(field) { AccessibilityNotification.Announcement(text).post() }
    }
}

/// A text field of a returns form (`LabeledTextField`): the label above, the error under it in
/// place of the hint, and at most the field's number of characters (``ReturnsFormField/maxLength``).
struct ReturnsFormTextField: View {
    /// The fields the forms show as text fields (they say their own errors).
    static let typed: Set<ReturnsFormField> = [.title, .shop, .orderRef, .trackingNumber, .expectedAmount, .refundDays, .notes]

    let field: ReturnsFormField
    let label: String
    @Binding var text: String
    var placeholder: String?
    var error: String?
    var hint: String?
    var required = false
    var optional = false
    var multiline = false
    var input = LabeledFieldInput()
    let identifier: String

    var body: some View {
        LabeledTextField(
            label: label, text: $text, placeholder: placeholder, error: error, hint: hint, isRequired: required,
            isOptional: optional, isMultiline: multiline, input: Self.limited(input, field), identifier: identifier
        )
    }

    /// `input` with the field's length limit.
    static func limited(_ input: LabeledFieldInput, _ field: ReturnsFormField) -> LabeledFieldInput {
        var input = input
        input.maxLength = field.maxLength
        return input
    }
}

/// "+" > "Without a label": a return typed in, in the space core's rule gives (asked once,
/// then remembered with label editor's key). Each field under its own label; a refusal of one
/// field shows under it.
struct ReturnsNewCaseScreen: View {
    enum Focus: Hashable { case title }

    let feature: ReturnsFeature
    let finished: (String?) -> Void
    @State private var form = ReturnsNewCaseForm()
    @State private var spaceID: String?
    @State private var choices: [String] = []
    @State private var problem: String?
    @State private var fieldError: (field: ReturnsFormField, text: String)?
    @State private var saving = false
    @FocusState private var focus: Focus?

    var body: some View {
        let me = feature.dependencies.account.me
        NavigationStack {
            Form {
                Section {
                    LabeledTextField(
                        label: L10n.Returns.Fields.title, text: $form.title, error: errorText(.title), isRequired: true,
                        input: ReturnsFormTextField.limited(LabeledFieldInput(), .title), identifier: "returns-new-title",
                        focus: $focus, field: .title
                    )
                    ReturnsFormTextField(field: .shop, label: L10n.Returns.Fields.shop, text: $form.shopName, error: errorText(.shop), optional: true, identifier: "returns-new-shop")
                        .textContentType(.organizationName)
                }
                Section {
                    ReturnsFormTextField(
                        field: .orderRef, label: L10n.Returns.Fields.order, text: $form.orderRef, error: errorText(.orderRef), optional: true,
                        input: LabeledFieldInput(disablesAutocorrection: true), identifier: "returns-new-order"
                    )
                    ReturnsFormTextField(
                        field: .expectedAmount, label: L10n.Returns.Fields.expected, text: $form.expectedAmount, placeholder: "0,00",
                        error: errorText(.expectedAmount), hint: L10n.Returns.Edit.expectedHint, optional: true,
                        input: LabeledFieldInput(keyboard: .decimalPad), identifier: "returns-new-amount"
                    )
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
                Section {
                    ReturnsFormTextField(field: .notes, label: L10n.Returns.Fields.notes, text: $form.notes, error: errorText(.notes), optional: true, multiline: true, identifier: "returns-new-notes")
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
                focus = .title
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

    /// The error to show under `field`.
    private func errorText(_ field: ReturnsFormField) -> String? {
        fieldError?.field == field ? fieldError?.text : nil
    }

    private func create() async {
        guard let spaceID else { return }
        fieldError = nil
        problem = nil
        do throws(ReturnsInputError) {
            _ = try form.body(spaceID: spaceID)
        } catch {
            fieldError = (error.field, error.text)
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
        case .invalid(let field, let message) where Self.fields.contains(field):
            // The field says it (its error is announced).
            fieldError = (field, message)
        case .invalid(_, let message), .refused(let message):
            problem = message
        }
    }

    /// The fields this form shows.
    static let fields: Set<ReturnsFormField> = [.title, .shop, .orderRef, .expectedAmount, .notes]
}
