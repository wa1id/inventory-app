import AppCore
@testable import FeatureInventory
import Foundation
import GRDB
import InventoryCore
import Testing
import ThuisAPI

/// Reads over the cache per selection, rights, search and QR (inventory.md, "The port").
@MainActor
@Suite struct FeatureInventoryReadTests {
    typealias F = FeatureInventoryFixtures

    @Test func readsFollowTheSelectionAndHideTombstones() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let repositories = harness.repositories
        let garage = try #require(try await repositories.spaces.listWithCounts().first { $0.space.id == F.garage })
        #expect(garage.containerCount == 1)
        #expect(garage.itemCount == 2)
        #expect(garage.space.thuisSpaceId == F.personal)
        let chest = try await repositories.items.listByContainer(F.chest).map(\.item.name)
        #expect(Set(chest) == ["Cordless drill", "Screws"])
        harness.account.selection = .space(id: F.house)
        #expect(try await repositories.items.listByContainer(F.chest).isEmpty)
        #expect(try await repositories.items.countAll() == 2)
    }

    @Test func theDropZoneCoversTheWritableSpacesUnderOneId() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let unsorted = try await harness.repositories.items.listUnsorted()
        #expect(unsorted.map(\.id) == [F.snap])
        #expect(unsorted.first?.containerId == DropZone.containerId)
        #expect(unsorted.first?.spaceId == DropZone.spaceId)
        #expect(try await harness.repositories.items.countUnsorted() == 1)
        let dropZone = try #require(try await harness.repositories.containers.getWithCounts(DropZone.containerId))
        #expect(dropZone.container.id == DropZone.containerId)
        #expect(dropZone.itemCount == 1)
        // The drop zone is never a place in the list, nor a picker target.
        #expect(try await harness.repositories.spaces.listWithCounts().allSatisfy { $0.space.id != DropZone.spaceId })
        #expect(try await harness.repositories.containers.listAllWithSpace().allSatisfy { $0.container.id != DropZone.containerId })
    }

    @Test func aViewerSeesEverythingButIsOfferedNoWrite() async throws {
        let harness = try FeatureInventoryHarness(me: try F.me(role: .viewer, in: F.house))
        try await harness.syncFull()
        // House's Kitchen still shows; its drop zone and its containers are not offered.
        #expect(try await harness.repositories.spaces.listWithCounts().contains { $0.space.id == F.kitchen })
        #expect(try await harness.repositories.items.listUnsorted().isEmpty)
        let pickable = try await harness.repositories.containers.listAllWithSpace().map(\.container.id)
        #expect(pickable == [F.chest])
        #expect(!harness.feature.visibility.mayWrite(in: F.house))
        #expect(harness.feature.visibility.mayWrite(in: F.personal))
    }

    @Test func searchRunsOverTheCacheOffline() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_sync_pull", with: [.failure])
        let results = try await harness.repositories.search.search("drill")
        let names = results.items.map(\.item.item.name)
        #expect(names.first == "Cordless drill")
        // Scissors carry the tag "drill" (in House).
        #expect(names.contains("Scissors"))
        #expect(results.items.first?.matchKind == .direct)
        let places = try await harness.repositories.search.search("garage")
        #expect(places.locations.map(\.title) == ["Garage"])
        let vocabulary = try await harness.repositories.search.vocabulary()
        #expect(vocabulary.counts["drill"] != nil)
    }

    @Test func photosReadAsServerFiles() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let drill = try #require(try await harness.repositories.items.getById(F.drill))
        let uri = try #require(drill.photoUri)
        let ref = try #require(InventoryPhotoRef(uri: uri))
        #expect(ref.sha256?.count == 64)
        #expect(drill.photoThumbUri != nil)
        #expect(try await harness.repositories.items.getPhotos(F.drill).count == 1)
    }

    @Test func aScanResolvesFromTheCacheOffline() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let outcome = try await harness.repositories.qr.resolveScan("inventory://c/\(F.token)")
        guard case .bound(let container, let token) = outcome else {
            Issue.record("expected a bound label, got \(outcome)")
            return
        }
        #expect(container.id == F.chest)
        #expect(token == F.token)
        #expect(harness.transport.sent("inventory_qr_resolve").isEmpty)
        // An unknown label needs the server; offline it is refused with the offline words.
        await #expect(throws: InventoryOffline.self) {
            _ = try await harness.repositories.qr.resolveScan("inventory://c/\(String(repeating: "0", count: 31))1")
        }
        #expect(try await harness.repositories.qr.resolveScan("hello") == .invalid(raw: "hello"))
    }

    @Test func anUnknownLabelAsksTheServerOnline() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_qr_resolve", with: [.fixture("inventory_qr_resolve.unknown")])
        let token = "\(String(repeating: "0", count: 31))1"
        #expect(try await harness.repositories.qr.resolveScan("inventory://c/\(token)") == .unknown(token: token))
    }
}

