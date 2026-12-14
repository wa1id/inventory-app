import Foundation
import GRDB
import InventoryCore

// The screens' reads over the cache (docs/thuis/inventory.md, "The port"): build 18's SQL
// (InventoryStorage's local repositories, RN parity) over the `inventory_*` tables, with every row
// filtered by what the switcher shows and tombstones hidden. A space's drop zone (a place and a
// container of kind `drop_zone`, one per Thuis space) reads as build 18's one drop zone
// (`DropZone.spaceId`, `DropZone.containerId`), so the screens keep their drop-zone rules; the
// drop zone shows only the spaces the person may write in.

enum InventoryCacheReads {
    static let itemResultLimit = 200
    static let locationResultLimit = 30

    // MARK: Mapping

    static func space(_ row: Row) -> Space {
        let isDropZone = (row["kind"] as String?) == "drop_zone"
        var space = Space(
            id: isDropZone ? DropZone.spaceId : row["id"],
            name: row["name"],
            icon: row["icon"],
            color: row["color"],
            createdAt: row["created_at"],
            updatedAt: row["updated_at"]
        )
        space.thuisSpaceId = row["space_id"]
        return space
    }

    static func container(_ row: Row) -> Container {
        let isDropZone = (row["kind"] as String?) == "drop_zone"
        var container = Container(
            id: isDropZone ? DropZone.containerId : row["id"],
            spaceId: isDropZone ? DropZone.spaceId : row["place_id"],
            name: row["name"],
            visualType: ContainerVisualType(rawValue: row["visual_type"]),
            shortCode: row["short_code"],
            createdAt: row["created_at"],
            updatedAt: row["updated_at"]
        )
        container.thuisSpaceId = row["space_id"]
        return container
    }

    /// A row of ``itemContextSQL``.
    static func itemWithContext(_ row: Row) -> ItemWithContext {
        let inDropZone = (row["container_kind"] as String?) == "drop_zone"
        var item = Item(
            id: row["id"],
            containerId: inDropZone ? DropZone.containerId : row["container_id"],
            name: row["name"],
            category: row["category"],
            quantity: row["quantity"],
            notes: row["notes"],
            createdAt: row["created_at"],
            updatedAt: row["updated_at"]
        )
        item.thuisSpaceId = row["space_id"]
        let photoFile: String? = row["photo_file_id"]
        let thumbFile: String? = row["photo_thumb_file_id"]
        var context = ItemWithContext(
            item: item,
            photoId: row["photo_id"],
            photoUri: photoFile.map { InventoryPhotoRef(fileID: $0, sha256: row["photo_sha256"]).uri },
            photoThumbUri: thumbFile.map { InventoryPhotoRef(fileID: $0, sha256: row["photo_thumb_sha256"]).uri },
            tags: splitTagNames(row["tag_names"]),
            spaceId: inDropZone ? DropZone.spaceId : row["place_id"],
            spaceName: row["place_name"],
            spaceIcon: row["place_icon"],
            spaceColor: row["place_color"],
            containerName: row["container_name"],
            containerShortCode: row["container_short_code"]
        )
        context.thuisSpaceId = row["space_id"]
        return context
    }

    static func photo(_ row: Row) -> ItemPhoto? {
        guard let fileID: String = row["file_id"] else { return nil }
        let thumbID: String? = row["thumb_file_id"]
        let width: Int64? = row["width"]
        let height: Int64? = row["height"]
        let bytes: Int64? = row["byte_size"]
        return ItemPhoto(
            id: row["id"],
            itemId: row["item_id"],
            uri: InventoryPhotoRef(fileID: fileID, sha256: row["sha256"]).uri,
            thumbUri: thumbID.map { InventoryPhotoRef(fileID: $0, sha256: row["thumb_sha256"]).uri },
            width: width.map { Int($0) },
            height: height.map { Int($0) },
            byteSize: bytes.map { Int($0) },
            createdAt: row["created_at"]
        )
    }

