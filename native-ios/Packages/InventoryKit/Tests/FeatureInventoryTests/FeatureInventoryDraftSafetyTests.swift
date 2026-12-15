import AppCore
@testable import FeatureInventory
import Foundation
import HTTPTypes
import InventoryCore
import Testing

/// Drafts that must never be lost or block the queue (cache-and-sync.md, "Drafts"): another photo
/// for a draft, a photo file that went missing, refusals that are not about the draft, a session
/// that ended, a draft's id after it was sent, and the network coming back.
@MainActor
@Suite struct FeatureInventoryDraftSafetyTests {
    typealias F = FeatureInventoryFixtures

    /// A photo's full file and thumbnail with recognisable bytes.
    private func photo(_ harness: FeatureInventoryHarness, _ name: String, marker: UInt8) throws -> ItemPhotoInput {
        let full = harness.directory.appending(path: "\(name)-full.webp")
        let thumb = harness.directory.appending(path: "\(name)-thumb.webp")
        try Data([0x52, 0x49, 0x46, 0x46, marker, 0xF1]).write(to: full)
        try Data([0x52, 0x49, 0x46, 0x46, marker, 0xF2]).write(to: thumb)
        return ItemPhotoInput(uri: full.absoluteString, thumbUri: thumb.absoluteString, width: 800, height: 600, byteSize: 6)
    }

    // MARK: Another photo (DATA-1)

    @Test func anotherPhotoForADraftReplacesItsOwnCopyAndTheNewOneIsSent() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        // Offline: the item is a draft with the first photo copied into the store.
        let item = try await harness.repositories.items.create(ItemDraft(containerId: F.chest, name: "Saw", photo: photo(harness, "a", marker: 0x01)))
        let before = try #require(try harness.drafts.draft(item.id))
        let oldFull = harness.drafts.photoURL(try #require(before.photoFile))
        #expect(try await harness.repositories.items.getPhotos(item.id).first?.uri == oldFull.absoluteString)

        let updated = try await harness.repositories.items.update(item.id, UpdateItemInput(photo: .set(photo(harness, "b", marker: 0x02))))
        #expect(updated != nil)
        let after = try #require(try harness.drafts.draft(item.id))
        let newFull = try #require(after.photoFile)
        #expect(newFull != before.photoFile)
        #expect(!FileManager.default.fileExists(atPath: oldFull.path))
        #expect(FileManager.default.fileExists(atPath: harness.drafts.photoURL(newFull).path))
        #expect(try Data(contentsOf: harness.drafts.photoURL(newFull)) == Data([0x52, 0x49, 0x46, 0x46, 0x02, 0xF1]))

        // Online: the item, then the new photo.
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        harness.transport.answer("inventory_photo_create", with: [.fixture("inventory_photo_create.created", .created)])
        harness.transport.answer("inventory_photo_thumbnail_put", with: [.fixture("inventory_photo_thumbnail_put.ok")])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        await harness.feature.sender?.sendAll()
        let upload = try #require(harness.transport.sent("inventory_photo_create").first)
        #expect(upload.body.range(of: Data([0x52, 0x49, 0x46, 0x46, 0x02, 0xF1])) != nil)
        #expect(upload.body.range(of: Data([0x52, 0x49, 0x46, 0x46, 0x01, 0xF1])) == nil)
        #expect(try harness.drafts.all().isEmpty)
    }

