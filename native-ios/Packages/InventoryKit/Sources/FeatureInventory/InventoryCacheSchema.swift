import AppCore
import Foundation
import GRDB
import ThuisAPI

// FeatureInventory: the inventory on the Thuis server (docs/thuis/inventory.md). Owner: inventory.

/// The inventory's cache tables (docs/thuis/cache-and-sync.md, "Inventory tables"). The skeleton
/// registers none yet; the inventory area adds `inventory.1-tables` with the seven synced tables
/// and the one cursor. Drafts (unsent Quick Snaps and items) are **not** here: they exist only on
/// this phone, so they live in `InventoryDraftStore` under ``ThuisDependencies/localDataDirectory``,
/// which no reset, 403, erase or schema drop touches.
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

/// The first page's query of `GET /inventory/sync` (docs/thuis/cache-and-sync.md, "Scope"): the
/// stored cursor and the scope that goes with the switcher. There is one cursor, whatever the
/// scope: when the admin switches between their spaces and All, the server sends the spaces that
/// came into view whole and lists the ones that left in `dropped_space_ids`.
public enum InventorySyncRequest {
    public static func firstPage(cursor: String?, selection: SpaceSelection, limit: Int32 = 500) -> Operations.InventorySyncPull.Input.Query {
        .init(cursor: cursor, limit: limit, scope: selection.inventorySyncScope)
    }

    /// A later page: only its token (the server takes everything else from it).
    public static func nextPage(_ token: String) -> Operations.InventorySyncPull.Input.Query {
        .init(page: token)
    }
}

/// Pulls the server's changes into the cache (docs/thuis/cache-and-sync.md, "The sync loop").
public protocol InventorySyncing: Sendable {
    /// Runs one sync to the last page, or joins the one already running. Throws ``ThuisProblem``
    /// for refusals and `URLError` when offline; the cache is consistent either way.
    func sync(_ trigger: InventorySyncTrigger) async throws
}
