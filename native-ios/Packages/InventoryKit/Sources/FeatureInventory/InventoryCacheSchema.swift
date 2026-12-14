import AppCore
import Foundation
import GRDB
import InventoryCore
import ThuisAPI

// FeatureInventory: the inventory on the Thuis server (docs/thuis/inventory.md). Owner: inventory.

/// The inventory's cache tables (docs/thuis/cache-and-sync.md, "Inventory tables"): one table per
/// synced server table with the server's columns, `deleted_at` and `version`, and the one cursor.
///
/// Times are integer epoch milliseconds, as the screens' domain types hold them. Items also keep
/// `search_text` (name and category, folded as InventoryCore's search folds them), so search over
/// the cache is the build 18 search. Local foreign keys are not enforced: rows arrive table by
/// table, and a row may point at one in a space this person cannot see.
///
/// Drafts (unsent Quick Snaps and items) are **not** here: they exist only on this phone, so they
/// live in ``InventoryDraftStore`` under ``ThuisDependencies/localDataDirectory``, which no reset,
/// 403, erase or schema drop touches.
public enum InventoryCacheSchema: CacheSchema {
    public static let area = "inventory"

    /// The synced tables, in the server's order (places before what is in them).
    public static let tables = [
        "inventory_places", "inventory_containers", "inventory_tags", "inventory_items",
        "inventory_item_tags", "inventory_photos", "inventory_qr_bindings",
    ]

    public static func registerMigrations(in migrator: inout DatabaseMigrator) {
        migrator.registerMigration("inventory.1-tables") { db in
            try db.execute(sql: """
                CREATE TABLE inventory_places (
                  id TEXT PRIMARY KEY NOT NULL, space_id TEXT NOT NULL, kind TEXT NOT NULL,
                  name TEXT NOT NULL, icon TEXT NOT NULL, color TEXT NOT NULL,
                  created_by TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                  deleted_at INTEGER, version INTEGER NOT NULL);
                CREATE INDEX inventory_places_space ON inventory_places (space_id);
                CREATE TABLE inventory_containers (
                  id TEXT PRIMARY KEY NOT NULL, space_id TEXT NOT NULL, place_id TEXT NOT NULL,
                  kind TEXT NOT NULL, name TEXT, visual_type TEXT NOT NULL, short_code TEXT NOT NULL,
                  created_by TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                  deleted_at INTEGER, version INTEGER NOT NULL);
                CREATE INDEX inventory_containers_place ON inventory_containers (place_id);
                CREATE INDEX inventory_containers_space ON inventory_containers (space_id);
                CREATE TABLE inventory_tags (
                  id TEXT PRIMARY KEY NOT NULL, space_id TEXT NOT NULL, name TEXT NOT NULL,
                  normalized_name TEXT NOT NULL, created_by TEXT, created_at INTEGER NOT NULL,
                  updated_at INTEGER NOT NULL, deleted_at INTEGER, version INTEGER NOT NULL);
                CREATE INDEX inventory_tags_space ON inventory_tags (space_id);
                CREATE TABLE inventory_items (
                  id TEXT PRIMARY KEY NOT NULL, space_id TEXT NOT NULL, container_id TEXT NOT NULL,
                  name TEXT NOT NULL, category TEXT, quantity INTEGER NOT NULL, notes TEXT,
                  search_text TEXT NOT NULL, created_by TEXT, created_at INTEGER NOT NULL,
                  updated_at INTEGER NOT NULL, deleted_at INTEGER, version INTEGER NOT NULL);
                CREATE INDEX inventory_items_container ON inventory_items (container_id);
                CREATE INDEX inventory_items_space ON inventory_items (space_id);
                CREATE INDEX inventory_items_created ON inventory_items (created_at);
                CREATE TABLE inventory_item_tags (
                  id TEXT PRIMARY KEY NOT NULL, space_id TEXT NOT NULL, item_id TEXT NOT NULL,
                  tag_id TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                  deleted_at INTEGER, version INTEGER NOT NULL);
                CREATE INDEX inventory_item_tags_item ON inventory_item_tags (item_id);
                CREATE INDEX inventory_item_tags_tag ON inventory_item_tags (tag_id);
                CREATE TABLE inventory_photos (
                  id TEXT PRIMARY KEY NOT NULL, space_id TEXT NOT NULL, item_id TEXT NOT NULL,
                  position INTEGER NOT NULL, file_id TEXT, thumb_file_id TEXT,
                  has_content INTEGER NOT NULL, mime TEXT, sha256 TEXT, thumb_sha256 TEXT,
                  width INTEGER, height INTEGER, byte_size INTEGER, created_by TEXT,
                  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, deleted_at INTEGER,
                  version INTEGER NOT NULL);
                CREATE INDEX inventory_photos_item ON inventory_photos (item_id);
                CREATE TABLE inventory_qr_bindings (
                  id TEXT PRIMARY KEY NOT NULL, space_id TEXT NOT NULL, container_id TEXT NOT NULL,
                  token TEXT NOT NULL, payload TEXT NOT NULL, created_at INTEGER NOT NULL,
                  updated_at INTEGER NOT NULL, deleted_at INTEGER, version INTEGER NOT NULL);
                CREATE INDEX inventory_qr_bindings_container ON inventory_qr_bindings (container_id);
                CREATE INDEX inventory_qr_bindings_token ON inventory_qr_bindings (token);
                CREATE TABLE inventory_sync_state (
                  id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
                  cursor TEXT, synced_at INTEGER);
                """)
        }
    }

