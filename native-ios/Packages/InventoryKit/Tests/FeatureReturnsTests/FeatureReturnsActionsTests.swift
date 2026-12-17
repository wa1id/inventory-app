import AppCore
import Foundation
@testable import FeatureReturns
import Testing
import ThuisAPI

@MainActor
@Suite("Returns actions: If-Match, 412, changed fields only, the refund mark")
struct FeatureReturnsActionsTests {
    /// Dev Returns' own return as it was opened (`returns_case_update.empty`, v3: no note, €49.95,
    /// waiting). The recordings follow one another on the server: the refund mark (v4), its undo
    /// (v5), then the note and the new amount (v6).
    func ownCase(_ fixture: String = "returns_case_update.empty") throws -> ReturnsCase {
        try FeatureReturnsFixtures.detail(fixture)._case
    }

    @Test("the note and the amount: only what changed is sent, with If-Match; the store keeps the answer")
    func noteAndAmount() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.note_and_amount"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        let c = try ownCase()
        #expect(c.notes == nil)
        #expect(c.expectedAmountCents == 4995)

        var form = ReturnsCaseForm(c, format: ReturnsFormat(moneyLocale: Locale(identifier: "nl_BE")))
        #expect(form.refundAmount == "49,95")
        form.notes = "  Keep the box \n"
        form.refundAmount = "59,95"
        #expect(await actions.update(form) == .done(message: "Saved."))