    @Test func anotherPhotoWhileTheDraftsPhotoIsOnItsWayReplacesThatOne() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        // The item reaches the server; its photo does not (yet).
        let item = try await harness.repositories.items.create(ItemDraft(containerId: F.chest, name: "Cordless drill", photo: photo(harness, "a", marker: 0x01)))
        #expect(item.id == F.drill)
        await harness.feature.sender?.sendAll()
        let pending = try #require(try harness.drafts.all().first)
        #expect(pending.itemID == F.drill)
        #expect(pending.photoID == nil)
        let oldFull = harness.drafts.photoURL(try #require(pending.photoFile))

        _ = try await harness.repositories.items.update(F.drill, UpdateItemInput(photo: .set(photo(harness, "b", marker: 0x02))))
        let after = try #require(try harness.drafts.all().first)
        #expect(after.photoFile != pending.photoFile)
        #expect(after.photoKey != pending.photoKey)
        #expect(!FileManager.default.fileExists(atPath: oldFull.path))
        // Not uploaded beside the draft's: the draft sends the new one.
        harness.transport.answer("inventory_photo_create", with: [.fixture("inventory_photo_create.created", .created)])
        harness.transport.answer("inventory_photo_thumbnail_put", with: [.fixture("inventory_photo_thumbnail_put.ok")])
        await harness.feature.sender?.sendAll()
        let last = try #require(harness.transport.sent("inventory_photo_create").last)
        #expect(last.body.range(of: Data([0x52, 0x49, 0x46, 0x46, 0x02, 0xF1])) != nil)
        #expect(try harness.drafts.all().isEmpty)
    }

