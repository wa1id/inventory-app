import AppCore
@testable import FeatureInventory
import Foundation
import GRDB
import InventoryCore
import Testing
import ThuisAPI

/// cache-and-sync.md, "The sync loop", rules 1 to 9, over recorded pages.
@MainActor
@Suite struct FeatureInventorySyncTests {
    typealias F = FeatureInventoryFixtures

    @Test func fullSyncAppliesEveryPageAndStoresTheCursorWithTheLast() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        #expect(try await harness.count("inventory_places") == 3)
        #expect(try await harness.count("inventory_items") == 4)
        #expect(try await harness.count("inventory_photos") == 1)
        #expect(try await harness.count("inventory_qr_bindings") == 1)
        let last = try F.page("inventory_sync_pull.full.p4")
        #expect(last.contains(try #require(try await harness.cursor())))
        // The first page asks with no cursor; the others only with their token.
        let requests = harness.transport.sent("inventory_sync_pull")
        #expect(requests.count == 4)
        #expect(harness.query(requests[0])["cursor"] == nil)
        #expect(harness.query(requests[0])["scope"] == nil)
        #expect(harness.query(requests[1])["page"] != nil)
        #expect(harness.revisions == 1)
    }

    @Test func aSyncThatStopsHalfWayKeepsTheOldCursorAndResumes() async throws {
        let harness = try FeatureInventoryHarness()
        harness.transport.answer("inventory_sync_pull", with: [F.fullPages[0], F.fullPages[1], .failure])
        await #expect(throws: (any Error).self) { try await harness.feature.engine.sync(.launch) }
        #expect(try await harness.cursor() == nil)
        #expect(try await harness.count("inventory_places") == 3)
        #expect(harness.revisions == 0)
        // Resumed from the old (absent) cursor: the replay is harmless.
        try await harness.syncFull()
        #expect(try await harness.count("inventory_items") == 4)
        #expect(try await harness.cursor() != nil)
    }

    @Test func incrementalChangesRenamesTombstonesAndMovesBetweenSpaces() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.incremental")])
        try await harness.feature.engine.sync(.event)
        let cursorQuery = harness.query(try #require(harness.transport.sent("inventory_sync_pull").last))
        #expect(cursorQuery["cursor"] != nil)
        let drill = try #require(try await harness.repositories.items.getById(F.drill))
        #expect(drill.item.name == "Cordless drill 18V")
        // A tombstone replaces the row and the screens hide it.
        #expect(try await harness.repositories.items.getById(F.screws) == nil)
        #expect(try await harness.count("inventory_items") == 4)
        // Scissors left House for the personal space: the row arrived with the new space before the
        // departure, so the departure (for House) leaves it alone.
        let scissors = try #require(try await harness.repositories.items.getById(F.scissors))
        #expect(scissors.thuisSpaceId == F.personal)
        #expect(scissors.containerId == F.chest)
    }

    @Test func aDepartureDeletesOnlyTheCopyThatLeft() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let departures = """
            [{"id":"d1","space_id":"\(F.personal)","entity":"item","entity_id":"\(F.drill)","entity_version":1,"created_at":"2026-12-14T22:53:00Z"},
             {"id":"d2","space_id":"\(F.house)","entity":"item","entity_id":"\(F.screws)","entity_version":5,"created_at":"2026-12-14T22:53:00Z"},
             {"id":"d3","space_id":"\(F.personal)","entity":"photo","entity_id":"nope","entity_version":9,"created_at":"2026-12-14T22:53:00Z"}]
            """
        let page = try F.page("inventory_sync_pull.empty") { page in
            page["departures"] = try? JSONSerialization.jsonObject(with: Data(departures.utf8))
            page["cursor"] = "c-next"
        }
        harness.transport.answer("inventory_sync_pull", with: [.ok(page)])
        try await harness.feature.engine.sync(.event)
        // Same space and not newer: gone. Another space: kept.
        #expect(try await harness.repositories.items.getById(F.drill) == nil)
        #expect(try await harness.repositories.items.getById(F.screws) != nil)
        #expect(try await harness.cursor() == "c-next")
    }

    @Test func anOlderVersionNeverReplacesANewerOne() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.incremental")])
        try await harness.feature.engine.sync(.event)
        // The full pages again (version 1 rows) change nothing that is at version 2.
        try await harness.syncFull()
        let drill = try #require(try await harness.repositories.items.getById(F.drill))
        #expect(drill.item.name == "Cordless drill 18V")
    }

    @Test func resetDropsEveryRowAndTheCursorButNotTheDrafts() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        _ = try harness.drafts.add(spaceID: F.house, containerID: nil, input: ItemDraft(containerId: DropZone.containerId), now: 1)
        let reset = try F.page("inventory_sync_pull.empty") { $0["reset"] = true; $0["cursor"] = "after-reset" }
        harness.transport.answer("inventory_sync_pull", with: [.ok(reset)])
        try await harness.feature.engine.sync(.reset)
        for table in InventoryCacheSchema.tables { #expect(try await harness.count(table) == 0) }
        #expect(try await harness.cursor() == "after-reset")
        #expect(harness.drafts.unsentCount() == 1)
    }

    @Test func droppedSpacesOnAMiddlePageGoAtOnce() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let middle = try F.page("inventory_sync_pull.full.p2") { page in
            page["dropped_space_ids"] = [F.house]
        }
        harness.transport.answer("inventory_sync_pull", with: [F.fullPages[0], .ok(middle), F.fullPages[2], F.fullPages[3]])
        try await harness.feature.engine.sync(.scopeChanged)
        let houseRows = try await harness.cache.writer.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM inventory_places WHERE space_id = ?", arguments: [F.house]) ?? 0
        }
        // Page 1 brought House's places, page 2 dropped them; later pages had none of House's places.
        #expect(houseRows == 0)
        #expect(try await harness.cursor() != nil)
    }

    @Test func oldTombstonesArePurged() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let old = epochMillis(Date().addingTimeInterval(-31 * 24 * 3600))
        try await harness.cache.writer.write { db in
            try db.execute(sql: "UPDATE inventory_items SET deleted_at = ? WHERE id = ?", arguments: [old, F.drill])
        }
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        try await harness.feature.engine.sync(.foreground)
        #expect(try await harness.count("inventory_items") == 3)
    }

    @Test func syncRestartStartsAgainFromTheStoredCursor() async throws {
        let harness = try FeatureInventoryHarness()
        let restart = FeatureInventoryAnswer.problem(.unprocessableContent, F.problem(status: 422, code: "invalid", reason: "inventory.sync_restart"))
        harness.transport.answer("inventory_sync_pull", with: [F.fullPages[0], restart] + F.fullPages)
        try await harness.feature.engine.sync(.launch)
        let requests = harness.transport.sent("inventory_sync_pull")
        #expect(requests.count == 6)
        // The third request is a first page again (no page token).
        #expect(harness.query(requests[2])["page"] == nil)
        #expect(try await harness.count("inventory_items") == 4)
    }

    @Test func forbiddenDropsTheCacheKeepsDraftsAndRefreshesMe() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "Saw"), now: 1)
        harness.transport.answer("inventory_sync_pull", with: [.problem(.forbidden, F.problem(status: 403, code: "forbidden"))])
        await #expect(throws: ThuisProblem.self) { try await harness.feature.engine.sync(.foreground) }
        for table in InventoryCacheSchema.tables { #expect(try await harness.count(table) == 0) }
        #expect(try await harness.cursor() == nil)
        #expect(harness.account.refreshes == 1)
        #expect(harness.drafts.unsentCount() == 1)
    }

    @Test func draftsSurviveEraseAll() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        _ = try harness.drafts.add(spaceID: F.personal, containerID: F.chest, input: ItemDraft(containerId: F.chest, name: "Saw"), now: 1)
        try await harness.cache.eraseAll()
        #expect(try await harness.count("inventory_items") == 0)
        #expect(harness.drafts.unsentCount() == 1)
    }

    @Test func triggersDuringASyncRunOneMoreAfterIt() async throws {
        let transport = FeatureInventoryTransport(delay: .milliseconds(30))
        let harness = try FeatureInventoryHarness(transport: transport)
        transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        let engine = harness.feature.engine
        async let first: Void = engine.sync(.launch)
        try await Task.sleep(for: .milliseconds(5))
        async let second: Void = engine.sync(.event)
        async let third: Void = engine.sync(.event)
        _ = try await (first, second, third)
        // One running, one queued (joined by the third): two syncs, never three or overlapping.
        #expect(transport.sent("inventory_sync_pull").count == 2)
        #expect(await engine.completedSyncs == 2)
    }
}