        let sent = try #require(transport.sent("returns_case_update").first)
        #expect(sent.header("If-Match") == "\"3\"")
        #expect(sent.json["notes"] as? String == "Keep the box")
        #expect(sent.json["expected_amount_cents"] as? Int == 5995)
        #expect(sent.json["clear"] == nil)
        #expect(sent.json["refund_received"] == nil)
        #expect(store.value(c.id)?.version == 6)
        #expect(store.value(c.id)?.notes == "Keep the box")
    }

    @Test("an emptied field goes into clear; an untouched form sends {}")
    func clearAndUntouched() async throws {
        let edited = try ownCase("returns_case_update.note_and_amount")
        var form = ReturnsCaseForm(edited, format: ReturnsFormat())
        form.notes = " \n "
        form.refundAmount = ""
        let body = try form.body()
        #expect(body.notes == nil)
        #expect(body.expectedAmountCents == nil)
        #expect(body.clear == [.notes, .expectedAmountCents])

        for fixture in ["returns_case_update.empty", "returns_case_get.seed_winter_coat", "returns_case_get.seed_two_pages", "returns_case_get.seed_running_shoes"] {
            let c = try FeatureReturnsFixtures.detail(fixture)._case
            let untouched = ReturnsCaseForm(c, format: ReturnsFormat())
            #expect(try untouched.body() == Components.Schemas.ReturnsCaseUpdate(), "\(fixture)")
            #expect(!untouched.hasChanges(format: ReturnsFormat()))
        }

        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.empty"))
        let (_, actions, _) = try FeatureReturnsFixtures.store(transport)
        _ = await actions.update(ReturnsCaseForm(try ownCase(), format: ReturnsFormat()))
        let sent = try #require(transport.sent("returns_case_update").first)
        #expect(sent.body != nil)
        #expect(sent.json.isEmpty)

        var amount = ReturnsCaseForm(try ownCase(), format: ReturnsFormat())
        amount.refundAmount = "abc"
        #expect(throws: ReturnsInputError.amountInvalid) { try amount.body() }
        #expect(ReturnsInputError.amountInvalid.field == .refundAmount)
        #expect(ReturnsInputError.amountInvalid.text == "Type an amount like 59,95.")
        amount.refundAmount = "0"
        #expect(try amount.body().expectedAmountCents == 0)
    }

    @Test("refund received, then undo: the words, If-Match each time, the store holding the new version")
    func refundReceivedAndUndo() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.refund_received"), try .fixture("returns_case_update.refund_waiting"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        let c = try ownCase()

        #expect(await actions.setRefundReceived(c, true) == .done(message: "The refund is marked as received."))
        let mark = try #require(transport.sent("returns_case_update").first)
        #expect(mark.header("If-Match") == "\"3\"")
        #expect(mark.json.count == 1)
        #expect(mark.json["refund_received"] as? Bool == true)
        let received = try #require(store.value(c.id))
        #expect(received.version == 4)
        #expect(received.refundReceivedOn == "2026-12-18")

        #expect(await actions.setRefundReceived(received, false) == .done(message: "The refund is waiting again."))
        let undo = try #require(transport.sent("returns_case_update").last)
        #expect(undo.header("If-Match") == "\"4\"")
        #expect(undo.json["refund_received"] as? Bool == false)
        #expect(store.value(c.id)?.version == 5)
        #expect(store.value(c.id)?.refundReceivedOn == nil)
    }

    @Test("412 loads the latest and says so; nothing is sent again")
    func preconditionFailed() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.precondition_failed", status: .preconditionFailed))
        transport.answer("returns_case_get", with: try .fixture("returns_case_update.note_and_amount"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        let stale = try ownCase()

        #expect(await actions.setRefundReceived(stale, true) == .changed(message: "This changed on another device. Here is the latest."))
        #expect(transport.sent("returns_case_update").count == 1)
        #expect(store.value(stale.id)?.version == 6)
        #expect(store.value(stale.id)?.notes == "Keep the box")

        var form = ReturnsCaseForm(stale, format: ReturnsFormat())
        form.notes = "Stale"
        #expect(await actions.update(form) == .changed(message: "This changed on another device. Here is the latest."))
        #expect(transport.sent("returns_case_update").count == 2)
    }

    @Test("Edit saves against the case it opened on: a change made meanwhile is a 412, not overwritten")
    func editSavesAgainstTheCaseItOpenedOn() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.precondition_failed", status: .preconditionFailed))
        transport.answer("returns_case_get", with: try .fixture("returns_case_update.note_and_amount"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        let opened = try FeatureReturnsFixtures.detail("returns_case_update.empty")
        store.apply(opened)
        var form = ReturnsCaseForm(opened._case, format: ReturnsFormat())
        form.notes = "Keep the box"

        // While the sheet is open, another phone empties the amount and an event brings it.
        var newer = opened
        newer._case.version += 1
        newer._case.expectedAmountCents = nil
        store.apply(newer)
        #expect(store.value(opened._case.id)?.version == 4)

        let outcome = await actions.update(form)
        let sent = try #require(transport.sent("returns_case_update").first)
        #expect(sent.header("If-Match") == "\"3\"")
        #expect(sent.json["notes"] as? String == "Keep the box")
        #expect(sent.json["expected_amount_cents"] == nil, "the amount the form showed is not sent back")
        #expect(sent.json["clear"] == nil)
        #expect(outcome == .changed(message: "This changed on another device. Here is the latest."))
    }

    @Test("returns.too_long on the note lands on the note field")
    func tooLongOnNotes() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.too_long", status: .unprocessableContent))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        let c = try ownCase()
        var form = ReturnsCaseForm(c, format: ReturnsFormat())
        form.notes = String(repeating: "🧥", count: 1500)
        #expect(await actions.update(form) == .invalid(field: .notes, message: "That’s too long: at most 2000 characters."))
        #expect(store.value(c.id) == nil)

        // Each name the server gives a form field, and the console's limit.
        #expect(ReturnsFormField(server: "notes") == .notes)
        #expect(ReturnsFormField(server: "expected_amount_cents") == .refundAmount)
        #expect(ReturnsFormField(server: "title") == nil)
        #expect(ReturnsFormField(server: "after") == nil)
        #expect(Set(ReturnsFormField.allCases) == [.notes, .refundAmount])
        #expect(ReturnsFormField.notes.maxLength == 2000)
        #expect(ReturnsFormField.refundAmount.maxLength == nil)
        #expect(ReturnsFormField.notes.limited(String(repeating: "a", count: 2010)).count == 2000)
        #expect(ReturnsFormField.refundAmount.limited("59,95") == "59,95")
    }

    @Test("offline is worded and nothing is sent or changed")
    func offline() async throws {
        let transport = FeatureReturnsReplayTransport()
        let (store, actions, account) = try FeatureReturnsFixtures.store(transport)
        let c = try ownCase()
        account.isOnline = false
        #expect(await actions.setRefundReceived(c, true) == .refused(message: "Needs internet. Try again when you’re online."))
        var form = ReturnsCaseForm(c, format: ReturnsFormat())
        form.notes = "Box"
        #expect(await actions.update(form) == .refused(message: "Needs internet. Try again when you’re online."))
        #expect(await actions.delete(c) == .refused(message: "Needs internet. Try again when you’re online."))
        #expect(transport.sent.isEmpty)
        #expect(store.value(c.id) == nil)
    }

    @Test("delete, then undo restores with the deleted row's version")
    func deleteAndRestore() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_delete", with: .noContent)
        transport.answer("returns_case_restore", with: try .fixture("returns_case_restore.ok"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        // The return as it was before the delete (the restore answers version 5).
        var before = try FeatureReturnsFixtures.detail("returns_case_restore.ok")
        before._case.version = 3
        store.apply(before)
        let c = try #require(store.value(before._case.id))
        #expect(await actions.delete(c) == .done(message: "The return is deleted."))
        #expect(store.value(c.id) == nil)
        #expect(transport.sent("returns_case_delete").first?.header("If-Match") == "\"3\"")
        #expect(await actions.restore(c).succeeded)
        #expect(transport.sent("returns_case_restore").first?.header("If-Match") == "\"4\"")
        #expect(store.value(c.id)?.version == 5)
    }
}
