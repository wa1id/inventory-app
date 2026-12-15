import AppCore
import Foundation
import InventoryStrings
import LabelEditor
import ThuisAPI

/// How an action ended, in words for the screen.
public enum ReturnsActionOutcome: Sendable, Equatable {
    /// It worked: the store holds the new case; `message` is the console's done sentence.
    case done(message: String)
    /// The server refused, or the phone is offline: say why; nothing changed.
    case refused(message: String)
    /// The server refused one field of a form (`params.field`): a form shows the words under
    /// that field, anything else as a refusal; nothing changed.
    case invalid(field: ReturnsFormField, message: String)
    /// 412: someone changed the case first. The store now holds the latest; the person looks and
    /// does it again ("This changed on another device. Here is the latest.").
    case changed(message: String)
    /// 404: the case is gone (deleted, or no longer shared).
    case gone(message: String)

    public var message: String {
        switch self {
        case .done(let m), .refused(let m), .changed(let m), .gone(let m), .invalid(_, let m): m
        }
    }

    public var succeeded: Bool {
        if case .done = self { true } else { false }
    }

    /// The server or the phone said no and nothing changed: a sheet stays open with what was typed.
    public var isRefusal: Bool {
        switch self {
        case .refused, .invalid: true
        case .done, .changed, .gone: false
        }
    }
}

/// How adding a return without a label ended.
public enum ReturnsCreateOutcome: Sendable, Equatable {
    case created(caseID: String)
    case refused(message: String)
    /// The server refused one field of the form (`params.field`).
    case invalid(field: ReturnsFormField, message: String)
}

/// What a person does to a case (returns.md, "Screens"): each call sends `If-Match` with the
/// version the screen showed, puts the answer in the store, and maps 412 to a refetch. Dates are
/// sent only when the person changed them (nil here), so the server's Brussels today applies.
@MainActor
public final class ReturnsActions {
    let api: ReturnsAPI
    let store: ReturnsStore
    let texts: ProblemTexts
    let account: any ThuisAccount

    public init(store: ReturnsStore, texts: ProblemTexts, account: any ThuisAccount) {
        self.api = store.api
        self.store = store
        self.texts = texts
        self.account = account
    }

    /// The parcel went: `day` nil means today (left to the server); `receipt` is uploaded fresh
    /// for this drop-off and nothing else.
    public func dropOff(_ c: ReturnsCase, day: ReturnsDay?, receipt: LabelUpload?) async -> ReturnsActionOutcome {
        await run(c, done: L10n.Returns.DropOff.done) { api in
            var fileID: String?
            if let receipt { fileID = try await api.upload(receipt, spaceID: c.spaceId) }
            return try await api.dropOff(caseID: c.id, version: c.version, .init(droppedOffOn: day?.description, receiptFileId: fileID))
        }
    }

    /// Money came back: `amountCents` (all that is waiting by default, a part leaves it open);
    /// `day` nil means today.
    public func refund(_ c: ReturnsCase, amountCents: Int64, day: ReturnsDay?) async -> ReturnsActionOutcome {
        await run(c, done: L10n.Returns.Refund.done) { api in
            try await api.refund(caseID: c.id, version: c.version, .init(amountCents: amountCents, refundedOn: day?.description))
        }
    }

    public func dispute(_ c: ReturnsCase, note: String) async -> ReturnsActionOutcome {
        await run(c, done: L10n.Returns.Dispute.done) { api in
            try await api.dispute(caseID: c.id, version: c.version, note: ReturnsCaseForm.trimmed(note))
        }
    }

    public func cancel(_ c: ReturnsCase, note: String) async -> ReturnsActionOutcome {
        await run(c, done: L10n.Returns.Cancel.done) { api in
            try await api.cancel(caseID: c.id, version: c.version, note: ReturnsCaseForm.trimmed(note))
        }
    }

    public func reopen(_ c: ReturnsCase) async -> ReturnsActionOutcome {
        await run(c, done: L10n.Returns.Reopen.done) { api in
            try await api.reopen(caseID: c.id, version: c.version)
        }
    }

    /// Saves the Edit form: only the changed fields (an untouched form sends `{}`), against the
    /// case the form opened on and with its version, so a change made meanwhile is a 412.
    public func update(_ form: ReturnsCaseForm) async -> ReturnsActionOutcome {
        let c = form.opened
        let body: Components.Schemas.ReturnsCaseUpdate
        do { body = try form.body() } catch { return .invalid(field: error.field, message: error.text) }
        return await run(c, done: L10n.Returns.Edit.saved, formFields: true) { api in
            try await api.update(caseID: c.id, version: c.version, body)
        }
    }