    /// Deletes every cached row and the cursor. Drafts are elsewhere and stay.
    public static func erase(_ db: Database) throws {
        for table in tables { try db.execute(sql: "DELETE FROM \(table)") }
        try db.execute(sql: "DELETE FROM inventory_sync_state")
    }

    /// The stored cursor, nil before the first full sync.
    public static func cursor(_ db: Database) throws -> String? {
        try String.fetchOne(db, sql: "SELECT cursor FROM inventory_sync_state WHERE id = 1")
    }

    static func storeCursor(_ cursor: String?, syncedAt: Int64, in db: Database) throws {
        try db.execute(
            sql: "INSERT OR REPLACE INTO inventory_sync_state (id, cursor, synced_at) VALUES (1, ?, ?)",
            arguments: [cursor, syncedAt]
        )
    }

    /// When the last sync finished (epoch ms), nil before the first.
    public static func syncedAt(_ db: Database) throws -> Int64? {
        try Int64.fetchOne(db, sql: "SELECT synced_at FROM inventory_sync_state WHERE id = 1")
    }
}

/// Epoch milliseconds of a server time, floored like `Date.now()`.
func millis(_ date: Date) -> Int64 {
    Int64((date.timeIntervalSince1970 * 1000).rounded(.down))
}

func millisOrNil(_ date: Date?) -> Int64? {
    date.map { millis($0) }
}

/// Writes server rows into the cache (rule 4: a row replaces the cached one when its version is
/// the same or newer). Used by the sync loop and by every write response.
enum InventoryCacheRows {
    /// `INSERT ... ON CONFLICT DO UPDATE ... WHERE excluded.version >= version` for `columns`.
    private static func upsert(_ db: Database, table: String, columns: [String], values: [(any DatabaseValueConvertible)?]) throws {
        let placeholders = Array(repeating: "?", count: columns.count).joined(separator: ", ")
        let updates = columns.filter { $0 != "id" }.map { "\($0) = excluded.\($0)" }.joined(separator: ", ")
        try db.execute(
            sql: """
                INSERT INTO \(table) (\(columns.joined(separator: ", "))) VALUES (\(placeholders))
                ON CONFLICT(id) DO UPDATE SET \(updates) WHERE excluded.version >= \(table).version
                """,
            arguments: StatementArguments(values)
        )
    }

    static func apply(_ row: Components.Schemas.InventoryPlace, in db: Database) throws {
        try upsert(db, table: "inventory_places", columns: [
            "id", "space_id", "kind", "name", "icon", "color", "created_by", "created_at", "updated_at", "deleted_at", "version",
        ], values: [
            row.id, row.spaceId, row.kind.rawValue, row.name, row.icon, row.color, row.createdBy,
            millis(row.createdAt), millis(row.updatedAt), millisOrNil(row.deletedAt), Int64(row.version),
        ])
    }