/// cache-and-sync.md, "Scope: one cursor".
@MainActor
@Suite struct FeatureInventoryScopeSwitchTests {
    typealias F = FeatureInventoryFixtures

    @Test func switchingToAllAsksWithTheStoredCursorAndScopeAll() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        let cursor = try #require(try await harness.cursor())
        harness.account.selection = .all
        harness.transport.answer("inventory_sync_pull", with: [.fixture("inventory_sync_pull.empty")])
        try await harness.feature.engine.sync(.scopeChanged)
        let query = harness.query(try #require(harness.transport.sent("inventory_sync_pull").last))
        #expect(query["scope"] == "all")
        #expect(query["cursor"] == cursor)
    }

    @Test func switchingBackDropsTheOtherSpaces() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.account.selection = .mySpaces
        let page = try F.page("inventory_sync_pull.empty") { $0["dropped_space_ids"] = [F.house] }
        harness.transport.answer("inventory_sync_pull", with: [.ok(page)])
        try await harness.feature.engine.sync(.scopeChanged)
        let query = harness.query(try #require(harness.transport.sent("inventory_sync_pull").last))
        #expect(query["scope"] == nil)
        #expect(try await harness.repositories.items.getById(F.snap) == nil)
        #expect(try await harness.repositories.items.getById(F.drill) != nil)
    }

    @Test func choosingOneSpaceFiltersTheCacheWithoutChangingTheSync() async throws {
        let harness = try FeatureInventoryHarness()
        try await harness.syncFull()
        harness.account.selection = .space(id: F.personal)
        let places = try await harness.repositories.spaces.listWithCounts().map(\.space.name)
        #expect(places == ["Garage"])
        harness.account.selection = .mySpaces
        let all = try await harness.repositories.spaces.listWithCounts().map(\.space.name)
        #expect(all == ["Garage", "Kitchen"])
    }
}
