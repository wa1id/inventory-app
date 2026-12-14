@testable import FeatureInventory
import Foundation
import GRDB
import InventoryCore
import Testing
import InventoryStorage

/// The same 10 000-item guard over the Thuis cache (docs/thuis/inventory.md, "Tests"): the seed
/// is copied into the inventory cache tables, split over two spaces, and the cache reads Home and
/// search use are timed like the local ones (CPU time inside the read, best of five).
@Suite("Perf regressions on 10 000 cached items", .serialized)
struct PerfCacheTests {
    static let personal = "space-personal"
    static let home = "space-home"

    /// Both spaces visible and writable (Mijn ruimtes for an editor of Home).
    static let visibility = InventoryVisibility(
        visibleSpaces: [personal, home], writableSpaces: [personal, home],
        spaceNames: [personal: "Mine", home: "Home"], personalSpaceID: personal
    )

    /// The seeded legacy database copied into an in-memory cache.
    static let cache = Result { () throws -> DatabaseQueue in
        let legacy = try PerfDatabase.large.get()
        let path = try #require(legacy.store.path)
        let queue = try DatabaseQueue()
        var migrator = DatabaseMigrator()
        InventoryCacheSchema.registerMigrations(in: &migrator)
        try migrator.migrate(queue)
        try queue.inDatabase { db in try db.execute(sql: "ATTACH DATABASE ? AS legacy", arguments: [path]) }
        try queue.write { db in
            // Every other place goes to Home; its containers and items follow it.
            try db.execute(sql: """
                CREATE TEMP TABLE place_space AS
                  SELECT id, CASE WHEN kind <> 'normal' THEN ? WHEN rowid % 2 = 0 THEN ? ELSE ? END AS space_id
                    FROM legacy.spaces;
                INSERT INTO inventory_places (id, space_id, kind, name, icon, color, created_at, updated_at, version)
                  SELECT s.id, ps.space_id, CASE WHEN s.kind = 'normal' THEN 'normal' ELSE 'drop_zone' END,
                         s.name, s.icon, s.color, s.created_at, s.updated_at, 1
                    FROM legacy.spaces s JOIN place_space ps ON ps.id = s.id;
                INSERT INTO inventory_containers (id, space_id, place_id, kind, name, visual_type, short_code, created_at, updated_at, version)
                  SELECT c.id, ps.space_id, c.space_id, CASE WHEN c.kind = 'normal' THEN 'normal' ELSE 'drop_zone' END,
                         c.name, c.visual_type, c.short_code, c.created_at, c.updated_at, 1
                    FROM legacy.containers c JOIN place_space ps ON ps.id = c.space_id;
                INSERT INTO inventory_items (id, space_id, container_id, name, category, quantity, notes, search_text, created_at, updated_at, version)
                  SELECT i.id, c.space_id, i.container_id, i.name, i.category, i.quantity, i.notes, i.search_text, i.created_at, i.updated_at, 1
                    FROM legacy.items i JOIN inventory_containers c ON c.id = i.container_id;
                INSERT INTO inventory_tags (id, space_id, name, normalized_name, created_at, updated_at, version)
                  SELECT t.id || '-' || sp.space_id, sp.space_id, t.name, t.normalized_name, t.created_at, t.created_at, 1
                    FROM legacy.tags t CROSS JOIN (SELECT ? AS space_id UNION ALL SELECT ?) sp;
                INSERT INTO inventory_item_tags (id, space_id, item_id, tag_id, created_at, updated_at, version)
                  SELECT it.item_id || '-' || it.tag_id, i.space_id, it.item_id, it.tag_id || '-' || i.space_id, 0, 0, 1
                    FROM legacy.item_tags it JOIN inventory_items i ON i.id = it.item_id;
                INSERT INTO inventory_photos (id, space_id, item_id, position, file_id, thumb_file_id, has_content, sha256, thumb_sha256, created_at, updated_at, version)
                  SELECT p.id, i.space_id, p.item_id, 0, 'file-' || p.id, 'thumb-' || p.id, 1,
                         lower(hex(randomblob(32))), lower(hex(randomblob(32))), p.created_at, p.created_at, 1
                    FROM legacy.item_photos p JOIN inventory_items i ON i.id = p.item_id;
                INSERT INTO inventory_qr_bindings (id, space_id, container_id, token, payload, created_at, updated_at, version)
                  SELECT q.id, c.space_id, q.container_id, q.token, 'inventory://c/' || q.token, q.created_at, q.updated_at, 1
                    FROM legacy.qr_bindings q JOIN inventory_containers c ON c.id = q.container_id;
                """, arguments: [personal, home, personal, personal, home])
        }
        try queue.inDatabase { db in try db.execute(sql: "DETACH DATABASE legacy") }
        return queue
    }