    @Test func aDraftWhosePhotoIsGoneDoesNotHoldBackTheOthers() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let first = try harness.drafts.add(
            spaceID: F.personal, containerID: F.chest,
            input: ItemDraft(containerId: F.chest, name: "A", photo: photo(harness, "a", marker: 0x01)), now: 1
        )
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "B"), now: 2)
        try FileManager.default.removeItem(at: harness.drafts.photoURL(try #require(first.photoFile)))
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        await harness.feature.sender?.sendAll()
        let names = try harness.transport.sent("inventory_item_create").map { try harness.json($0)["name"] as? String }
        #expect(names == ["A", "B"])
        #expect(harness.transport.sent("inventory_photo_create").isEmpty)
        #expect(try harness.drafts.all().isEmpty)
    }

    // MARK: Refusals and the session (DATA-2)

    @Test(arguments: [
        (HTTPResponse.Status.unauthorized, 401, "unauthenticated"),
        (HTTPResponse.Status.tooManyRequests, 429, "too_many_requests"),
        (HTTPResponse.Status.serviceUnavailable, 503, "unavailable"),
        (HTTPResponse.Status.badGateway, 502, "unavailable"),
    ])
    func anAnswerThatIsNotAboutTheDraftLeavesEveryDraftWaiting(_ status: HTTPResponse.Status, _ code: Int, _ name: String) async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "A"), now: 1)
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "B"), now: 2)
        harness.transport.answer("inventory_item_create", with: [.problem(status, F.problem(status: code, code: name))])
        await harness.feature.sender?.sendAll()
        let drafts = try harness.drafts.all()
        #expect(drafts.map(\.state) == [.waiting, .waiting])
        #expect(drafts.allSatisfy { $0.refusal == nil })
        // The pass stopped at the first: the second waits behind it.
        #expect(harness.transport.sent("inventory_item_create").count == 1)
        #expect(harness.feature.unsentCount() == 2)
    }

    @Test func aStoppedSessionSendsAndSyncsNothing() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "A"), now: 1)
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        let pulls = harness.transport.sent("inventory_sync_pull").count
        harness.feature.stop()
        // A foreground after the 401 (the scope is gone, but a late call must do nothing).
        await harness.feature.start()
        await harness.feature.sender?.stop()
        await harness.feature.sender?.sendAll()
        await #expect(throws: CancellationError.self) { try await harness.feature.engine.sync(.foreground) }
        #expect(harness.transport.sent("inventory_item_create").isEmpty)
        #expect(harness.transport.sent("inventory_sync_pull").count == pulls)
        // The draft stays for the next sign-in.
        #expect(harness.feature.unsentCount() == 1)
    }

    // MARK: Refused online, Send anyway (DATA-3)

    @Test func anOnlineCreateTheServerRefusesIsNotReportedAsSaved() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_item_create", with: [.problem(.forbidden, F.problem(status: 403, code: "forbidden"))])
        do {
            _ = try await harness.repositories.items.create(ItemDraft(containerId: F.chest, name: "Saw"))
            Issue.record("expected the refusal")
        } catch let refusal as InventoryRefusal {
            #expect(refusal.problem.status == 403)
            #expect(!refusal.text.isEmpty)
        }
        #expect(try harness.drafts.all().isEmpty)
    }

    @Test func sendAnywayGoesWithANewKeyAndTryAgainWithTheSame() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let checked = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "A"), now: 1)
        harness.transport.answer("inventory_item_create", with: [
            .problem(.unprocessableContent, try F.text("inventory_item_create.key_reused")),
        ])
        await harness.feature.sender?.sendAll()
        #expect(try harness.drafts.draft(checked.id)?.state == .check)
        #expect(try await harness.repositories.items.getById(checked.id)?.draft == .check)

        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        try await harness.repositories.items.retryDraft(checked.id)
        await harness.feature.sender?.sendAll()
        let keys = harness.transport.sent("inventory_item_create").map { harness.headers($0, "Idempotency-Key") }
        #expect(keys.count == 2)
        #expect(keys[0] != keys[1])
        #expect(try harness.drafts.all().isEmpty)
    }

    // MARK: A sent draft's id (DATA-4)

    @Test func aSentDraftsIdStillReadsAndEditsTheServersItem() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let draft = try await harness.repositories.items.create(ItemDraft(containerId: F.chest, name: "Cordless drill"))
        #expect(draft.id != F.drill)
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        await harness.feature.sender?.sendAll()
        #expect(try harness.drafts.all().isEmpty)

        let found = try #require(try await harness.repositories.items.getById(draft.id))
        #expect(found.item.id == F.drill)
        harness.transport.answer("inventory_item_update", with: [.fixture("inventory_item_update.ok")])
        let saved = try await harness.repositories.items.update(draft.id, UpdateItemInput(name: "Cordless drill 18V"))
        #expect(saved?.id == F.drill)
        let request = try #require(harness.transport.sent("inventory_item_update").first)
        #expect(request.request.path?.contains(F.drill) == true)
    }

    // MARK: No folder for drafts (DATA-8)

    @Test func withoutAPersonalFolderANewItemIsRefusedInWords() async throws {
        let harness = try FeatureInventoryHarness()
        // The person's folder could not be made: no drafts at all, never a shared temporary one.
        let dependencies = ThuisDependencies(
            config: F.config, client: harness.client, cache: harness.cache, problemTexts: ProblemTexts.thuis(language: "en"),
            account: harness.account, localDataDirectory: nil
        )
        let feature = InventoryFeature(dependencies: dependencies, photoDirectory: harness.directory.appending(path: "photos"))
        #expect(feature.drafts == nil)
        try await harness.syncFull()
        let error = await #expect(throws: InventoryDraftsUnavailable.self) {
            _ = try await feature.repositories.items.create(ItemDraft(containerId: F.chest, name: "Saw"))
        }
        let copy = try #require(error).describe(context: .save, subject: .item)
        #expect(copy.body == "There’s no room on this phone to keep new items. Free up some space, then open Thuis again.")
        #expect(harness.transport.sent("inventory_item_create").isEmpty)
    }

    // MARK: Back online (RELEASE-4)

    @Test func backOnlineTheWaitingDraftsGoWithoutLeavingTheApp() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        await harness.feature.start()
        harness.account.isOnline = false
        _ = try await harness.repositories.items.create(ItemDraft(containerId: F.chest, name: "Saw"))
        #expect(harness.feature.unsentCount() == 1)
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        harness.account.isOnline = true
        for _ in 0..<200 where harness.feature.unsentCount() > 0 {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(harness.feature.unsentCount() == 0)
    }
}
