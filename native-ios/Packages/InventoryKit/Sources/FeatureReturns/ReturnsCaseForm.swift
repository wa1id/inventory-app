import AppCore
import Foundation
import ThuisAPI

/// The Edit sheet of a case (returns.md, "Edit"): the note and the refund amount as the person
/// sees them, and the PATCH body that holds only what they changed.
public struct ReturnsCaseForm: Sendable, Equatable {
    /// The case as it was when the form opened. Save compares against it and sends its version
    /// (`If-Match`), never a newer copy an event brought meanwhile: a change made on another phone
    /// is then a 412 ("This changed on another device"), not overwritten by the form's old values.
    public let opened: ReturnsCase
    /// The note as typed; empty when there is none.
    public var notes: String
    /// The refund amount as typed ("59,95"); empty when not known.
    public var refundAmount: String

    /// The form for `c`, as it is now.
    public init(_ c: ReturnsCase, format: ReturnsFormat) {
        opened = c
        notes = c.notes ?? ""
        refundAmount = c.expectedAmountCents.map { format.amountInput($0) } ?? ""
    }

    /// The PATCH body against ``opened``: only the fields the person changed, the ones they
    /// emptied in `clear`. An untouched form is `{}`.
    public func body() throws(ReturnsInputError) -> Components.Schemas.ReturnsCaseUpdate {
        let original = opened
        var body = Components.Schemas.ReturnsCaseUpdate()
        var clear: [Components.Schemas.ReturnsCaseField] = []

        switch FieldChange(original: Self.trimmed(original.notes ?? ""), edited: Self.trimmed(notes)) {
        case .unchanged: break
        case .set(let value): body.notes = value
        case .cleared: clear.append(.notes)
        }

        let amount = try ReturnsFormat.parseAmount(refundAmount)
        switch FieldChange(original: original.expectedAmountCents, edited: amount) {
        case .unchanged: break
        case .set(let value): body.expectedAmountCents = value
        case .cleared: clear.append(.expectedAmountCents)
        }

        if !clear.isEmpty { body.clear = clear }
        return body
    }

    /// Whether the form differs from the case it opened on (asks before discarding).
    public func hasChanges(format: ReturnsFormat) -> Bool {
        self != ReturnsCaseForm(opened, format: format)
    }

    static func trimmed(_ text: String) -> String? {
        let value = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? nil : value
    }
}

/// A field of the Edit sheet. A refusal names its field in `params.field` (backend returns.md,
/// "Reasons"), so the sheet shows the words under that field.
public enum ReturnsFormField: Sendable, Hashable, CaseIterable {
    case notes, refundAmount

    /// The field a refusal names: the request's field, or its `clear` name (the same).
    public init?(server name: String) {
        switch name {
        case "notes": self = .notes
        case "expected_amount_cents": self = .refundAmount
        default: return nil
        }
    }

    /// The field of a refusal that names one of the form's fields.
    public init?(_ problem: ThuisProblem) {
        guard let name = problem.params["field"] else { return nil }
        self.init(server: name)
    }

    /// The most characters the field takes (the console's `maxlength`, the server's limit); nil
    /// for a field that is not free text.
    public var maxLength: Int? {
        switch self {
        case .notes: 2000
        case .refundAmount: nil
        }
    }

    /// `text` cut to ``maxLength`` (what a field takes as it is typed or pasted).
    public func limited(_ text: String) -> String {
        guard let maxLength, text.count > maxLength else { return text }
        return String(text.prefix(maxLength))
    }
}

extension ReturnsInputError {
    /// The form field the check is about.
    public var field: ReturnsFormField {
        switch self {
        case .amountInvalid: .refundAmount
        }
    }
}