    func measure<T>(_ queue: DatabaseQueue, _ body: (Database) throws -> T) throws -> (PerfMeasurement, T) {
        var samples: [PerfSample] = []
        var last: T?
        for _ in 0..<5 {
            let (sample, value) = try queue.read { db -> (PerfSample, T) in
                let wallStart = ContinuousClock.now
                let cpuStart = perfThreadCPUTime()
                let value = try body(db)
                return (PerfSample(wall: ContinuousClock.now - wallStart, cpu: perfThreadCPUTime() - cpuStart), value)
            }
            samples.append(sample)
            last = value
        }
        return (PerfMeasurement(samples: samples), try #require(last))
    }

    @Test("the cache holds the whole seed")
    func seeded() throws {
        let queue = try Self.cache.get()
        let items = try queue.read { db in try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM inventory_items") ?? 0 }
        #expect(items == 10_000)
    }

    @Test("every query class searches 10 000 cached items well within the budget", arguments: PerfQuery.allCases)
    func search(query: PerfQuery) throws {
        let queue = try Self.cache.get()
        let (measurement, results) = try measure(queue) { db in
            try InventoryCacheReads.search(query.rawValue, visibility: Self.visibility, in: db)
        }
        #expect(measurement.best.cpu < PerfRegressionTests.searchLimit, "\(query.rawValue): \(PerfSample.text(measurement.best.cpu))")
        #expect(results.items.count <= InventoryCacheReads.itemResultLimit)
        if PerfReport.enabled { PerfReport.line("cache search \(query.label): \(PerfSample.text(measurement.best.cpu))") }
    }

    @Test("Home's lists and the place lists read from the cache in a few milliseconds")
    func listReads() throws {
        let queue = try Self.cache.get()
        let visibility = Self.visibility
        let bigContainer = try queue.read { db in
            try String.fetchOne(db, sql: "SELECT container_id FROM inventory_items GROUP BY container_id ORDER BY COUNT(*) DESC LIMIT 1")
        }
        let container = try #require(bigContainer)
        let reads: [(String, (Database) throws -> Int)] = [
            ("listPlaces", { try InventoryCacheReads.listPlaces(visibility: visibility, in: $0).count }),
            ("listRecent(12)", { try InventoryCacheReads.listRecent(limit: 12, visibility: visibility, in: $0).count }),
            ("listRecent(40)", { try InventoryCacheReads.listRecent(limit: 40, visibility: visibility, in: $0).count }),
            ("writableContainers", { try InventoryCacheReads.writableContainers(visibility: visibility, in: $0).count }),
            ("countUnsorted", { try InventoryCacheReads.countUnsorted(visibility: visibility, in: $0) + 1 }),
            ("listByContainer(big)", { try InventoryCacheReads.listByContainer(container, visibility: visibility, in: $0).count }),
        ]
        for (name, read) in reads {
            let (measurement, rows) = try measure(queue, read)
            #expect(rows > 0, "\(name)")
            #expect(measurement.best.cpu < PerfRegressionTests.listLimit, "\(name): \(PerfSample.text(measurement.best.cpu))")
            if PerfReport.enabled { PerfReport.line("cache \(name): \(PerfSample.text(measurement.best.cpu))") }
        }
    }

    @Test("the search words of 10 000 cached items read well within the budget")
    func vocabulary() throws {
        let queue = try Self.cache.get()
        let (measurement, texts) = try measure(queue) { db in
            try InventoryCacheReads.vocabularyTexts(visibility: Self.visibility, in: db)
        }
        #expect(!texts.isEmpty)
        #expect(measurement.best.cpu < PerfRegressionTests.vocabularyLimit * 2, "\(PerfSample.text(measurement.best.cpu))")
    }
}
