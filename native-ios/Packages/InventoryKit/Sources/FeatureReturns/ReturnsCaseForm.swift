import AppCore
import Foundation
import ThuisAPI

/// The Edit form of a case (returns.md, "Edit"): the fields as the person sees them, and the
/// PATCH body that holds only what they changed. Above all `drop_off_by`: sent only when changed,
/// because a sent value pins the deadline (`drop_off_by_set`) and stops it following the shop.
public struct ReturnsCaseForm: Sendable, Equatable {
    public var title: String
    public var shopName: String
    public var orderRef: String
    public var trackingNumber: String
    public var carrier: Components.Schemas.ReturnsCarrier?
    /// The amount as typed ("59,95"); empty when not known.
    public var expectedAmount: String
    public var requestedOn: ReturnsDay
    /// Whether the return has a drop-off deadline (the switch), and which day.
    public var hasDropOffBy: Bool
    public var dropOffBy: ReturnsDay
    /// The return's own refund days, as typed; empty to use the shop's.
    public var refundDays: String
    /// Only for a dropped-off case (the server refuses it otherwise).
    public var droppedOffOn: ReturnsDay?
    /// Only for a case that received money.
    public var refundedOn: ReturnsDay?
    public var notes: String

    /// The form for `c`, as it is now.
    public init(_ c: ReturnsCase, format: ReturnsFormat) {
        title = c.title
        shopName = c.shop?.name ?? ""
        orderRef = c.orderRef ?? ""
        trackingNumber = c.trackingNumber ?? ""
        carrier = c.carrier
        expectedAmount = c.expectedAmountCents.map { format.amountInput($0) } ?? ""
        requestedOn = ReturnsDay(c.requestedOn) ?? format.today
        let by = ReturnsDay(c.dropOffBy)
        hasDropOffBy = by != nil
        dropOffBy = by ?? (ReturnsDay(c.requestedOn) ?? format.today).adding(days: 14)
        refundDays = c.refundDaysOverride.map(String.init) ?? ""
        droppedOffOn = ReturnsDay(c.droppedOffOn)
        refundedOn = ReturnsDay(c.refundedOn)
        notes = c.notes ?? ""
    }

    /// The PATCH body against `original` (the case the form was opened for): only the fields
    /// the person changed, the ones they emptied in `clear`. An untouched form is `{}`.
    public func body(against original: ReturnsCase) throws(ReturnsInputError) -> Components.Schemas.ReturnsCaseUpdate {
        var body = Components.Schemas.ReturnsCaseUpdate()
        var clear: [Components.Schemas.ReturnsCaseField] = []

        let title = Self.trimmed(self.title)
        guard let title else { throw .titleEmpty }
        if title != original.title { body.title = title }

        func text(_ edited: String, _ original: String?, field: Components.Schemas.ReturnsCaseField, set: (String) -> Void) {
            switch FieldChange(original: Self.trimmed(original ?? ""), edited: Self.trimmed(edited)) {
            case .unchanged: break
            case .set(let value): set(value)
            case .cleared: clear.append(field)
            }
        }
        text(shopName, original.shop?.name, field: .shop) { body.shopName = $0 }
        text(orderRef, original.orderRef, field: .orderRef) { body.orderRef = $0 }
        text(trackingNumber, original.trackingNumber, field: .trackingNumber) { body.trackingNumber = $0 }
        text(notes, original.notes, field: .notes) { body.notes = $0 }

        switch FieldChange(original: original.carrier, edited: carrier) {
        case .unchanged: break
        case .set(let value): body.carrier = value
        case .cleared: clear.append(.carrier)
        }

        let amount = try ReturnsFormat.parseAmount(expectedAmount)
        switch FieldChange(original: original.expectedAmountCents, edited: amount) {
        case .unchanged: break
        case .set(let value): body.expectedAmountCents = value
        case .cleared: clear.append(.expectedAmountCents)
        }

        if requestedOn != ReturnsDay(original.requestedOn) { body.requestedOn = requestedOn.description }

        let originalBy = ReturnsDay(original.dropOffBy)
        let editedBy = hasDropOffBy ? dropOffBy : nil
        switch FieldChange(original: originalBy, edited: editedBy) {
        case .unchanged: break
        case .set(let value): body.dropOffBy = value.description
        case .cleared: clear.append(.dropOffBy)
        }

        let days = try ReturnsFormat.parseDays(refundDays)
        switch FieldChange(original: original.refundDaysOverride, edited: days) {
        case .unchanged: break
        case .set(let value): body.refundDays = value
        case .cleared: clear.append(.refundDays)
        }

        if let droppedOffOn, droppedOffOn != ReturnsDay(original.droppedOffOn) { body.droppedOffOn = droppedOffOn.description }
        if let refundedOn, refundedOn != ReturnsDay(original.refundedOn) { body.refundedOn = refundedOn.description }

        if !clear.isEmpty { body.clear = clear }
        return body
    }

    /// Whether the form differs from `original` (asks before discarding).
    public func hasChanges(against original: ReturnsCase, format: ReturnsFormat) -> Bool {
        self != ReturnsCaseForm(original, format: format)
    }

    static func trimmed(_ text: String) -> String? {
        let value = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? nil : value
    }
}

/// A return typed in without a label (`returns_case_create`).
public struct ReturnsNewCaseForm: Sendable, Equatable {
    public var title = ""
    public var shopName = ""
    public var orderRef = ""
    public var expectedAmount = ""
    public var notes = ""

    public init() {}

    /// The create body for `spaceID`; days are left to the server (Brussels' today, the shop's days).
    public func body(spaceID: String) throws(ReturnsInputError) -> Components.Schemas.ReturnsCaseCreate {
        guard let title = ReturnsCaseForm.trimmed(title) else { throw .titleEmpty }
        let amount = try ReturnsFormat.parseAmount(expectedAmount)
        return Components.Schemas.ReturnsCaseCreate(
            expectedAmountCents: amount,
            notes: ReturnsCaseForm.trimmed(notes),
            orderRef: ReturnsCaseForm.trimmed(orderRef),
            shopName: ReturnsCaseForm.trimmed(shopName),
            spaceId: spaceID,
            title: title
        )
    }
}
