import Foundation
import GRDB

/// Whether build 18's inventory holds anything (docs/thuis/migration.md, "The first launch"): the
/// sign-in screen then says it is safe. The file is opened **read-only** and only counted; a phone
/// that never had it, or a file that cannot be read, counts as none.
public enum LegacyInventoryProbe {
    /// `Documents/SQLite/inventory.db`, where build 18 (and the Expo builds before it) kept it.
    public static var liveFile: URL? {
        FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?
            .appending(path: "SQLite", directoryHint: .isDirectory)
            .appending(path: "inventory.db")
    }

    /// True when the person kept anything there: an item, or a place or box of their own. Build
    /// 18's own drop zone (the `system` place and box its migration 3 makes on every phone) is
    /// not inventory, so a phone that only ever opened the app counts as none, as the import
    /// offer counts it (`LegacyInventorySnapshot.isEmpty`).
    public static func hasInventory(at file: URL? = liveFile) -> Bool {
        guard let file, FileManager.default.fileExists(atPath: file.path) else { return false }
        var configuration = Configuration()
        configuration.readonly = true
        configuration.label = "legacy.probe"
        do {
            let queue = try DatabaseQueue(path: file.path, configuration: configuration)
            defer { try? queue.close() }
            return try queue.read { db in
                for table in ["items", "containers", "spaces"] where try db.tableExists(table) {
                    let own = try db.columns(in: table).contains { $0.name == "kind" } ? " WHERE kind != 'system'" : ""
                    if try Bool.fetchOne(db, sql: "SELECT EXISTS (SELECT 1 FROM \(table)\(own))") == true { return true }
                }
                return false
            }
        } catch {
            return false
        }
    }
}