/// Writes: If-Match, only what changed, 412 and 404 (api-client.md, "Edits"; cache-and-sync.md,
/// "Conflicts").
@MainActor
@Suite struct FeatureInventoryWriteTests {
    typealias F = FeatureInventoryFixtures

    @Test func anEditSendsIfMatchAndOnlyTheChangedFields() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_item_update", with: [.fixture("inventory_item_update.ok")])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        let current = try #require(try await harness.repositories.items.getById(F.drill))
        let saved = try await harness.repositories.items.update(F.drill, UpdateItemInput(
            name: "Cordless drill 18V", category: .set("Power tools"), quantity: 1, notes: .clear,
            tags: ["Bosch", "drill"], expectedUpdatedAt: current.item.updatedAt
        ))
        #expect(saved?.name == "Cordless drill 18V")
        let request = try #require(harness.transport.sent("inventory_item_update").first)
        #expect(harness.headers(request, "If-Match") == "\"1\"")
        let body = try harness.json(request)
        #expect(Set(body.keys) == ["name"])
        #expect(body["name"] as? String == "Cordless drill 18V")
    }

    @Test func anUntouchedFormSendsNothing() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let current = try #require(try await harness.repositories.items.getById(F.drill))
        _ = try await harness.repositories.items.update(F.drill, UpdateItemInput(
            name: current.item.name, category: .set(current.item.category ?? ""), quantity: current.item.quantity,
            notes: .clear, tags: current.tags, expectedUpdatedAt: current.item.updatedAt
        ))
        #expect(harness.transport.sent("inventory_item_update").isEmpty)
    }

    @Test func aChangedRowIsAConflictAndTheLatestIsCached() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_item_update", with: [
            .problem(.preconditionFailed, try F.text("inventory_item_update.precondition_failed")),
        ])
        harness.transport.answer("inventory_item_get", with: [.fixture("inventory_item_update.ok")])
        await #expect(throws: ConflictError.self) {
            _ = try await harness.repositories.items.update(F.drill, UpdateItemInput(name: "Mine"))
        }
        let latest = try #require(try await harness.repositories.items.getById(F.drill))
        #expect(latest.item.name == "Cordless drill 18V")
        // Never resent on the new version without the person seeing it.
        #expect(harness.transport.sent("inventory_item_update").count == 1)
    }

    @Test func aFormOpenedOnAnOlderRowIsAConflictWithoutARequest() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        await #expect(throws: ConflictError.self) {
            _ = try await harness.repositories.items.update(F.drill, UpdateItemInput(name: "Mine", expectedUpdatedAt: 1))
        }
        #expect(harness.transport.sent("inventory_item_update").isEmpty)
    }

    @Test func aGoneRowReadsAsGone() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_item_update", with: [.problem(.notFound, try F.text("inventory_item_get.not_found"))])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        #expect(try await harness.repositories.items.update(F.drill, UpdateItemInput(name: "Mine")) == nil)
        #expect(try await harness.repositories.items.getById(F.drill) == nil)
    }

    @Test func offlineEditsAreRefusedWithTheOfflineWords() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        do {
            _ = try await harness.repositories.items.update(F.drill, UpdateItemInput(name: "Mine"))
            Issue.record("expected the offline refusal")
        } catch {
            #expect(error is InventoryOffline)
            #expect(describeError(error, context: .save).kind == .offline)
        }
    }

    @Test func aMoveToTheDropZoneTargetsTheItemsOwnSpace() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_item_move", with: [.fixture("inventory_item_move.ok")])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        _ = try await harness.repositories.items.update(F.scissors, UpdateItemInput(containerId: F.chest))
        let request = try #require(harness.transport.sent("inventory_item_move").first)
        #expect(try harness.json(request)["container_id"] as? String == F.chest)
        #expect(harness.headers(request, "If-Match") == "\"1\"")
    }

    @Test func theDropZoneIsNeverChanged() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        await #expect(throws: InventoryError.systemRecord) {
            _ = try await harness.repositories.containers.update(DropZone.containerId, UpdateContainerInput(name: .set("x")))
        }
        await #expect(throws: InventoryError.systemRecord) {
            _ = try await harness.repositories.qr.createAndBind(DropZone.containerId)
        }
    }
}

/// cache-and-sync.md, "Drafts", with backend request 3 (the Idempotency-Key).
@MainActor
@Suite struct FeatureInventoryDraftTests {
    typealias F = FeatureInventoryFixtures

