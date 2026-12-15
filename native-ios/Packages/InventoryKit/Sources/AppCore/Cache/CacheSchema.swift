import Foundation
import GRDB

/// One area's tables in the Thuis cache (docs/thuis/cache-and-sync.md).
///
/// The cache is one SQLite file, `Library/Application Support/Thuis/cache.sqlite`, excluded from
/// backup. It holds only what the server can send again, so any schema change that is not a plain
/// addition may drop and recreate the area's tables (and its cursor) instead of migrating them.
public protocol CacheSchema: Sendable {
    /// The area's prefix for its tables and migration ids: `inventory`, `returns`.
    static var area: String { get }
    /// Registers the area's migrations, each named `<area>.<n>-<what>`.
    static func registerMigrations(in migrator: inout DatabaseMigrator)
    /// Deletes every row the area keeps (sign-out with a different person, `reset`, 403 on sync).
    static func erase(_ db: Database) throws
}

/// The cache database every area's schema lives in. Core opens it; areas get the writer.
public final class ThuisCache: Sendable {
    public let writer: any DatabaseWriter

    /// Opens (creating as needed) the cache with core's own tables and `schemas`, in that order.
    /// Core's schema is always first; listing it (or any area twice) again changes nothing.
    public init(writer: any DatabaseWriter, schemas: [any CacheSchema.Type]) throws {
        self.writer = writer
        var seen: Set<String> = [CoreCacheSchema.area]
        let areas = schemas.filter { seen.insert($0.area).inserted }
        var migrator = DatabaseMigrator()
        CoreCacheSchema.registerMigrations(in: &migrator)
        for schema in areas { schema.registerMigrations(in: &migrator) }
        // A file a newer build migrated has migrations this build does not know; GRDB would open
        // it as current. Refuse it, so the caller makes the file again (ThuisFiles.openCache).
        let migrations = migrator
        if try writer.read({ db in try migrations.hasBeenSuperseded(db) }) { throw ThuisCacheError.newerBuild }
        try migrator.migrate(writer)
        self.schemas = areas
    }

    private let schemas: [any CacheSchema.Type]

    /// An in-memory cache, for tests and previews.
    public static func inMemory(schemas: [any CacheSchema.Type]) throws -> ThuisCache {
        try ThuisCache(writer: DatabaseQueue(), schemas: schemas)
    }

    /// Erases every area's rows and core's own (a different person signed in).
    public func eraseAll() async throws {
        let schemas = schemas
        try await writer.write { db in
            for schema in schemas { try schema.erase(db) }
            try CoreCacheSchema.erase(db)
        }
    }
}

public enum ThuisCacheError: Error, Sendable {
    /// The file was migrated by a newer build of the app.
    case newerBuild
}

/// Core's tables: who the cache belongs to, and the last `/me`.
public enum CoreCacheSchema: CacheSchema {
    public static let area = "core"

    public static func registerMigrations(in migrator: inout DatabaseMigrator) {
        migrator.registerMigration("core.1-owner") { db in
            // One row: whose data this is (user id), so a different person's sign-in erases it.
            try db.create(table: "core_owner") { t in
                t.column("id", .integer).primaryKey(onConflict: .replace).check { $0 == 1 }
                t.column("user_id", .text).notNull()
                t.column("me_json", .blob)
                t.column("me_fetched_at", .datetime)
            }
        }
    }

    public static func erase(_ db: Database) throws {
        try db.execute(sql: "DELETE FROM core_owner")
    }
}
