import AppCore
import Foundation
@testable import FeatureReturns
import LabelEditor
import Testing
import ThuisAPI

@MainActor
@Suite("Returns actions: If-Match, 412, changed fields only, receipts")
struct FeatureReturnsActionsTests {
    /// The own case as it was before each action was recorded (`returns_case_update.ok`, v2).
    func ownCase(_ fixture: String = "returns_case_update.ok") throws -> ReturnsCase {
        try FeatureReturnsFixtures.detail(fixture)._case
    }

    @Test("every action sends If-Match with the version shown and keeps the answer")
    func ifMatch() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_refund", with: try .fixture("returns_case_refund.partial"))
        transport.answer("returns_case_dispute", with: try .fixture("returns_case_dispute.ok"))
        transport.answer("returns_case_cancel", with: try .fixture("returns_case_cancel.ok"))
        transport.answer("returns_case_reopen", with: try .fixture("returns_case_reopen.ok"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)

        let dropped = try ownCase("returns_case_drop_off.with_receipt")
        let refund = await actions.refund(dropped, amountCents: 2000, day: nil)
        #expect(refund == .done(message: "The money is noted."))
        #expect(transport.sent("returns_case_refund").first?.header("If-Match") == "\"3\"")
        #expect(store.value(dropped.id)?.status == .partlyRefunded)

        let partly = try #require(store.value(dropped.id))
        _ = await actions.dispute(partly, note: "  Only 20 euros came back ")
        let dispute = try #require(transport.sent("returns_case_dispute").first)
        #expect(dispute.header("If-Match") == "\"4\"")
        #expect(dispute.json["note"] as? String == "Only 20 euros came back")

        let second = try FeatureReturnsFixtures.detail("returns_case_create.second")._case
        _ = await actions.cancel(second, note: "")
        #expect(transport.sent("returns_case_cancel").first?.json.isEmpty == true)
        let cancelled = try #require(store.value(second.id))
        #expect(cancelled.status == .cancelled)
        _ = await actions.reopen(cancelled)
        #expect(transport.sent("returns_case_reopen").first?.header("If-Match") == "\"2\"")
    }

    @Test("412 loads the latest and says so; nothing is sent again")
    func preconditionFailed() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.precondition_failed", status: .preconditionFailed))
        transport.answer("returns_case_get", with: try .fixture("returns_case_update.ok"))
        transport.answer("returns_case_timeline", with: try .fixture("returns_case_timeline.own"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        let stale = try FeatureReturnsFixtures.detail("returns_case_create.created")._case
        var form = ReturnsCaseForm(stale, format: ReturnsFormat())
        form.title = "Stale"

        let outcome = await actions.update(form)
        #expect(outcome == .changed(message: "This changed on another device. Here is the latest."))
        #expect(transport.sent("returns_case_update").count == 1)
        #expect(store.value(stale.id)?.version == 2)
        #expect(store.value(stale.id)?.title == "Blue desk lamp")
    }

    @Test("Edit saves against the case it opened on: a change made meanwhile is a 412, not overwritten")
    func editSavesAgainstTheCaseItOpenedOn() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.precondition_failed", status: .preconditionFailed))
        transport.answer("returns_case_get", with: try .fixture("returns_case_update.ok"))
        transport.answer("returns_case_timeline", with: try .fixture("returns_case_timeline.own"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        let opened = try FeatureReturnsFixtures.detail("returns_case_create.created")
        store.apply(opened)
        #expect(opened._case.trackingNumber == nil)
        var form = ReturnsCaseForm(opened._case, format: ReturnsFormat())
        form.notes = "Keep the box"

        // While the sheet is open, another phone adds a tracking number and an event brings it.
        var newer = opened
        newer._case.version += 1
        newer._case.trackingNumber = "3SABCD1234567"
        store.apply(newer)
        #expect(store.value(opened._case.id)?.version == 2)

        let outcome = await actions.update(form)
        let sent = try #require(transport.sent("returns_case_update").first)
        #expect(sent.header("If-Match") == "\"1\"")
        #expect(sent.json["notes"] as? String == "Keep the box")
        #expect(sent.json["clear"] == nil, "the tracking number the form never showed is not cleared")
        #expect(outcome == .changed(message: "This changed on another device. Here is the latest."))
    }

    @Test("saving an untouched Edit form sends {}")
    func untouchedEdit() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try .fixture("returns_case_update.empty"))
        let (_, actions, _) = try FeatureReturnsFixtures.store(transport)
        for fixture in ["returns_case_update.ok", "returns_case_get.seed_phone_case", "returns_case_get.seed_headphones", "returns_case_get.seed_winter_coat"] {
            let c = try FeatureReturnsFixtures.detail(fixture)._case
            let form = ReturnsCaseForm(c, format: ReturnsFormat())
            let body = try form.body()
            #expect(body == Components.Schemas.ReturnsCaseUpdate(), "\(fixture)")
        }
        let c = try ownCase()
        _ = await actions.update(ReturnsCaseForm(c, format: ReturnsFormat()))
        let sent = try #require(transport.sent("returns_case_update").first)
        #expect(sent.body != nil)
        #expect(sent.json.isEmpty)
    }