    @Test func anOnlineCreateSendsItsKeyAndReturnsTheServersItem() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        let item = try await harness.repositories.items.create(ItemDraft(containerId: F.chest, name: "Cordless drill", tags: ["drill"]))
        #expect(item.id == F.drill)
        let request = try #require(harness.transport.sent("inventory_item_create").first)
        let key = try #require(harness.headers(request, "Idempotency-Key"))
        #expect(UUID(uuidString: key) != nil)
        let body = try harness.json(request)
        #expect(body["container_id"] as? String == F.chest)
        #expect(body["space_id"] == nil)
        #expect(harness.drafts.unsentCount() == 0)
        #expect(try harness.drafts.all().isEmpty)
    }

    @Test func aQuickSnapGoesToTheSpacesDropZone() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.drop_zone", .created)])
        var draft = ItemDraft(containerId: DropZone.containerId)
        draft.thuisSpaceId = F.house
        _ = try await harness.repositories.items.create(draft)
        let body = try harness.json(try #require(harness.transport.sent("inventory_item_create").first))
        #expect(body["space_id"] as? String == F.house)
        #expect(body["container_id"] == nil)
    }

    @Test func offlineTheItemWaitsAsADraftAndIsSentLaterWithTheSameKey() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let item = try await harness.repositories.items.create(ItemDraft(containerId: F.chest, name: "Saw"))
        let listed = try await harness.repositories.items.listByContainer(F.chest)
        #expect(listed.first?.id == item.id)
        #expect(listed.first?.draft == .waiting)
        #expect(harness.feature.unsentCount() == 1)
        // Online again: the same key.
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        await harness.feature.sender?.sendAll()
        let keys = harness.transport.sent("inventory_item_create").map { harness.headers($0, "Idempotency-Key") }
        #expect(keys.count == 2)
        #expect(keys[0] == keys[1])
        #expect(harness.feature.unsentCount() == 0)
    }

    @Test func editingAWaitingDraftChangesWhatIsSent() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let item = try await harness.repositories.items.create(ItemDraft(containerId: DropZone.containerId))
        _ = try await harness.repositories.items.update(item.id, UpdateItemInput(name: "Hammer", category: .set("Tools")))
        let draft = try #require(try harness.drafts.draft(item.id))
        #expect(draft.name == "Hammer")
        #expect(draft.category == "Tools")
        #expect(try await harness.repositories.items.listUnsorted().contains { $0.id == item.id })
        #expect(try await harness.repositories.items.delete(item.id).deleted)
        #expect(try harness.drafts.all().isEmpty)
    }

    @Test func aRefusalMarksTheDraftAndTheNextOneStillGoes() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "A"), now: 1)
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "B"), now: 2)
        harness.transport.answer("inventory_item_create", with: [
            .problem(.forbidden, F.problem(status: 403, code: "forbidden")),
            .fixture("inventory_item_create.created", .created),
        ])
        await harness.feature.sender?.sendAll()
        let left = try harness.drafts.all()
        #expect(left.count == 1)
        #expect(left.first?.name == "A")
        #expect(left.first?.state == .refused)
        #expect(left.first?.refusal?.isEmpty == false)
        let names = try harness.transport.sent("inventory_item_create").map { try harness.json($0)["name"] as? String }
        #expect(names == ["A", "B"])
    }

    @Test func aReusedKeyStopsTheQueueForThePersonToLook() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "A"), now: 1)
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "B"), now: 2)
        harness.transport.answer("inventory_item_create", with: [
            .problem(.unprocessableContent, try F.text("inventory_item_create.key_reused")),
        ])
        await harness.feature.sender?.sendAll()
        let drafts = try harness.drafts.all()
        #expect(drafts.map(\.state) == [.check, .waiting])
        #expect(harness.transport.sent("inventory_item_create").count == 1)
        #expect(drafts.first?.status == .check)
    }

    @Test func thePhotoFollowsWithItsOwnKeyAndResumes() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let full = harness.directory.appending(path: "full.jpg")
        let thumb = harness.directory.appending(path: "thumb.jpg")
        try Data([0xFF, 0xD8, 0xFF, 0x01]).write(to: full)
        try Data([0xFF, 0xD8, 0xFF, 0x02]).write(to: thumb)
        let photo = ItemPhotoInput(uri: full.absoluteString, thumbUri: thumb.absoluteString, width: 800, height: 600, byteSize: 4)
        harness.transport.answer("inventory_item_create", with: [.fixture("inventory_item_create.created", .created)])
        // The photo's first answer is lost.
        harness.transport.answer("inventory_photo_create", with: [.failure, .fixture("inventory_photo_create.created", .created)])
        harness.transport.answer("inventory_photo_thumbnail_put", with: [.fixture("inventory_photo_thumbnail_put.ok")])
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        _ = try await harness.repositories.items.create(ItemDraft(containerId: F.chest, name: "Cordless drill", photo: photo))
        #expect(try harness.drafts.all().first?.itemID == F.drill)
        await harness.feature.sender?.sendAll()
        #expect(harness.transport.sent("inventory_item_create").count == 1)
        let photoKeys = harness.transport.sent("inventory_photo_create").map { harness.headers($0, "Idempotency-Key") }
        #expect(photoKeys.count == 2)
        #expect(photoKeys[0] == photoKeys[1])
        #expect(harness.transport.sent("inventory_photo_thumbnail_put").count == 1)
        #expect(try harness.drafts.all().isEmpty)
    }
}
