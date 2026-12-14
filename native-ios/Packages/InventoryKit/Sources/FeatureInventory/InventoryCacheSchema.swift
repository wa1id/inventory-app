import AppCore
import Foundation
import GRDB

// FeatureInventory: the inventory on the Thuis server (docs/thuis/inventory.md). Owner: inventory.

/// The inventory's cache tables (docs/thuis/cache-and-sync.md, "Inventory tables"). The skeleton
/// registers none yet; the inventory area adds `inventory.1-tables` with the eight synced tables,
/// the cursor and the outbox.
public enum InventoryCacheSchema: CacheSchema {
    public static let area = "inventory"

    public static func registerMigrations(in migrator: inout DatabaseMigrator) {}

    public static func erase(_ db: Database) throws {}
}

/// Why a sync runs (docs/thuis/cache-and-sync.md, "When").
public enum InventorySyncTrigger: String, Sendable, Hashable, CaseIterable {
    case launch
    case foreground
    case afterWrite
    case event
    case pullToRefresh
    case reset
}

/// Pulls the server's changes into the cache (docs/thuis/cache-and-sync.md, "The sync loop").
public protocol InventorySyncing: Sendable {
    /// Runs one sync to the last page, or joins the one already running. Throws ``ThuisProblem``
    /// for refusals and `URLError` when offline; the cache is consistent either way.
    func sync(_ trigger: InventorySyncTrigger) async throws
}
