import AppCore
import Foundation
import GRDB
import ThuisAPI

/// Returns' tables in the Thuis cache (docs/thuis/cache-and-sync.md, "Returns"): the JSON as the
/// server sent it, so the tab opens instantly and shows read-only data offline. Nothing here is
/// the only copy of anything: every row can be loaded again.
///
/// - `returns_cases`: each case seen in a list or opened, with its label once opened.
/// - `returns_summary`: the money summary per selection (one space's own since `returns.2`).
/// - `returns_lists`: the pages shown of each list (`waiting|<selection>`, `all|<selection>`): the
///   ids in order and `next_after`.
public enum ReturnsCacheSchema: CacheSchema {
    public static let area = "returns"

    public static func registerMigrations(in migrator: inout DatabaseMigrator) {
        migrator.registerMigration("returns.1-tables") { db in
            try db.create(table: "returns_cases") { t in
                t.primaryKey("id", .text)
                t.column("space_id", .text).notNull()
                t.column("version", .integer).notNull()
                t.column("case_json", .blob).notNull()
                t.column("label_json", .blob)
                t.column("timeline_json", .blob)
                t.column("fetched_at", .datetime).notNull()
            }
            try db.create(table: "returns_summary") { t in
                t.primaryKey("selection", .text)
                t.column("summary_json", .blob).notNull()
                t.column("fetched_at", .datetime).notNull()
            }
            try db.create(table: "returns_lists") { t in
                t.primaryKey("list_key", .text)
                t.column("ids_json", .blob).notNull()
                t.column("next_after", .text)
                t.column("fetched_at", .datetime).notNull()
            }
        }
        // A summary kept for one space held the figures of every space the person sees (the
        // server took no `space_id` then); now it is that space's own. Drop the old copies so
        // offline never shows other spaces' money under one space.
        migrator.registerMigration("returns.2-summary-of-one-space") { db in
            try db.execute(sql: "DELETE FROM returns_summary WHERE selection LIKE 'space:%'")
        }
        // Build 20: a return is a label, a note, a refund amount and a "refund received" mark. The
        // stored JSON of earlier builds no longer decodes, and the history is gone: start empty.
        migrator.registerMigration("returns.3-print-and-refund") { db in
            try db.execute(sql: "DELETE FROM returns_cases")
            try db.execute(sql: "DELETE FROM returns_summary")
            try db.execute(sql: "DELETE FROM returns_lists")
            try db.execute(sql: "ALTER TABLE returns_cases DROP COLUMN timeline_json")
        }
    }

    public static func erase(_ db: Database) throws {
        try db.execute(sql: "DELETE FROM returns_cases")
        try db.execute(sql: "DELETE FROM returns_summary")
        try db.execute(sql: "DELETE FROM returns_lists")
    }
}

/// What the cache holds of one case.
public struct ReturnsCachedCase: Sendable, Hashable {
    public var value: ReturnsCase
    public var label: Components.Schemas.ReturnsLabel?
    public var fetchedAt: Date
}

/// A cached list: ids in order, where the next page starts, and when it was loaded.
public struct ReturnsCachedList: Sendable, Hashable {
    public var ids: [String]
    public var nextAfter: String?
    public var fetchedAt: Date
}

/// Reads and writes returns' cache rows. A row that no longer decodes (an older or newer build's
/// JSON) is treated as absent: the server sends it again.
struct ReturnsCacheStore: Sendable {
    let writer: any DatabaseWriter

    static func selectionKey(_ selection: SpaceSelection) -> String {
        switch selection {
        case .mySpaces: "mine"
        case .all: "all"
        case .space(let id): "space:\(id)"
        }
    }

    static func listKey(_ filter: ReturnsFilter, _ selection: SpaceSelection) -> String {
        "\(filter.rawValue)|\(selectionKey(selection))"
    }

    func cases(ids: [String]) async -> [String: ReturnsCachedCase] {
        guard !ids.isEmpty else { return [:] }
        let found = (try? await writer.read { db -> [String: ReturnsCachedCase] in
            let rows = try Row.fetchAll(db, sql: "SELECT * FROM returns_cases WHERE id IN (\(ids.map { _ in "?" }.joined(separator: ",")))", arguments: StatementArguments(ids))
            var found: [String: ReturnsCachedCase] = [:]
            for row in rows {
                if let cached = Self.decode(row) { found[cached.value.id] = cached }
            }
            return found
        }) ?? [:]
        return found
    }

    func caseRow(id: String) async -> ReturnsCachedCase? {
        await cases(ids: [id])[id]
    }