    @Test("drop_off_by is sent only when the person changed it; emptied fields go in clear")
    func changedFieldsOnly() throws {
        let phone = try FeatureReturnsFixtures.detail("returns_case_get.seed_phone_case")._case
        #expect(phone.dropOffBy == "2026-12-15")
        var form = ReturnsCaseForm(phone, format: ReturnsFormat())
        form.title = "Phone case, blue"
        form.orderRef = "  "
        var body = try form.body()
        #expect(body.title == "Phone case, blue")
        #expect(body.dropOffBy == nil)
        #expect(body.clear == (phone.orderRef == nil ? nil : [.orderRef]))

        form.dropOffBy = try #require(ReturnsDay("2026-12-20"))
        body = try form.body()
        #expect(body.dropOffBy == "2026-12-20")

        form.hasDropOffBy = false
        body = try form.body()
        #expect(body.dropOffBy == nil)
        #expect(body.clear?.contains(.dropOffBy) == true)

        var amount = ReturnsCaseForm(phone, format: ReturnsFormat())
        amount.expectedAmount = "19,99"
        #expect(try amount.body().expectedAmountCents == 1999)
        amount.expectedAmount = "abc"
        #expect(throws: ReturnsInputError.amountInvalid) { try amount.body() }
    }

    @Test("a refused field is named, so Edit and \"Without a label\" show the words under it")
    func refusedFieldIsNamed() async throws {
        func tooLong(_ field: String, max: Int) throws -> FeatureReturnsAnswer {
            let problem: [String: Any] = [
                "type": "about:blank", "title": "Invalid", "status": 422, "code": "invalid",
                "detail": "\(field) must be at most \(max) characters", "reason": "returns.too_long",
                "params": ["field": field, "max": "\(max)"],
            ]
            return .json(try JSONSerialization.data(withJSONObject: problem), status: .unprocessableContent)
        }
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_update", with: try tooLong("order_ref", max: 80))
        transport.answer("returns_case_create", with: try tooLong("notes", max: 2000))
        let (_, actions, _) = try FeatureReturnsFixtures.store(transport)

        var form = ReturnsCaseForm(try ownCase(), format: ReturnsFormat())
        form.orderRef = String(repeating: "7", count: 81)
        #expect(await actions.update(form) == .invalid(field: .orderRef, message: "That’s too long: at most 80 characters."))
        var newCase = ReturnsNewCaseForm()
        newCase.title = "Blue lamp"
        newCase.notes = "Box"
        #expect(await actions.create(newCase, spaceID: FeatureReturnsFixtures.personalSpace) == .invalid(field: .notes, message: "That’s too long: at most 2000 characters."))

        // Each name the server gives a form field, and the console's limits.
        let names: [String: ReturnsFormField] = [
            "title": .title, "shop_name": .shop, "shop": .shop, "order_ref": .orderRef, "tracking_number": .trackingNumber,
            "carrier": .carrier, "expected_amount_cents": .expectedAmount, "requested_on": .requestedOn, "drop_off_by": .dropOffBy,
            "refund_days": .refundDays, "dropped_off_on": .droppedOffOn, "refunded_on": .refundedOn, "notes": .notes,
        ]
        for (name, field) in names { #expect(ReturnsFormField(server: name) == field, "\(name)") }
        #expect(Set(names.values) == Set(ReturnsFormField.allCases))
        #expect(ReturnsFormField(server: "receipt_file_id") == nil)
        #expect(ReturnsFormField.title.maxLength == 120)
        #expect(ReturnsFormField.shop.maxLength == 80)
        #expect(ReturnsFormField.orderRef.maxLength == 80)
        #expect(ReturnsFormField.trackingNumber.maxLength == 60)
        #expect(ReturnsFormField.notes.maxLength == 2000)
        #expect(ReturnsFormField.orderRef.limited(String(repeating: "7", count: 95)).count == 80)
        #expect(ReturnsFormField.carrier.limited("bpost") == "bpost")
    }

    @Test("drop-off and refund days are not sent when left at today")
    func dateDefaultsNotSent() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_drop_off", with: try .fixture("returns_case_drop_off.with_receipt"))
        transport.answer("returns_case_refund", with: try .fixture("returns_case_refund.partial"))
        let (_, actions, _) = try FeatureReturnsFixtures.store(transport)
        let c = try ownCase()
        _ = await actions.dropOff(c, day: nil, receipt: nil)
        #expect(transport.sent("returns_case_drop_off").first?.json.isEmpty == true)
        _ = await actions.refund(try ownCase("returns_case_drop_off.with_receipt"), amountCents: 2000, day: nil)
        let refund = try #require(transport.sent("returns_case_refund").first?.json)
        #expect(refund["refunded_on"] == nil)
        #expect(refund["amount_cents"] as? Int == 2000)

        _ = await actions.dropOff(c, day: ReturnsDay("2026-12-13"), receipt: nil)
        #expect(transport.sent("returns_case_drop_off").last?.json["dropped_off_on"] as? String == "2026-12-13")
    }

