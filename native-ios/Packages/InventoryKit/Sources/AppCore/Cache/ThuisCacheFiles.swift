import Foundation
import GRDB

/// Where Thuis keeps things on the phone (docs/thuis/cache-and-sync.md):
///
/// - `Library/Application Support/Thuis/cache.sqlite`: the cache. Only what the server can send
///   again; excluded from backup; may be dropped and rebuilt at any time.
/// - `Library/Application Support/Thuis/local/<user id>/`: what exists only on this phone (inventory's
///   drafts). Included in the backup, never erased by anything that erases the cache.
public struct ThuisFiles: Sendable {
    /// `Library/Application Support/Thuis`.
    public let root: URL

    public init(root: URL) {
        self.root = root
    }

    /// The app's: under the container's Application Support.
    public static func live() throws -> ThuisFiles {
        let support = try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
        return ThuisFiles(root: support.appending(path: "Thuis", directoryHint: .isDirectory))
    }

    public var cacheURL: URL { root.appending(path: "cache.sqlite") }

    /// The person's folder for data that exists only on this phone, created when missing. The id is
    /// the server's user id (a UUID); anything else is refused rather than used as a path.
    public func localDataDirectory(for userID: String) throws -> URL {
        guard let id = UUID(uuidString: userID) else { throw ThuisFilesError.badUserID }
        let url = root.appending(path: "local", directoryHint: .isDirectory)
            .appending(path: id.uuidString.lowercased(), directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    /// Opens the cache file with core's tables and `schemas`. A file that cannot be opened or
    /// migrated (damaged), or that a newer build migrated further (a TestFlight build installed
    /// over a later one), is deleted and made again: it holds nothing the server cannot send
    /// again. The local data folders are never touched.
    public func openCache(schemas: [any CacheSchema.Type]) throws -> ThuisCache {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        do {
            return try open(schemas: schemas)
        } catch {
            for url in cacheFiles { try? FileManager.default.removeItem(at: url) }
            return try open(schemas: schemas)
        }
    }

    private func open(schemas: [any CacheSchema.Type]) throws -> ThuisCache {
        var configuration = Configuration()
        configuration.label = "thuis.cache"
        let pool = try DatabasePool(path: cacheURL.path, configuration: configuration)
        let cache = try ThuisCache(writer: pool, schemas: schemas)
        // After the migrations wrote: the pool's `-wal` and `-shm` exist now, and they hold recent
        // pages of the cache, so they leave the backup too. SQLite makes them again at each open
        // (after a clean close), so this runs at each open.
        for url in cacheFiles where FileManager.default.fileExists(atPath: url.path) {
            try excludeFromBackup(url)
            #if os(iOS)
            // Readable after the first unlock, so a launch in the background (later: push) still opens it.
            try? FileManager.default.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
                ofItemAtPath: url.path
            )
            #endif
        }
        return cache
    }

    /// The cache file and SQLite's files beside it.
    var cacheFiles: [URL] {
        ["", "-wal", "-shm"].map { URL(fileURLWithPath: cacheURL.path + $0) }
    }

    private func excludeFromBackup(_ file: URL) throws {
        var url = file
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try url.setResourceValues(values)
    }
}

public enum ThuisFilesError: Error, Sendable {
    /// A user id that is not a UUID.
    case badUserID
}

/// Core's row in the cache: whose data it holds and their last `/me` (`core_owner`).
public struct CoreOwner: Sendable, Hashable {
    public var userID: String
    /// `/me` as the server sent it.
    public var meJSON: Data?
    public var meFetchedAt: Date?

    public init(userID: String, meJSON: Data? = nil, meFetchedAt: Date? = nil) {
        self.userID = userID
        self.meJSON = meJSON
        self.meFetchedAt = meFetchedAt
    }
}

extension ThuisCache {
    /// The cache's owner, nil for an empty cache.
    public func owner() async throws -> CoreOwner? {
        try await writer.read { db in
            try Row.fetchOne(db, sql: "SELECT user_id, me_json, me_fetched_at FROM core_owner WHERE id = 1").map {
                CoreOwner(userID: $0["user_id"], meJSON: $0["me_json"], meFetchedAt: $0["me_fetched_at"])
            }
        }
    }

    /// Makes `userID` the owner. Unless the cache is already theirs, it is erased first (every
    /// area's tables and core's): a cache with no owner may still hold rows that the last person's
    /// requests wrote after their sign-out erased it. True when it held someone else's data. The
    /// local data folders are not the cache.
    @discardableResult
    public func adopt(userID: String) async throws -> Bool {
        let previous = try await owner()
        if let previous, previous.userID == userID { return false }
        try await eraseAll()
        try await writer.write { db in
            try db.execute(sql: "INSERT INTO core_owner (id, user_id) VALUES (1, ?)", arguments: [userID])
        }
        return previous != nil
    }

    /// Keeps `/me` for the next launch (the shell shows at once from it), only in `userID`'s cache.
    public func storeMe(_ json: Data, userID: String, at date: Date) async throws {
        try await writer.write { db in
            let owner = try String.fetchOne(db, sql: "SELECT user_id FROM core_owner WHERE id = 1")
            switch owner {
            case nil:
                try db.execute(
                    sql: "INSERT INTO core_owner (id, user_id, me_json, me_fetched_at) VALUES (1, ?, ?, ?)",
                    arguments: [userID, json, date]
                )
            case userID?:
                try db.execute(
                    sql: "UPDATE core_owner SET me_json = ?, me_fetched_at = ? WHERE id = 1",
                    arguments: [json, date]
                )
            default:
                // Someone else's cache: a late answer for a person who signed out. Never mix them.
                break
            }
        }
    }
}