    static func apply(_ row: Components.Schemas.InventoryContainer, in db: Database) throws {
        try upsert(db, table: "inventory_containers", columns: [
            "id", "space_id", "place_id", "kind", "name", "visual_type", "short_code", "created_by", "created_at",
            "updated_at", "deleted_at", "version",
        ], values: [
            row.id, row.spaceId, row.placeId, row.kind.rawValue, row.name, row.visualType.rawValue, row.shortCode,
            row.createdBy, millis(row.createdAt), millis(row.updatedAt), millisOrNil(row.deletedAt), Int64(row.version),
        ])
    }

    static func apply(_ row: Components.Schemas.InventoryTag, in db: Database) throws {
        try upsert(db, table: "inventory_tags", columns: [
            "id", "space_id", "name", "normalized_name", "created_by", "created_at", "updated_at", "deleted_at", "version",
        ], values: [
            row.id, row.spaceId, row.name, row.normalizedName, row.createdBy, millis(row.createdAt),
            millis(row.updatedAt), millisOrNil(row.deletedAt), Int64(row.version),
        ])
    }

    static func apply(_ row: Components.Schemas.InventoryItem, in db: Database) throws {
        try applyItem(
            id: row.id, spaceID: row.spaceId, containerID: row.containerId, name: row.name, category: row.category,
            quantity: row.quantity, notes: row.notes, createdBy: row.createdBy, createdAt: row.createdAt,
            updatedAt: row.updatedAt, deletedAt: row.deletedAt, version: row.version, in: db
        )
    }

    static func applyItem(
        id: String, spaceID: String, containerID: String, name: String, category: String?, quantity: Int32,
        notes: String?, createdBy: String, createdAt: Date, updatedAt: Date, deletedAt: Date?, version: Int32,
        in db: Database
    ) throws {
        try upsert(db, table: "inventory_items", columns: [
            "id", "space_id", "container_id", "name", "category", "quantity", "notes", "search_text", "created_by",
            "created_at", "updated_at", "deleted_at", "version",
        ], values: [
            id, spaceID, containerID, name, category, Int64(quantity), notes,
            InventorySearchText.item(name: name, category: category), createdBy, millis(createdAt),
            millis(updatedAt), millisOrNil(deletedAt), Int64(version),
        ])
    }

    static func apply(_ row: Components.Schemas.InventoryItemTag, in db: Database) throws {
        try upsert(db, table: "inventory_item_tags", columns: [
            "id", "space_id", "item_id", "tag_id", "created_at", "updated_at", "deleted_at", "version",
        ], values: [
            row.id, row.spaceId, row.itemId, row.tagId, millis(row.createdAt), millis(row.updatedAt),
            millisOrNil(row.deletedAt), Int64(row.version),
        ])
    }

    static func apply(_ row: Components.Schemas.InventoryPhoto, in db: Database) throws {
        try upsert(db, table: "inventory_photos", columns: [
            "id", "space_id", "item_id", "position", "file_id", "thumb_file_id", "has_content", "mime", "sha256",
            "thumb_sha256", "width", "height", "byte_size", "created_by", "created_at", "updated_at", "deleted_at",
            "version",
        ], values: [
            row.id, row.spaceId, row.itemId, Int64(row.position), row.fileId, row.thumbFileId, row.hasContent,
            row.mime, row.sha256, row.thumbSha256, row.width.map { Int64($0) }, row.height.map { Int64($0) },
            row.byteSize, row.createdBy, millis(row.createdAt), millis(row.updatedAt), millisOrNil(row.deletedAt),
            Int64(row.version),
        ])
    }

    static func apply(_ row: Components.Schemas.InventoryQrBinding, in db: Database) throws {
        try upsert(db, table: "inventory_qr_bindings", columns: [
            "id", "space_id", "container_id", "token", "payload", "created_at", "updated_at", "deleted_at", "version",
        ], values: [
            row.id, row.spaceId, row.containerId, row.token, row.payload, millis(row.createdAt),
            millis(row.updatedAt), millisOrNil(row.deletedAt), Int64(row.version),
        ])
    }