    /// Adds or replaces the receipt with a fresh upload of the person's own.
    public func setReceipt(_ c: ReturnsCase, upload: LabelUpload) async -> ReturnsActionOutcome {
        await run(c, done: L10n.Returns.Receipt.added) { api in
            let fileID = try await api.upload(upload, spaceID: c.spaceId)
            return try await api.setReceipt(caseID: c.id, fileID: fileID)
        }
    }

    /// Takes the receipt off (the file stays the server's).
    public func removeReceipt(_ c: ReturnsCase) async -> ReturnsActionOutcome {
        await run(c, done: L10n.Returns.Receipt.removed) { api in
            try await api.removeReceipt(caseID: c.id)
            return try await api.detail(caseID: c.id)
        }
    }

    /// Deletes the case. On success the store forgets it; ``restore(_:)`` brings it back.
    public func delete(_ c: ReturnsCase) async -> ReturnsActionOutcome {
        guard account.isOnline else { return .refused(message: L10n.Thuis.needsInternet) }
        do {
            try await api.delete(caseID: c.id, version: c.version)
            store.forget(c.id)
            store.changed()
            return .done(message: L10n.Returns.List.deleted)
        } catch {
            return await failed(error, caseID: c.id)
        }
    }

    /// Undoes a delete: the deleted row's version is the one the delete was sent with plus one.
    public func restore(_ c: ReturnsCase) async -> ReturnsActionOutcome {
        guard account.isOnline else { return .refused(message: L10n.Thuis.needsInternet) }
        do {
            let detail = try await api.restore(caseID: c.id, version: c.version + 1)
            store.restored(detail)
            store.changed(caseIDs: [c.id])
            return .done(message: "")
        } catch {
            return .refused(message: error.text(texts))
        }
    }

    /// A new return without a label, in `spaceID`.
    public func create(_ form: ReturnsNewCaseForm, spaceID: String) async -> ReturnsCreateOutcome {
        let body: Components.Schemas.ReturnsCaseCreate
        do { body = try form.body(spaceID: spaceID) } catch { return .invalid(field: error.field, message: error.text) }
        guard account.isOnline else { return .refused(message: L10n.Thuis.needsInternet) }
        do {
            let detail = try await api.create(body)
            store.apply(detail, timeline: [])
            store.changed()
            return .created(caseID: detail._case.id)
        } catch {
            if let field = Self.formField(error) { return .invalid(field: field, message: error.text(texts)) }
            return .refused(message: error.text(texts))
        }
    }

    /// Runs one change of `c`: refuses offline at once, applies the answer, and on 412 or 404
    /// loads the latest so the screen shows it. With `formFields`, a refusal of one of the Edit
    /// form's fields says which (``ReturnsActionOutcome/invalid(field:message:)``).
    private func run(_ c: ReturnsCase, done: String, formFields: Bool = false, _ request: (ReturnsAPI) async throws -> ReturnsCaseDetail) async -> ReturnsActionOutcome {
        guard account.isOnline else { return .refused(message: L10n.Thuis.needsInternet) }
        do {
            let detail = try await request(api)
            store.apply(detail)
            store.changed(caseIDs: [c.id])
            return .done(message: done)
        } catch let failure as ReturnsFailure {
            return await failed(failure, caseID: c.id, formFields: formFields)
        } catch {
            return await failed(ReturnsAPI.failure(for: error), caseID: c.id, formFields: formFields)
        }
    }

    private func failed(_ failure: ReturnsFailure, caseID: String, formFields: Bool = false) async -> ReturnsActionOutcome {
        if failure.isPreconditionFailed {
            await store.refreshCase(caseID)
            return .changed(message: failure.text(texts))
        }
        if failure.isNotFound {
            await store.refreshCase(caseID)
            return .gone(message: L10n.Returns.Detail.gone)
        }
        if failure.status == 403 { Task { await account.refreshMe() } }
        if formFields, let field = Self.formField(failure) { return .invalid(field: field, message: failure.text(texts)) }
        return .refused(message: failure.text(texts))
    }

    /// The form field a 422 names in `params.field`, when the forms have it.
    nonisolated static func formField(_ failure: ReturnsFailure) -> ReturnsFormField? {
        guard let problem = failure.problem, problem.status == 422 else { return nil }
        return ReturnsFormField(problem)
    }
}
