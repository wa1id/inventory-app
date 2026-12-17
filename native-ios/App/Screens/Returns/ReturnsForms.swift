import AppCore
import FeatureReturns
import InventoryStrings
import SwiftUI

/// "Edit return" (returns.md, "Edit"): the note and the refund amount. Save sends only what
/// changed, against the case the sheet opened on; an emptied field is cleared. A refusal of one
/// field shows under that field; the note takes at most the console's number of characters.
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
                    ReturnsFormTextField(
                        field: .notes, label: L10n.Returns.Edit.note, text: $form.notes, error: errorText(.notes),
                        hint: L10n.Returns.Edit.noteHint, multiline: true, identifier: "returns-edit-note"
                    )
                }
                Section {
                    ReturnsFormTextField(
                        field: .refundAmount, label: L10n.Returns.Edit.amount, text: $form.refundAmount, placeholder: "0,00",
                        error: errorText(.refundAmount), hint: L10n.Returns.Edit.amountHint,
                        input: LabeledFieldInput(keyboard: .decimalPad), identifier: "returns-edit-amount"
                    )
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

    /// The error to show under `field`.
    private func errorText(_ field: ReturnsFormField) -> String? {
        fieldError?.field == field ? fieldError?.text : nil
    }

    private func save() async {
        fieldError = nil
        problem = nil
        // An untouched form sends nothing and closes.
        guard form.hasChanges(format: format) else {
            done(.done(message: ""))
            return
        }
        do throws(ReturnsInputError) {
            _ = try form.body()
        } catch {
            fieldError = (error.field, error.text)
            return
        }
        saving = true
        defer { saving = false }
        let outcome = await feature.actions.update(form)
        switch outcome {
        case .invalid(let field, let message): fieldError = (field, message)
        case .refused(let message): problem = message
        case .done, .changed, .gone: done(outcome)
        }
    }
}

/// A text field of the edit sheet (`LabeledTextField`): the label above, the error under it in
/// place of the hint (the field says it), and at most the field's number of characters
/// (``ReturnsFormField/maxLength``).
struct ReturnsFormTextField: View {
    let field: ReturnsFormField
    let label: String
    @Binding var text: String
    var placeholder: String?
    var error: String?
    var hint: String?
    var multiline = false
    var input = LabeledFieldInput()
    let identifier: String

    var body: some View {
        LabeledTextField(
            label: label, text: $text, placeholder: placeholder, error: error, hint: hint,
            isMultiline: multiline, input: Self.limited(input, field), identifier: identifier
        )
    }

    /// `input` with the field's length limit.
    static func limited(_ input: LabeledFieldInput, _ field: ReturnsFormField) -> LabeledFieldInput {
        var input = input
        input.maxLength = field.maxLength
        return input
    }
}