    static func qrBinding(_ row: Row, containerIsDropZone: Bool = false) -> QrBinding {
        QrBinding(
            id: row["id"],
            token: row["token"],
            containerId: containerIsDropZone ? DropZone.containerId : row["container_id"],
            createdAt: row["created_at"],
            updatedAt: row["updated_at"]
        )
    }

    // MARK: Items

    /// Build 18's `ITEM_CONTEXT_SELECT` over the cache: the first photo by position, the live
    /// tags joined with U+001F, the container and place; live rows only.
    static let itemColumnsSQL = """
        SELECT i.id, i.container_id, i.name, i.category, i.quantity, i.notes, i.created_at,
               i.updated_at, i.space_id,
               c.kind AS container_kind, c.name AS container_name,
               c.short_code AS container_short_code, c.place_id AS place_id,
               pl.name AS place_name, pl.icon AS place_icon, pl.color AS place_color,
               ph.id AS photo_id, ph.file_id AS photo_file_id, ph.sha256 AS photo_sha256,
               ph.thumb_file_id AS photo_thumb_file_id, ph.thumb_sha256 AS photo_thumb_sha256,
               (SELECT GROUP_CONCAT(t.name, char(31)) FROM inventory_item_tags it
                  JOIN inventory_tags t ON t.id = it.tag_id AND t.deleted_at IS NULL
                 WHERE it.item_id = i.id AND it.deleted_at IS NULL) AS tag_names
        """

    static let itemFromSQL = """
          FROM inventory_items i
          JOIN inventory_containers c ON c.id = i.container_id AND c.deleted_at IS NULL
          JOIN inventory_places pl ON pl.id = c.place_id AND pl.deleted_at IS NULL
          LEFT JOIN inventory_photos ph ON ph.id = (
                SELECT p.id FROM inventory_photos p
                 WHERE p.item_id = i.id AND p.deleted_at IS NULL AND p.file_id IS NOT NULL
                 ORDER BY p.position ASC, p.created_at ASC LIMIT 1)
        """

    static let itemContextSQL = itemColumnsSQL + "\n" + itemFromSQL

    static func items(where condition: String, _ arguments: [any DatabaseValueConvertible], visibility: InventoryVisibility, order: String = "i.created_at DESC", limit: Int? = nil, in db: Database) throws -> [ItemWithContext] {
        let visible = visibility.clause("i")
        var sql = "\(itemContextSQL) WHERE i.deleted_at IS NULL AND \(visible.sql) AND \(condition) ORDER BY \(order)"
        if let limit { sql += " LIMIT \(limit)" }
        return try Row.fetchAll(db, sql: sql, arguments: StatementArguments(visible.arguments + arguments))
            .map(itemWithContext)
    }

    /// A container's live items, newest first; the drop zone's are every writable space's.
    static func listByContainer(_ containerID: String, visibility: InventoryVisibility, in db: Database) throws -> [ItemWithContext] {
        if containerID == DropZone.containerId {
            let writable = visibility.writableClause("i")
            return try items(where: "c.kind = 'drop_zone' AND \(writable.sql)", writable.arguments, visibility: visibility, in: db)
        }
        return try items(where: "i.container_id = ?", [containerID], visibility: visibility, in: db)
    }