    /// Rule 5: a row that moved to another space leaves the cache only when the cached copy is the
    /// one that left (same space, not newer than the departure).
    static func apply(_ departure: Components.Schemas.InventoryDeparture, in db: Database) throws {
        let table = switch departure.entity {
        case .place: "inventory_places"
        case .container: "inventory_containers"
        case .item: "inventory_items"
        case .itemTag: "inventory_item_tags"
        case .photo: "inventory_photos"
        case .qrBinding: "inventory_qr_bindings"
        }
        try db.execute(
            sql: "DELETE FROM \(table) WHERE id = ? AND space_id = ? AND version <= ?",
            arguments: [departure.entityId, departure.spaceId, Int64(departure.entityVersion)]
        )
    }

    /// Rule 3: every cached row of these spaces goes at once.
    static func drop(spaces: [String], in db: Database) throws {
        guard !spaces.isEmpty else { return }
        let marks = Array(repeating: "?", count: spaces.count).joined(separator: ", ")
        for table in InventoryCacheSchema.tables {
            try db.execute(sql: "DELETE FROM \(table) WHERE space_id IN (\(marks))", arguments: StatementArguments(spaces))
        }
    }

    /// Rule 7: tombstones older than `cutoff` (epoch ms) leave the cache.
    static func purgeTombstones(before cutoff: Int64, in db: Database) throws {
        for table in InventoryCacheSchema.tables {
            try db.execute(sql: "DELETE FROM \(table) WHERE deleted_at IS NOT NULL AND deleted_at < ?", arguments: [cutoff])
        }
    }

    /// Applies one sync page's rows and departures (rules 3 to 5), in the caller's transaction.
    static func apply(_ page: Components.Schemas.InventorySyncPage, in db: Database) throws {
        try drop(spaces: page.droppedSpaceIds, in: db)
        for row in page.places { try apply(row, in: db) }
        for row in page.containers { try apply(row, in: db) }
        for row in page.tags { try apply(row, in: db) }
        for row in page.items { try apply(row, in: db) }
        for row in page.itemTags { try apply(row, in: db) }
        for row in page.photos { try apply(row, in: db) }
        for row in page.qrBindings { try apply(row, in: db) }
        for departure in page.departures { try apply(departure, in: db) }
    }

    /// An item write's response: the item, its tags and photos as the server has them now.
    static func apply(_ detail: Components.Schemas.InventoryItemDetail, in db: Database) throws {
        try applyItem(
            id: detail.id, spaceID: detail.spaceId, containerID: detail.containerId, name: detail.name,
            category: detail.category, quantity: detail.quantity, notes: detail.notes, createdBy: detail.createdBy,
            createdAt: detail.createdAt, updatedAt: detail.updatedAt, deletedAt: detail.deletedAt,
            version: detail.version, in: db
        )
        for photo in detail.photos { try apply(photo, in: db) }
    }

    static func apply(_ detail: Components.Schemas.InventoryContainerDetail, in db: Database) throws {
        try upsert(db, table: "inventory_containers", columns: [
            "id", "space_id", "place_id", "kind", "name", "visual_type", "short_code", "created_by", "created_at",
            "updated_at", "deleted_at", "version",
        ], values: [
            detail.id, detail.spaceId, detail.placeId, detail.kind.rawValue, detail.name, detail.visualType.rawValue,
            detail.shortCode, detail.createdBy, millis(detail.createdAt), millis(detail.updatedAt),
            millisOrNil(detail.deletedAt), Int64(detail.version),
        ])
        if let qr = detail.qr { try apply(qr, in: db) }
    }

    static func apply(_ detail: Components.Schemas.InventoryPlaceDetail, in db: Database) throws {
        try upsert(db, table: "inventory_places", columns: [
            "id", "space_id", "kind", "name", "icon", "color", "created_by", "created_at", "updated_at", "deleted_at", "version",
        ], values: [
            detail.id, detail.spaceId, detail.kind.rawValue, detail.name, detail.icon, detail.color, detail.createdBy,
            millis(detail.createdAt), millis(detail.updatedAt), millisOrNil(detail.deletedAt), Int64(detail.version),
        ])
    }
}

/// The folded text search matches items on: build 18's `items.search_text`.
enum InventorySearchText {
    static func item(name: String, category: String?) -> String {
        itemSearchText(name: name, category: category)
    }
}