    @Test("each receipt is a fresh upload in the case's space, right before it is used")
    func receiptUploadedPerUse() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("platform_files_upload", with: try .fixture("platform_files_upload.created", status: .created), try .fixture("platform_files_upload.second", status: .created))
        transport.answer("returns_case_drop_off", with: try .fixture("returns_case_drop_off.with_receipt"))
        transport.answer("returns_case_receipt_set", with: try .fixture("returns_case_receipt_set.ok"))
        let (_, actions, _) = try FeatureReturnsFixtures.store(transport)
        let receipt = LabelUpload(data: Data([0xFF, 0xD8, 0xFF, 0xE0]), fileName: "Receipt bpost.jpg", mediaType: "image/jpeg")

        _ = await actions.dropOff(try ownCase(), day: nil, receipt: receipt)
        let second = try FeatureReturnsFixtures.detail("returns_case_create.second")._case
        _ = await actions.setReceipt(second, upload: receipt)

        let uploads = transport.sent("platform_files_upload")
        #expect(uploads.count == 2)
        #expect(uploads.allSatisfy { $0.query.contains("space_id=\(FeatureReturnsFixtures.personalSpace)") })
        #expect(uploads.first?.header("X-File-Name") == "Receipt%20bpost.jpg")
        let first = try FeatureReturnsFixtures.decode(Components.Schemas.FileRecord.self, "platform_files_upload.created").id
        let fresh = try FeatureReturnsFixtures.decode(Components.Schemas.FileRecord.self, "platform_files_upload.second").id
        #expect(first != fresh)
        #expect(transport.sent("returns_case_drop_off").first?.json["receipt_file_id"] as? String == first)
        #expect(transport.sent("returns_case_receipt_set").first?.json["file_id"] as? String == fresh)
    }

    @Test("receipt_in_use says to add a new photo, for drop-off and PUT /receipt alike")
    func receiptInUse() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("platform_files_upload", with: try .fixture("platform_files_upload.created", status: .created))
        transport.answer("returns_case_drop_off", with: try .fixture("returns_case_drop_off.receipt_in_use", status: .unprocessableContent))
        transport.answer("returns_case_receipt_set", with: try .fixture("returns_case_receipt_set.receipt_in_use", status: .unprocessableContent))
        let (_, actions, _) = try FeatureReturnsFixtures.store(transport)
        let receipt = LabelUpload(data: Data([0xFF, 0xD8, 0xFF]), fileName: "r.jpg", mediaType: "image/jpeg")
        let c = try FeatureReturnsFixtures.detail("returns_case_create.second")._case
        #expect(await actions.dropOff(c, day: nil, receipt: receipt) == .refused(message: "That receipt is already used. Add a new photo of it."))
        #expect(await actions.setReceipt(c, upload: receipt) == .refused(message: "That receipt is already used. Add a new photo of it."))
    }

    @Test("state refusals and offline are worded, nothing changes")
    func refusals() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_dispute", with: try .fixture("returns_case_dispute.drop_off_first", status: .conflict))
        transport.answer("returns_case_drop_off", with: try .fixture("returns_case_drop_off.day_in_future", status: .unprocessableContent))
        let (store, actions, account) = try FeatureReturnsFixtures.store(transport)
        let c = try FeatureReturnsFixtures.detail("returns_case_create.second")._case
        #expect(await actions.dispute(c, note: "") == .refused(message: "Drop the parcel off before disputing the refund."))
        #expect(await actions.dropOff(c, day: ReturnsDay("2026-12-20"), receipt: nil) == .refused(message: "That day hasn’t come yet. Pick today or an earlier day."))
        account.isOnline = false
        #expect(await actions.reopen(c) == .refused(message: "Needs internet. Try again when you’re online."))
        #expect(transport.sent("returns_case_reopen").isEmpty)
        #expect(store.value(c.id) == nil)
    }

    @Test("delete, then undo restores with the deleted row's version")
    func deleteAndRestore() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_delete", with: .noContent)
        transport.answer("returns_case_restore", with: try .fixture("returns_case_restore.ok"))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        var c = try FeatureReturnsFixtures.detail("returns_case_reopen.ok")._case
        store.apply(try FeatureReturnsFixtures.detail("returns_case_reopen.ok"))
        c = try #require(store.value(c.id))
        #expect(await actions.delete(c) == .done(message: "The return is deleted."))
        #expect(store.value(c.id) == nil)
        #expect(transport.sent("returns_case_delete").first?.header("If-Match") == "\"3\"")
        #expect(await actions.restore(c).succeeded)
        #expect(transport.sent("returns_case_restore").first?.header("If-Match") == "\"4\"")
        #expect(store.value(c.id) != nil)
    }

    @Test("a new return without a label sends only what was typed")
    func create() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_create", with: try .fixture("returns_case_create.created", status: .created))
        let (store, actions, _) = try FeatureReturnsFixtures.store(transport)
        var form = ReturnsNewCaseForm()
        #expect(await actions.create(form, spaceID: FeatureReturnsFixtures.personalSpace) == .invalid(field: .title, message: "Give the return a name."))
        form.title = " Blue lamp "
        form.shopName = "Fnac"
        form.expectedAmount = "49,95"
        let result = await actions.create(form, spaceID: FeatureReturnsFixtures.personalSpace)
        guard case .created(let id) = result else { Issue.record("not created: \(result)"); return }
        #expect(store.value(id)?.title == "Blue lamp")
        let body = try #require(transport.sent("returns_case_create").first?.json)
        #expect(body["title"] as? String == "Blue lamp")
        #expect(body["expected_amount_cents"] as? Int == 4995)
        #expect(body["requested_on"] == nil)
        #expect(body["drop_off_by"] == nil)
        #expect(body["order_ref"] == nil)
    }
}