    /// The newest items: ids first (the `created_at` index), then their context.
    static func listRecent(limit: Int, visibility: InventoryVisibility, in db: Database) throws -> [ItemWithContext] {
        let cap = max(1, min(limit, 100))
        let visible = visibility.clause("i")
        let ids = try String.fetchAll(
            db,
            sql: """
                SELECT i.id FROM inventory_items i
                  JOIN inventory_containers c ON c.id = i.container_id AND c.deleted_at IS NULL
                  JOIN inventory_places pl ON pl.id = c.place_id AND pl.deleted_at IS NULL
                 WHERE i.deleted_at IS NULL AND \(visible.sql)
                 ORDER BY i.created_at DESC LIMIT \(cap)
                """,
            arguments: StatementArguments(visible.arguments)
        )
        guard !ids.isEmpty else { return [] }
        let marks = Array(repeating: "?", count: ids.count).joined(separator: ", ")
        let rows = try items(where: "i.id IN (\(marks))", ids, visibility: visibility, in: db)
        let byID = Dictionary(rows.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return ids.compactMap { byID[$0] }
    }

    static func countUnsorted(visibility: InventoryVisibility, in db: Database) throws -> Int {
        let visible = visibility.clause("i")
        let writable = visibility.writableClause("i")
        return try Int.fetchOne(
            db,
            sql: """
                SELECT COUNT(*) FROM inventory_items i
                  JOIN inventory_containers c ON c.id = i.container_id AND c.deleted_at IS NULL
                 WHERE i.deleted_at IS NULL AND c.kind = 'drop_zone' AND \(visible.sql) AND \(writable.sql)
                """,
            arguments: StatementArguments(visible.arguments + writable.arguments)
        ) ?? 0
    }

    static func item(_ id: String, visibility: InventoryVisibility, in db: Database) throws -> ItemWithContext? {
        try items(where: "i.id = ?", [id], visibility: visibility, in: db).first
    }

    static func photos(_ itemID: String, in db: Database) throws -> [ItemPhoto] {
        try Row.fetchAll(
            db,
            sql: """
                SELECT * FROM inventory_photos
                 WHERE item_id = ? AND deleted_at IS NULL AND file_id IS NOT NULL
                 ORDER BY position ASC, created_at ASC
                """,
            arguments: [itemID]
        ).compactMap(photo)
    }

    static func countAll(visibility: InventoryVisibility, in db: Database) throws -> Int {
        let visible = visibility.clause("i")
        return try Int.fetchOne(
            db,
            sql: "SELECT COUNT(*) FROM inventory_items i WHERE i.deleted_at IS NULL AND \(visible.sql)",
            arguments: StatementArguments(visible.arguments)
        ) ?? 0
    }

    // MARK: Places (the screens' "spaces", Locations in the UI)

    static func listPlaces(visibility: InventoryVisibility, in db: Database) throws -> [SpaceWithCounts] {
        let visible = visibility.clause("pl")
        return try Row.fetchAll(
            db,
            sql: """
                SELECT pl.*,
                       (SELECT COUNT(*) FROM inventory_containers c
                         WHERE c.place_id = pl.id AND c.deleted_at IS NULL) AS container_count,
                       (SELECT COUNT(*) FROM inventory_items i
                          JOIN inventory_containers c ON c.id = i.container_id AND c.deleted_at IS NULL
                         WHERE c.place_id = pl.id AND i.deleted_at IS NULL) AS item_count
                  FROM inventory_places pl
                 WHERE pl.kind = 'normal' AND pl.deleted_at IS NULL AND \(visible.sql)
                 ORDER BY pl.name COLLATE NOCASE ASC
                """,
            arguments: StatementArguments(visible.arguments)
        ).map { row in
            SpaceWithCounts(space: space(row), containerCount: row["container_count"], itemCount: row["item_count"])
        }
    }

    /// A place by id; the drop zone's id reads the first visible writable drop zone.
    static func place(_ id: String, visibility: InventoryVisibility, in db: Database) throws -> Space? {
        if id == DropZone.spaceId {
            let writable = visibility.writableClause("pl")
            let row = try Row.fetchOne(
                db,
                sql: "SELECT * FROM inventory_places pl WHERE pl.kind = 'drop_zone' AND pl.deleted_at IS NULL AND \(writable.sql) LIMIT 1",
                arguments: StatementArguments(writable.arguments)
            )
            return row.map(space)
        }
        let visible = visibility.clause("pl")
        return try Row.fetchOne(
            db,
            sql: "SELECT * FROM inventory_places pl WHERE pl.id = ? AND pl.deleted_at IS NULL AND \(visible.sql)",
            arguments: StatementArguments([id] + visible.arguments)
        ).map(space)
    }

    static func placeDeletionImpact(_ id: String, in db: Database) throws -> SpaceDeletionImpact {
        let row = try Row.fetchOne(
            db,
            sql: """
                SELECT
                  (SELECT COUNT(*) FROM inventory_containers WHERE place_id = ?1 AND deleted_at IS NULL) AS containers,
                  (SELECT COUNT(*) FROM inventory_items i JOIN inventory_containers c ON c.id = i.container_id
                    WHERE c.place_id = ?1 AND i.deleted_at IS NULL AND c.deleted_at IS NULL) AS items,
                  (SELECT COUNT(*) FROM inventory_photos p JOIN inventory_items i ON i.id = p.item_id
                     JOIN inventory_containers c ON c.id = i.container_id
                    WHERE c.place_id = ?1 AND p.deleted_at IS NULL AND i.deleted_at IS NULL
                      AND c.deleted_at IS NULL) AS photos,
                  (SELECT COUNT(*) FROM inventory_qr_bindings q JOIN inventory_containers c ON c.id = q.container_id
                    WHERE c.place_id = ?1 AND q.deleted_at IS NULL AND c.deleted_at IS NULL) AS qr
                """,
            arguments: [id]
        )
        return SpaceDeletionImpact(
            containerCount: row?["containers"] ?? 0,
            itemCount: row?["items"] ?? 0,
            photoCount: row?["photos"] ?? 0,
            qrBindingCount: row?["qr"] ?? 0
        )
    }

    // MARK: Containers

    static let containerCountsSQL = """
        SELECT c.*,
               (SELECT COUNT(*) FROM inventory_items i
                 WHERE i.container_id = c.id AND i.deleted_at IS NULL) AS item_count,
               (SELECT q.token FROM inventory_qr_bindings q
                 WHERE q.container_id = c.id AND q.deleted_at IS NULL
                 ORDER BY q.created_at DESC LIMIT 1) AS qr_token
          FROM inventory_containers c
        """

    static func containers(inPlace placeID: String, visibility: InventoryVisibility, in db: Database) throws -> [ContainerWithCounts] {
        let visible = visibility.clause("c")
        return try Row.fetchAll(
            db,
            sql: """
                \(containerCountsSQL)
                 WHERE c.place_id = ? AND c.kind = 'normal' AND c.deleted_at IS NULL AND \(visible.sql)
                 ORDER BY c.created_at DESC
                """,
            arguments: StatementArguments([placeID] + visible.arguments)
        ).map { row in
            ContainerWithCounts(container: container(row), itemCount: row["item_count"], qrToken: row["qr_token"])
        }
    }

    /// The container's row as stored (drop zone ids resolved by the caller).
    static func containerRow(_ id: String, in db: Database) throws -> Row? {
        try Row.fetchOne(db, sql: "SELECT * FROM inventory_containers WHERE id = ? AND deleted_at IS NULL", arguments: [id])
    }

    static func container(_ id: String, visibility: InventoryVisibility, in db: Database) throws -> ContainerWithCounts? {
        if id == DropZone.containerId {
            let writable = visibility.writableClause("c")
            guard let row = try Row.fetchOne(
                db,
                sql: "SELECT * FROM inventory_containers c WHERE c.kind = 'drop_zone' AND c.deleted_at IS NULL AND \(writable.sql) LIMIT 1",
                arguments: StatementArguments(writable.arguments)
            ) else { return nil }
            return ContainerWithCounts(
                container: container(row),
                itemCount: try countUnsorted(visibility: visibility, in: db),
                qrToken: nil
            )
        }
        let visible = visibility.clause("c")
        return try Row.fetchOne(
            db,
            sql: "\(containerCountsSQL) WHERE c.id = ? AND c.deleted_at IS NULL AND \(visible.sql)",
            arguments: StatementArguments([id] + visible.arguments)
        ).map { row in
            ContainerWithCounts(container: container(row), itemCount: row["item_count"], qrToken: row["qr_token"])
        }
    }

    /// The place picker: containers the person may put things in, by place name then newest.
    /// With several writable spaces the place's name says which space it is in.
    static func writableContainers(visibility: InventoryVisibility, in db: Database) throws -> [ContainerWithSpace] {
        let writable = visibility.writableClause("c")
        let several = visibility.writableSpaces.count > 1
        return try Row.fetchAll(
            db,
            sql: """
                SELECT c.*, pl.name AS place_name,
                       (SELECT COUNT(*) FROM inventory_items i
                         WHERE i.container_id = c.id AND i.deleted_at IS NULL) AS item_count
                  FROM inventory_containers c
                  JOIN inventory_places pl ON pl.id = c.place_id AND pl.deleted_at IS NULL
                 WHERE c.kind = 'normal' AND c.deleted_at IS NULL AND \(writable.sql)
                 ORDER BY pl.name COLLATE NOCASE ASC, c.created_at DESC
                """,
            arguments: StatementArguments(writable.arguments)
        ).map { row in
            let placeName: String = row["place_name"]
            let spaceID: String = row["space_id"]
            let name = several ? "\(placeName) · \(visibility.spaceNames[spaceID] ?? "")" : placeName
            return ContainerWithSpace(container: container(row), spaceName: name, itemCount: row["item_count"])
        }
    }

    static func containerDeletionImpact(_ id: String, in db: Database) throws -> ContainerDeletionImpact {
        let row = try Row.fetchOne(
            db,
            sql: """
                SELECT
                  (SELECT COUNT(*) FROM inventory_items WHERE container_id = ?1 AND deleted_at IS NULL) AS items,
                  (SELECT COUNT(*) FROM inventory_photos p JOIN inventory_items i ON i.id = p.item_id
                    WHERE i.container_id = ?1 AND p.deleted_at IS NULL AND i.deleted_at IS NULL) AS photos,
                  (SELECT COUNT(*) FROM inventory_qr_bindings WHERE container_id = ?1 AND deleted_at IS NULL) AS qr
                """,
            arguments: [id]
        )
        let qr: Int = row?["qr"] ?? 0
        return ContainerDeletionImpact(itemCount: row?["items"] ?? 0, photoCount: row?["photos"] ?? 0, hasQrBinding: qr > 0)
    }

    // MARK: QR

    static func binding(token: String, visibility: InventoryVisibility, in db: Database) throws -> (QrBinding, Container)? {
        let visible = visibility.clause("q")
        guard let row = try Row.fetchOne(
            db,
            sql: """
                SELECT q.* FROM inventory_qr_bindings q
                  JOIN inventory_containers c ON c.id = q.container_id AND c.deleted_at IS NULL
                 WHERE q.token = ? AND q.deleted_at IS NULL AND \(visible.sql)
                 ORDER BY q.created_at DESC LIMIT 1
                """,
            arguments: StatementArguments([token] + visible.arguments)
        ) else { return nil }
        guard let containerRow = try containerRow(row["container_id"], in: db) else { return nil }
        return (qrBinding(row), container(containerRow))
    }

    static func binding(container containerID: String, in db: Database) throws -> QrBinding? {
        try Row.fetchOne(
            db,
            sql: """
                SELECT * FROM inventory_qr_bindings WHERE container_id = ? AND deleted_at IS NULL
                 ORDER BY created_at DESC LIMIT 1
                """,
            arguments: [containerID]
        ).map { qrBinding($0) }
    }

    // MARK: Search (build 18's search SQL over the cache)

    static func sqlCompact(_ expression: String) -> String {
        var sql = expression
        for character in ["-", "_", "/", ".", "'"] {
            let literal = character == "'" ? "''" : character
            sql = "REPLACE(\(sql), '\(literal)', '')"
        }
        return sql
    }

    static func itemFieldCondition() -> String {
        #"""
        (
            i.search_text LIKE ? ESCAPE '\'
            OR \#(sqlCompact("i.search_text")) LIKE ? ESCAPE '\'
            OR EXISTS (
              SELECT 1 FROM inventory_item_tags it
                JOIN inventory_tags t ON t.id = it.tag_id AND t.deleted_at IS NULL
               WHERE it.item_id = i.id AND it.deleted_at IS NULL
                 AND (
                   t.normalized_name LIKE ? ESCAPE '\'
                   OR \#(sqlCompact("t.normalized_name")) LIKE ? ESCAPE '\'
                 )
            )
          )
        """#
    }

    static func locationFieldCondition() -> String {
        #"""
        (
            LOWER(pl.name) LIKE ? ESCAPE '\'
            OR \#(sqlCompact("LOWER(pl.name)")) LIKE ? ESCAPE '\'
            OR LOWER(COALESCE(c.name, '')) LIKE ? ESCAPE '\'
            OR \#(sqlCompact("LOWER(COALESCE(c.name, ''))")) LIKE ? ESCAPE '\'
            OR \#(sqlCompact("LOWER(c.short_code)")) LIKE ? ESCAPE '\'
          )
        """#
    }

    private static func patterns(_ term: String) -> (like: String, compactLike: String) {
        let compact = compactAlphanumeric(term)
        return (toLikePattern(term), toLikePattern(compact.isEmpty ? term : compact))
    }

    static func search(_ rawQuery: String, visibility: InventoryVisibility, in db: Database) throws -> SearchResults {
        let terms = tokenizeQuery(rawQuery)
        if terms.isEmpty { return SearchResults(terms: terms, locations: [], items: []) }
        var itemWhere: [String] = []
        var itemParams: [String] = []
        var directParams: [String] = []
        for term in terms {
            let (like, compactLike) = patterns(term)
            itemWhere.append("(\(itemFieldCondition()) OR \(locationFieldCondition()))")
            itemParams += [like, compactLike, like, compactLike, like, compactLike, like, compactLike, compactLike]
            directParams += [like, compactLike, like, compactLike]
        }
        let directExpression = terms.map { _ in itemFieldCondition() }.joined(separator: " AND ")
        let visible = visibility.clause("i")
        let select = itemColumnsSQL + ",\n CASE WHEN \(directExpression) THEN 1 ELSE 0 END AS direct_match\n" + itemFromSQL
        let sql = """
            \(select)
             WHERE i.deleted_at IS NULL AND \(visible.sql) AND \(itemWhere.joined(separator: " AND "))
             ORDER BY direct_match DESC, i.name COLLATE NOCASE ASC
             LIMIT \(itemResultLimit)
            """
        let rows = try Row.fetchAll(db, sql: sql, arguments: StatementArguments(directParams + visible.arguments + itemParams))
        let items = rows.map { row in
            let direct: Int = row["direct_match"]
            return ItemSearchResult(item: itemWithContext(row), matchKind: direct == 1 ? .direct : .location)
        }
        let locations = try searchPlaces(terms, visibility: visibility, in: db)
            + searchContainers(terms, visibility: visibility, in: db)
        return SearchResults(terms: terms, locations: Array(locations.prefix(locationResultLimit)), items: items)
    }

    static func searchPlaces(_ terms: [String], visibility: InventoryVisibility, in db: Database) throws -> [LocationSearchResult] {
        guard !terms.isEmpty else { return [] }
        var conditions: [String] = []
        var params: [String] = []
        for term in terms {
            let (like, compactLike) = patterns(term)
            conditions.append(#"(LOWER(pl.name) LIKE ? ESCAPE '\' OR \#(sqlCompact("LOWER(pl.name)")) LIKE ? ESCAPE '\')"#)
            params += [like, compactLike]
        }
        let visible = visibility.clause("pl")
        let sql = """
            SELECT pl.id, pl.name,
                   (SELECT COUNT(*) FROM inventory_containers c
                     WHERE c.place_id = pl.id AND c.deleted_at IS NULL) AS container_count,
                   (SELECT COUNT(*) FROM inventory_items i
                      JOIN inventory_containers c ON c.id = i.container_id AND c.deleted_at IS NULL
                     WHERE c.place_id = pl.id AND i.deleted_at IS NULL) AS item_count
              FROM inventory_places pl
             WHERE pl.kind = 'normal' AND pl.deleted_at IS NULL AND \(visible.sql)
               AND \(conditions.joined(separator: " AND "))
             ORDER BY pl.name COLLATE NOCASE ASC
             LIMIT \(locationResultLimit)
            """
        return try Row.fetchAll(db, sql: sql, arguments: StatementArguments(visible.arguments + params)).map { row in
            let id: String = row["id"]
            let containerCount: Int = row["container_count"]
            let itemCount: Int = row["item_count"]
            let subtitle = "\(containerCount) container\(containerCount == 1 ? "" : "s") · "
                + "\(itemCount) item\(itemCount == 1 ? "" : "s")"
            return LocationSearchResult(kind: .space, id: id, title: row["name"], subtitle: subtitle, spaceId: id, itemCount: itemCount)
        }
    }

    static func searchContainers(_ terms: [String], visibility: InventoryVisibility, in db: Database) throws -> [LocationSearchResult] {
        guard !terms.isEmpty else { return [] }
        var conditions: [String] = []
        var params: [String] = []
        for term in terms {
            let (like, compactLike) = patterns(term)
            conditions.append(
                #"""
                (LOWER(COALESCE(c.name, '')) LIKE ? ESCAPE '\'
                            OR \#(sqlCompact("LOWER(COALESCE(c.name, ''))")) LIKE ? ESCAPE '\'
                            OR \#(sqlCompact("LOWER(c.short_code)")) LIKE ? ESCAPE '\')
                """#
            )
            params += [like, compactLike, compactLike]
        }
        let visible = visibility.clause("c")
        let sql = """
            SELECT c.id, c.name, c.short_code, c.place_id, pl.name AS place_name,
                   (SELECT COUNT(*) FROM inventory_items i
                     WHERE i.container_id = c.id AND i.deleted_at IS NULL) AS item_count
              FROM inventory_containers c
              JOIN inventory_places pl ON pl.id = c.place_id AND pl.deleted_at IS NULL
             WHERE c.kind = 'normal' AND c.deleted_at IS NULL AND \(visible.sql)
               AND \(conditions.joined(separator: " AND "))
             ORDER BY pl.name COLLATE NOCASE ASC, c.short_code ASC
             LIMIT \(locationResultLimit)
            """
        return try Row.fetchAll(db, sql: sql, arguments: StatementArguments(visible.arguments + params)).map { row in
            let name: String? = row["name"]
            let shortCode: String = row["short_code"]
            let placeName: String = row["place_name"]
            let itemCount: Int = row["item_count"]
            return LocationSearchResult(
                kind: .container,
                id: row["id"],
                title: name ?? shortCode,
                subtitle: "\(placeName) · \(shortCode) · \(itemCount) item\(itemCount == 1 ? "" : "s")",
                spaceId: row["place_id"],
                itemCount: itemCount
            )
        }
    }

    /// The words the visible inventory uses, for Home's spelling correction.
    static func vocabularyTexts(visibility: InventoryVisibility, in db: Database) throws -> [String] {
        let items = visibility.clause("i")
        let tags = visibility.clause("t")
        let places = visibility.clause("pl")
        let containers = visibility.clause("c")
        return try String.fetchAll(
            db,
            sql: """
                SELECT search_text FROM inventory_items i WHERE i.deleted_at IS NULL AND \(items.sql)
                UNION ALL SELECT normalized_name FROM inventory_tags t WHERE t.deleted_at IS NULL AND \(tags.sql)
                UNION ALL SELECT name FROM inventory_places pl WHERE pl.deleted_at IS NULL AND pl.kind = 'normal' AND \(places.sql)
                UNION ALL SELECT name FROM inventory_containers c
                 WHERE c.deleted_at IS NULL AND c.name IS NOT NULL AND \(containers.sql)
                """,
            arguments: StatementArguments(items.arguments + tags.arguments + places.arguments + containers.arguments)
        )
    }
}