    func list(_ key: String) async -> ReturnsCachedList? {
        try? await writer.read { db -> ReturnsCachedList? in
            guard let row = try Row.fetchOne(db, sql: "SELECT * FROM returns_lists WHERE list_key = ?", arguments: [key]),
                  let data: Data = row["ids_json"], let ids = try? JSONDecoder().decode([String].self, from: data) else { return nil }
            return ReturnsCachedList(ids: ids, nextAfter: row["next_after"], fetchedAt: row["fetched_at"] ?? Date(timeIntervalSince1970: 0))
        }
    }

    func summary(_ key: String) async -> (ReturnsSummary, Date)? {
        let found = try? await writer.read { db -> (Data, Date)? in
            guard let row = try Row.fetchOne(db, sql: "SELECT * FROM returns_summary WHERE selection = ?", arguments: [key]),
                  let data: Data = row["summary_json"] else { return nil }
            return (data, row["fetched_at"] ?? Date(timeIntervalSince1970: 0))
        }
        guard let (data, date) = found ?? nil, let summary = try? ThuisJSON.decoder.decode(ReturnsSummary.self, from: data) else { return nil }
        return (summary, date)
    }

    /// Stores cases from a list page, keeping a newer copy already cached and the label an opened
    /// case brought.
    func storeCases(_ cases: [ReturnsCase], at date: Date) async {
        guard !cases.isEmpty else { return }
        let encoded = cases.compactMap { c in (try? ThuisJSON.encoder.encode(c)).map { (c, $0) } }
        try? await writer.write { db in
            for (c, json) in encoded {
                try db.execute(sql: """
                    INSERT INTO returns_cases (id, space_id, version, case_json, fetched_at) VALUES (?, ?, ?, ?, ?)
                    ON CONFLICT(id) DO UPDATE SET space_id = excluded.space_id, version = excluded.version,
                        case_json = excluded.case_json, fetched_at = excluded.fetched_at
                    WHERE excluded.version >= returns_cases.version
                    """, arguments: [c.id, c.spaceId, Int(c.version), json, date])
            }
        }
    }

    /// Stores an opened case with its label.
    func storeDetail(_ c: ReturnsCase, label: Components.Schemas.ReturnsLabel?, at date: Date) async {
        guard let json = try? ThuisJSON.encoder.encode(c) else { return }
        let labelJSON = label.flatMap { try? ThuisJSON.encoder.encode($0) }
        try? await writer.write { db in
            try db.execute(sql: """
                INSERT INTO returns_cases (id, space_id, version, case_json, label_json, fetched_at) VALUES (?, ?, ?, ?, ?, ?)
                ON CONFLICT(id) DO UPDATE SET space_id = excluded.space_id, version = excluded.version, case_json = excluded.case_json,
                    label_json = excluded.label_json, fetched_at = excluded.fetched_at
                WHERE excluded.version >= returns_cases.version
                """, arguments: [c.id, c.spaceId, Int(c.version), json, labelJSON, date])
        }
    }

    func deleteCase(id: String) async {
        try? await writer.write { db in try db.execute(sql: "DELETE FROM returns_cases WHERE id = ?", arguments: [id]) }
    }

    func storeList(_ key: String, ids: [String], nextAfter: String?, at date: Date) async {
        guard let data = try? JSONEncoder().encode(ids) else { return }
        try? await writer.write { db in
            try db.execute(sql: "INSERT OR REPLACE INTO returns_lists (list_key, ids_json, next_after, fetched_at) VALUES (?, ?, ?, ?)", arguments: [key, data, nextAfter, date])
        }
    }

    func storeSummary(_ key: String, _ summary: ReturnsSummary, at date: Date) async {
        guard let data = try? ThuisJSON.encoder.encode(summary) else { return }
        try? await writer.write { db in
            try db.execute(sql: "INSERT OR REPLACE INTO returns_summary (selection, summary_json, fetched_at) VALUES (?, ?, ?)", arguments: [key, data, date])
        }
    }

    static func decode(_ row: Row) -> ReturnsCachedCase? {
        guard let data: Data = row["case_json"], let value = try? ThuisJSON.decoder.decode(ReturnsCase.self, from: data) else { return nil }
        let labelData: Data? = row["label_json"]
        return ReturnsCachedCase(
            value: value,
            label: labelData.flatMap { try? ThuisJSON.decoder.decode(Components.Schemas.ReturnsLabel.self, from: $0) },
            fetchedAt: row["fetched_at"] ?? Date(timeIntervalSince1970: 0)
        )
    }
}
