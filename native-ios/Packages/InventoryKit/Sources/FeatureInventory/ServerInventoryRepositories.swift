import AppCore
import Foundation
import GRDB
import InventoryCore
import InventoryStrings
import ThuisAPI

/// InventoryCore's repositories over the Thuis server (docs/thuis/inventory.md, "The port"):
/// reads from the cache, filtered by the switcher; writes through the client with `If-Match` and
/// only the changed fields, the response applied to the cache at once, then a sync. A 412 refetches
/// the row and throws ``ConflictError`` (the screens re-read and show the latest); a 404 marks the
/// row gone. Offline, edits are refused (``InventoryOffline``) and item creates become drafts.
public struct ServerInventoryRepositories: InventoryRepositories {
    public let spaces: ServerSpacesRepository
    public let containers: ServerContainersRepository
    public let items: ServerItemsRepository
    public let qr: ServerQrRepository
    public let search: ServerSearchRepository

    public init(server: InventoryServer) {
        spaces = ServerSpacesRepository(server: server)
        containers = ServerContainersRepository(server: server)
        items = ServerItemsRepository(server: server)
        qr = ServerQrRepository(server: server)
        search = ServerSearchRepository(server: server)
    }
}

// MARK: - Places ("spaces" in the screens' code, Locations on screen)

public struct ServerSpacesRepository: SpacesRepository {
    let server: InventoryServer

    public func listWithCounts() async throws -> [SpaceWithCounts] {
        try await server.read { db, visibility in try InventoryCacheReads.listPlaces(visibility: visibility, in: db) }
    }

    public func getById(_ id: String) async throws -> Space? {
        try await server.read { db, visibility in try InventoryCacheReads.place(id, visibility: visibility, in: db) }
    }

    /// A new location in the space the shell's rule picks (``InventoryServer/Hooks/newThingSpace``).
    public func create(_ input: CreateSpaceInput) async throws -> Space {
        try await create(input, inSpace: nil)
    }

    public func create(_ input: CreateSpaceInput, inSpace spaceID: String?) async throws -> Space {
        let target = try await server.targetSpace(spaceID)
        let detail = try await server.call {
            try await server.client.inventoryPlaceCreate(body: .json(.init(
                color: input.color, icon: input.icon, name: input.name.jsTrimmed(), spaceId: target
            ))).value { try $0.created.body.json }
        }
        try await server.apply { db in try InventoryCacheRows.apply(detail, in: db) }
        await server.wrote()
        return try await getById(detail.id) ?? Self.space(detail)
    }

    static func space(_ detail: Components.Schemas.InventoryPlaceDetail) -> Space {
        var space = Space(
            id: detail.id, name: detail.name, icon: detail.icon, color: detail.color,
            createdAt: millis(detail.createdAt), updatedAt: millis(detail.updatedAt)
        )
        space.thuisSpaceId = detail.spaceId
        return space
    }

    public func update(_ id: String, _ input: UpdateSpaceInput) async throws -> Space? {
        guard id != DropZone.spaceId else { throw InventoryError.systemRecord }
        guard let row = try await server.cachedRow("inventory_places", id: id), let current = try await getById(id) else {
            return nil
        }
        var body = Components.Schemas.InventoryPlaceUpdate()
        if let name = input.name?.jsTrimmed(), name != current.name { body.name = name }
        if let icon = input.icon, icon != current.icon { body.icon = icon }
        if let color = input.color, color != current.color { body.color = color }
        guard body.name != nil || body.icon != nil || body.color != nil else { return current }
        do {
            let detail = try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
                try await server.client.inventoryPlaceUpdate(
                    path: .init(placeId: id), headers: .init(ifMatch: RowVersion(row.version).ifMatch), body: .json(body)
                ).value { try $0.ok.body.json }
            }
            try await server.apply { db in try InventoryCacheRows.apply(detail, in: db) }
            await server.wrote()
            return try await getById(id)
        } catch let problem as ThuisProblem {
            return try await handle(problem, id: id)
        }
    }

    /// 412: the latest is in the cache and the screen hears of the conflict; 404: gone.
    private func handle(_ problem: ThuisProblem, id: String) async throws -> Space? {
        if problem.code == .notFound {
            try await server.markDeleted("inventory_places", id: id)
            await server.wrote()
            return nil
        }
        if let latest = try? await server.client.inventoryPlaceGet(path: .init(placeId: id)).value({ try $0.ok.body.json }) {
            try await server.apply { db in try InventoryCacheRows.apply(latest, in: db) }
            await server.hooks.changed()
        }
        throw ConflictError(updatedAt: nil)
    }

    public func deletionImpact(_ id: String) async throws -> SpaceDeletionImpact {
        try await server.read { db, _ in try InventoryCacheReads.placeDeletionImpact(id, in: db) }
    }

    public func delete(_ id: String) async throws -> DeletionResult {
        guard id != DropZone.spaceId else { throw InventoryError.systemRecord }
        guard let row = try await server.cachedRow("inventory_places", id: id) else { return .notDeleted }
        do {
            try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
                try await server.client.inventoryPlaceDelete(
                    path: .init(placeId: id), headers: .init(ifMatch: RowVersion(row.version).ifMatch)
                ).value { _ = try $0.noContent }
            }
        } catch let problem as ThuisProblem {
            _ = try await handle(problem, id: id)
            return .notDeleted
        }
        try await server.markDeleted("inventory_places", id: id)
        await server.wrote()
        return DeletionResult(deleted: true, orphanedPhotoUris: [])
    }

    /// Moves a location, with everything in it, to another Thuis space.
    public func move(_ id: String, toSpace spaceID: String) async throws -> Bool {
        guard let row = try await server.cachedRow("inventory_places", id: id) else { return false }
        do {
            _ = try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
                try await server.client.inventoryPlaceMove(
                    path: .init(placeId: id), headers: .init(ifMatch: RowVersion(row.version).ifMatch),
                    body: .json(.init(spaceId: spaceID))
                ).value { try $0.ok.body.json }
            }
        } catch let problem as ThuisProblem {
            _ = try await handle(problem, id: id)
            return false
        }
        await server.wrote()
        return true
    }
}

// MARK: - Containers

public struct ServerContainersRepository: ContainersRepository {
    let server: InventoryServer

    public func listBySpace(_ spaceId: String) async throws -> [ContainerWithCounts] {
        try await server.read { db, visibility in try InventoryCacheReads.containers(inPlace: spaceId, visibility: visibility, in: db) }
    }

    public func getById(_ id: String) async throws -> Container? {
        try await getWithCounts(id)?.container
    }

    public func getWithCounts(_ id: String) async throws -> ContainerWithCounts? {
        try await server.read { db, visibility in try InventoryCacheReads.container(id, visibility: visibility, in: db) }
    }

    public func create(_ input: CreateContainerInput) async throws -> Container {
        guard input.spaceId != DropZone.spaceId else { throw InventoryError.systemRecord }
        let name = input.name?.trimmedOrNil
        let detail = try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
            try await server.client.inventoryContainerCreate(body: .json(.init(
                name: name,
                placeId: input.spaceId,
                visualType: Components.Schemas.InventoryVisualType(rawValue: input.visualType.rawValue) ?? .other
            ))).value { try $0.created.body.json }
        }
        try await server.apply { db in try InventoryCacheRows.apply(detail, in: db) }
        await server.wrote()
        if let created = try await getById(detail.id) { return created }
        var container = Container(
            id: detail.id, spaceId: detail.placeId, name: detail.name,
            visualType: ContainerVisualType(rawValue: detail.visualType.rawValue), shortCode: detail.shortCode,
            createdAt: millis(detail.createdAt), updatedAt: millis(detail.updatedAt)
        )
        container.thuisSpaceId = detail.spaceId
        return container
    }

    public func update(_ id: String, _ input: UpdateContainerInput) async throws -> Container? {
        guard id != DropZone.containerId else { throw InventoryError.systemRecord }
        guard var row = try await server.cachedRow("inventory_containers", id: id), let current = try await getById(id) else {
            return nil
        }
        do {
            if let place = input.spaceId, place != current.spaceId {
                guard place != DropZone.spaceId else { throw InventoryError.systemRecord }
                _ = try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
                    try await server.client.inventoryContainerMove(
                        path: .init(containerId: id), headers: .init(ifMatch: RowVersion(row.version).ifMatch),
                        body: .json(.init(placeId: place))
                    ).value { try $0.ok.body.json }
                }
                // The move answers with counts, not the row: read the row for its new version.
                if let latest = try? await server.client.inventoryContainerGet(path: .init(containerId: id)).value({ try $0.ok.body.json }) {
                    try await server.apply { db in try InventoryCacheRows.apply(latest, in: db) }
                    row.version = Int64(latest.version)
                }
            }
            var body = Components.Schemas.InventoryContainerUpdate()
            switch input.name {
            case .unchanged: break
            case .clear:
                if current.name != nil { body.clear = [.name] }
            case .set(let value):
                let trimmed = value.trimmedOrNil
                if trimmed != current.name {
                    if let trimmed { body.name = trimmed } else { body.clear = [.name] }
                }
            }
            if let visual = input.visualType, visual != current.visualType {
                body.visualType = Components.Schemas.InventoryVisualType(rawValue: visual.rawValue) ?? .other
            }
            if body.name != nil || body.clear != nil || body.visualType != nil {
                let version = row.version
                let detail = try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
                    try await server.client.inventoryContainerUpdate(
                        path: .init(containerId: id), headers: .init(ifMatch: RowVersion(version).ifMatch), body: .json(body)
                    ).value { try $0.ok.body.json }
                }
                try await server.apply { db in try InventoryCacheRows.apply(detail, in: db) }
            }
        } catch let problem as ThuisProblem {
            return try await handle(problem, id: id)
        }
        await server.wrote()
        return try await getById(id)
    }

    private func handle(_ problem: ThuisProblem, id: String) async throws -> Container? {
        if problem.code == .notFound {
            try await server.markDeleted("inventory_containers", id: id)
            await server.wrote()
            return nil
        }
        if let latest = try? await server.client.inventoryContainerGet(path: .init(containerId: id)).value({ try $0.ok.body.json }) {
            try await server.apply { db in try InventoryCacheRows.apply(latest, in: db) }
            await server.hooks.changed()
        }
        throw ConflictError(updatedAt: nil)
    }

    public func deletionImpact(_ id: String) async throws -> ContainerDeletionImpact {
        try await server.read { db, _ in try InventoryCacheReads.containerDeletionImpact(id, in: db) }
    }

    public func delete(_ id: String) async throws -> DeletionResult {
        guard id != DropZone.containerId else { throw InventoryError.systemRecord }
        guard let row = try await server.cachedRow("inventory_containers", id: id) else { return .notDeleted }
        do {
            try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
                try await server.client.inventoryContainerDelete(
                    path: .init(containerId: id), headers: .init(ifMatch: RowVersion(row.version).ifMatch)
                ).value { _ = try $0.noContent }
            }
        } catch let problem as ThuisProblem {
            _ = try await handle(problem, id: id)
            return .notDeleted
        }
        try await server.markDeleted("inventory_containers", id: id)
        await server.wrote()
        return DeletionResult(deleted: true, orphanedPhotoUris: [])
    }

    public func listAllWithSpace() async throws -> [ContainerWithSpace] {
        try await server.read { db, visibility in try InventoryCacheReads.writableContainers(visibility: visibility, in: db) }
    }
}

// MARK: - Items

public struct ServerItemsRepository: ItemsRepository {
    let server: InventoryServer

    public func listByContainer(_ containerId: String) async throws -> [ItemWithContext] {
        let rows = try await server.read { db, visibility in
            try InventoryCacheReads.listByContainer(containerId, visibility: visibility, in: db)
        }
        let drafts = try await draftRows { draft, visibility in
            if containerId == DropZone.containerId {
                return draft.containerID == nil && visibility.mayWrite(in: draft.spaceID)
            }
            return draft.containerID == containerId
        }
        return drafts + rows
    }

    public func listUnsorted() async throws -> [ItemWithContext] {
        try await listByContainer(DropZone.containerId)
    }

    public func listRecent(limit: Int) async throws -> [ItemWithContext] {
        try await server.read { db, visibility in try InventoryCacheReads.listRecent(limit: limit, visibility: visibility, in: db) }
    }

    public func countUnsorted() async throws -> Int {
        let cached = try await server.read { db, visibility in try InventoryCacheReads.countUnsorted(visibility: visibility, in: db) }
        let drafts = try await draftRows { draft, visibility in draft.containerID == nil && visibility.mayWrite(in: draft.spaceID) }
        return cached + drafts.count
    }

    /// The id the server knows the item by: a screen may still hold a draft's id after the draft
    /// was sent (and even after it left the store).
    func serverID(_ id: String) -> String {
        server.drafts?.serverID(for: id) ?? id
    }

    public func getById(_ id: String) async throws -> ItemWithContext? {
        let serverID = serverID(id)
        if let row = try await server.read({ db, visibility in try InventoryCacheReads.item(serverID, visibility: visibility, in: db) }) {
            return row
        }
        return try await draftRows { draft, _ in draft.id == id }.first
    }

    public func getPhotos(_ itemId: String) async throws -> [ItemPhoto] {
        let itemId = serverID(itemId)
        let photos = try await server.read { db, _ in try InventoryCacheReads.photos(itemId, in: db) }
        if !photos.isEmpty { return photos }
        // An item whose photo is still on its way shows the draft's copy.
        guard let drafts = server.drafts,
              let draft = try drafts.all().first(where: { $0.id == itemId || $0.itemID == itemId }),
              let full = draft.photoFile
        else { return photos }
        return [ItemPhoto(
            id: "\(draft.id)-photo", itemId: itemId, uri: drafts.photoURL(full).absoluteString,
            thumbUri: draft.thumbFile.map { drafts.photoURL($0).absoluteString },
            width: draft.photoWidth, height: draft.photoHeight, byteSize: draft.photoBytes, createdAt: draft.createdAt
        )]
    }

    public func countAll() async throws -> Int {
        try await server.read { db, visibility in try InventoryCacheReads.countAll(visibility: visibility, in: db) }
    }

    // MARK: Drafts in lists

    /// Drafts the server does not have yet, as list rows marked with their state, newest first.
    private func draftRows(_ include: @Sendable (InventoryDraft, InventoryVisibility) -> Bool) async throws -> [ItemWithContext] {
        guard let store = server.drafts else { return [] }
        let visibility = await server.hooks.visibility()
        let drafts = try store.unsent().filter { include($0, visibility) }
        guard !drafts.isEmpty else { return [] }
        var rows: [ItemWithContext] = []
        for draft in drafts.reversed() {
            let containerID = draft.containerID
            let spaceID = draft.spaceID
            let place = try await server.writer.read { db -> DraftPlace? in
                let row: Row?
                if let containerID {
                    row = try Row.fetchOne(db, sql: """
                        SELECT c.name AS container_name, c.short_code, pl.id AS place_id, pl.name, pl.icon, pl.color
                          FROM inventory_containers c JOIN inventory_places pl ON pl.id = c.place_id
                         WHERE c.id = ?
                        """, arguments: [containerID])
                } else {
                    row = try Row.fetchOne(db, sql: """
                        SELECT NULL AS container_name, c.short_code, pl.id AS place_id, pl.name, pl.icon, pl.color
                          FROM inventory_containers c JOIN inventory_places pl ON pl.id = c.place_id
                         WHERE c.kind = 'drop_zone' AND c.space_id = ?
                        """, arguments: [spaceID])
                }
                return row.map {
                    DraftPlace(
                        containerName: $0["container_name"], shortCode: $0["short_code"], placeID: $0["place_id"],
                        name: $0["name"], icon: $0["icon"], color: $0["color"]
                    )
                }
            }
            var item = Item(
                id: draft.id, containerId: containerID ?? DropZone.containerId, name: draft.name ?? "",
                category: draft.category, quantity: draft.quantity ?? 1, notes: draft.notes,
                createdAt: draft.createdAt, updatedAt: draft.createdAt
            )
            item.thuisSpaceId = draft.spaceID
            var row = ItemWithContext(
                item: item,
                photoId: draft.photoFile.map { _ in "\(draft.id)-photo" },
                photoUri: draft.photoFile.map { store.photoURL($0).absoluteString },
                photoThumbUri: draft.thumbFile.map { store.photoURL($0).absoluteString },
                tags: draft.tags ?? [],
                spaceId: containerID == nil ? DropZone.spaceId : (place?.placeID ?? ""),
                spaceName: place?.name ?? "",
                spaceIcon: place?.icon ?? "",
                spaceColor: place?.color ?? "",
                containerName: place?.containerName,
                containerShortCode: place?.shortCode ?? ""
            )
            row.thuisSpaceId = draft.spaceID
            row.draft = draft.status
            rows.append(row)
        }
        return rows
    }

    /// Where a draft's row says it is.
    struct DraftPlace: Sendable {
        var containerName: String?
        var shortCode: String
        var placeID: String
        var name: String
        var icon: String
        var color: String
    }

    // MARK: Writes

    /// Saves the item as a draft first (so nothing is lost), then sends it. Online, the server's
    /// item comes back (its photo follows in the background); offline, the draft's.
    public func create(_ draft: ItemDraft) async throws -> Item {
        let quantity = draft.quantity ?? 1
        guard quantity >= 0 else { throw InventoryError.invalidQuantity }
        if let name = draft.name, name.jsTrimmed().isEmpty { throw InventoryError.nameRequired }
        guard let store = server.drafts, let sender = server.sender else { throw InventoryDraftsUnavailable() }
        let spaceID: String
        let containerID: String?
        if draft.containerId == DropZone.containerId {
            spaceID = try await server.targetSpace(draft.thuisSpaceId)
            containerID = nil
        } else {
            guard let row = try await server.cachedRow("inventory_containers", id: draft.containerId) else {
                throw InventoryRefusal(problem: ThuisProblem(status: 404, code: .notFound), text: L10n.Inventory.Refused.containerGone)
            }
            guard await server.hooks.visibility().mayWrite(in: row.spaceID) else {
                throw InventoryRefusal(problem: ThuisProblem(status: 403, code: .forbidden), text: server.hooks.text(ThuisProblem(status: 403, code: .forbidden)))
            }
            spaceID = row.spaceID
            containerID = draft.containerId
        }
        var input = draft
        input.name = draft.name?.jsTrimmed()
        let saved = try store.add(spaceID: spaceID, containerID: containerID, input: input, now: server.now())
        await server.hooks.changed()
        let sent = await sender.send(saved.id)
        if sent == nil, let refused = try store.draft(saved.id), refused.state == .refused {
            // The server judged it (no write access any more, a bad field): the person is still on
            // the form, so they hear it there, and nothing waits on this phone.
            let problem = await sender.refusal(of: saved.id) ?? ThuisProblem(status: 422, code: .invalid)
            try store.remove(saved.id)
            await server.hooks.changed()
            throw InventoryRefusal(problem: problem, text: refused.refusal ?? server.hooks.text(problem))
        }
        if let detail = sent {
            var item = Item(
                id: detail.id,
                containerId: containerID ?? DropZone.containerId,
                name: detail.name, category: detail.category, quantity: Int(detail.quantity), notes: detail.notes,
                createdAt: millis(detail.createdAt), updatedAt: millis(detail.updatedAt)
            )
            item.thuisSpaceId = detail.spaceId
            await server.wrote()
            return item
        }
        var item = Item(
            id: saved.id, containerId: draft.containerId, name: input.name ?? "", category: draft.category,
            quantity: quantity, notes: draft.notes, createdAt: saved.createdAt, updatedAt: saved.createdAt
        )
        item.thuisSpaceId = spaceID
        return item
    }

    public func update(_ id: String, _ input: UpdateItemInput) async throws -> Item? {
        if let quantity = input.quantity, quantity < 0 { throw InventoryError.invalidQuantity }
        if let name = input.name, name.jsTrimmed().isEmpty { throw InventoryError.nameRequired }
        if let store = server.drafts, var draft = try store.draft(id), draft.itemID == nil {
            return try await updateDraft(&draft, input, store: store)
        }
        let id = serverID(id)
        var input = input
        // The item is on the server but its photo is still on this phone: another photo replaces
        // the one waiting (the sender sends the new one), never the draft's files under it.
        if input.photo.isSpecified, let store = server.drafts, let pending = try store.pendingPhoto(ofItem: id), pending.photoID == nil {
            let photo: ItemPhotoInput? = if case .set(let value) = input.photo { value } else { nil }
            if try store.replacePhoto(of: pending.id, with: photo) != nil {
                input.photo = .unchanged
                sendSoon(pending.id)
            }
        }
        guard let current = try await getById(id), let cached = try await server.cachedRow("inventory_items", id: id) else {
            return nil
        }
        if let expected = input.expectedUpdatedAt, expected != cached.updatedAt {
            throw ConflictError(updatedAt: cached.updatedAt)
        }
        var version = cached.version
        do {
            // A move first (another container, the drop zone, another space).
            if let target = input.containerId, target != current.item.containerId {
                let targetID: String
                if target == DropZone.containerId {
                    guard let dropZone = try await server.dropZoneContainer(of: cached.spaceID) else { return nil }
                    targetID = dropZone
                } else {
                    targetID = target
                }
                let moveVersion = version
                let detail = try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
                    try await server.client.inventoryItemMove(
                        path: .init(itemId: id), headers: .init(ifMatch: RowVersion(moveVersion).ifMatch),
                        body: .json(.init(containerId: targetID))
                    ).value { try $0.ok.body.json }
                }
                try await server.apply { db in try InventoryCacheRows.apply(detail, in: db) }
                version = Int64(detail.version)
            }
            // Then only the fields that changed (api-client.md, "Edits").
            let body = Self.changes(input, from: current)
            if let body {
                let patchVersion = version
                let detail = try await server.call {
                    try await server.client.inventoryItemUpdate(
                        path: .init(itemId: id), headers: .init(ifMatch: RowVersion(patchVersion).ifMatch), body: .json(body)
                    ).value { try $0.ok.body.json }
                }
                try await server.apply { db in try InventoryCacheRows.apply(detail, in: db) }
                version = Int64(detail.version)
            }
            try await replacePhoto(input.photo, itemID: id)
            if input.photo.isSpecified {
                // A draft's thumbnail still waiting belongs to the photo that was just deleted.
                try? server.drafts?.forgetThumbnail(ofItem: id)
            }
        } catch let problem as ThuisProblem {
            if problem.code == .notFound {
                try await server.markDeleted("inventory_items", id: id)
                await server.wrote()
                return nil
            }
            try await refetch(id)
            throw ConflictError(updatedAt: nil)
        }
        await server.wrote()
        return try await getById(id)?.item
    }

    /// The PATCH body for what differs from the row the form was opened on; nil when nothing does.
    static func changes(_ input: UpdateItemInput, from current: ItemWithContext) -> Components.Schemas.InventoryItemUpdate? {
        var body = Components.Schemas.InventoryItemUpdate()
        var clear: [Components.Schemas.InventoryItemField] = []
        if let name = input.name?.jsTrimmed(), name != current.item.name { body.name = name }
        if let quantity = input.quantity, quantity != current.item.quantity { body.quantity = Int32(clamping: quantity) }
        switch input.category {
        case .unchanged: break
        case .clear: if current.item.category != nil { clear.append(.category) }
        case .set(let value):
            let trimmed = value.trimmedOrNil
            if trimmed != current.item.category {
                if let trimmed { body.category = trimmed } else { clear.append(.category) }
            }
        }
        switch input.notes {
        case .unchanged: break
        case .clear: if current.item.notes != nil { clear.append(.notes) }
        case .set(let value):
            let trimmed = value.trimmedOrNil
            if trimmed != current.item.notes {
                if let trimmed { body.notes = trimmed } else { clear.append(.notes) }
            }
        }
        if let tags = input.tags {
            let wanted = Self.tagSet(tags)
            if wanted != Self.tagSet(current.tags) { body.tags = Self.uniqueTags(tags) }
        }
        if !clear.isEmpty { body.clear = clear }
        let changed = body.name != nil || body.quantity != nil || body.category != nil || body.notes != nil
            || body.tags != nil || body.clear != nil
        return changed ? body : nil
    }

    static func tagSet(_ tags: [String]) -> Set<String> {
        Set(tags.map(normalizedTagName).filter { !$0.isEmpty })
    }

    /// Trimmed, deduplicated by their folded form, first spelling kept.
    static func uniqueTags(_ tags: [String]) -> [String] {
        var seen = Set<String>()
        var out: [String] = []
        for tag in tags {
            let trimmed = tag.jsTrimmed()
            let folded = normalizedTagName(trimmed)
            guard !folded.isEmpty, seen.insert(folded).inserted else { continue }
            out.append(trimmed)
        }
        return out
    }

    /// `.clear` removes every photo; `.set` replaces them with the new one.
    private func replacePhoto(_ change: FieldUpdate<ItemPhotoInput>, itemID: String) async throws {
        guard change.isSpecified else { return }
        let existing = try await server.writer.read { db in
            try Row.fetchAll(db, sql: "SELECT id, version FROM inventory_photos WHERE item_id = ? AND deleted_at IS NULL", arguments: [itemID])
                .map { (id: $0["id"] as String, version: $0["version"] as Int64) }
        }
        if case .set(let photo) = change {
            guard let fullURL = URL(string: photo.uri), fullURL.isFileURL else { return }
            let full = try Data(contentsOf: fullURL)
            let created = try await server.call(conflictText: L10n.Inventory.Refused.tooManyPhotos) {
                try await server.uploader.create(
                    itemID: itemID, full: full, fileName: fullURL.lastPathComponent, key: IdempotencyKey.make()
                )
            }
            var latest = created
            if let thumb = photo.thumbUri, let thumbURL = URL(string: thumb), thumbURL.isFileURL,
               let data = try? Data(contentsOf: thumbURL) {
                latest = try await server.call { try await server.uploader.putThumbnail(photoID: created.id, thumbnail: data) }
            }
            let row = latest
            try await server.apply { db in try InventoryCacheRows.apply(row, in: db) }
        }
        for photo in existing {
            try await server.call {
                try await server.client.inventoryPhotoDelete(
                    path: .init(photoId: photo.id), headers: .init(ifMatch: RowVersion(photo.version).ifMatch)
                ).value { _ = try $0.noContent }
            }
            try await server.markDeleted("inventory_photos", id: photo.id)
        }
    }

    private func refetch(_ id: String) async throws {
        guard let latest = try? await server.client.inventoryItemGet(path: .init(itemId: id)).value({ try $0.ok.body.json }) else {
            return
        }
        try await server.apply { db in try InventoryCacheRows.apply(latest, in: db) }
        await server.hooks.changed()
    }

    /// Edits a draft in place (it is sent with the new fields). A refused draft that gets another
    /// container or space waits to be sent again.
    private func updateDraft(_ draft: inout InventoryDraft, _ input: UpdateItemInput, store: InventoryDraftStore) async throws -> Item? {
        if let name = input.name { draft.name = name.jsTrimmed() }
        if let quantity = input.quantity { draft.quantity = quantity }
        draft.category = input.category.applied(to: draft.category)
        draft.notes = input.notes.applied(to: draft.notes)
        if let tags = input.tags { draft.tags = Self.uniqueTags(tags) }
        if input.photo.isSpecified {
            // Another photo (or none): copied into the store, the draft's old files go with it.
            let photo: ItemPhotoInput? = if case .set(let value) = input.photo { value } else { nil }
            if let replaced = try store.replacePhoto(of: draft.id, with: photo) {
                draft.photoFile = replaced.photoFile
                draft.thumbFile = replaced.thumbFile
                draft.photoWidth = replaced.photoWidth
                draft.photoHeight = replaced.photoHeight
                draft.photoBytes = replaced.photoBytes
                draft.photoKey = replaced.photoKey
            }
        }
        if let target = input.containerId {
            if target == DropZone.containerId {
                draft.containerID = nil
            } else if let row = try await server.cachedRow("inventory_containers", id: target) {
                draft.containerID = target
                draft.spaceID = row.spaceID
            }
            if draft.state == .refused {
                draft.state = .waiting
                draft.refusal = nil
            }
        }
        try store.save(draft)
        await server.hooks.changed()
        sendSoon(draft.id)
        return try await getById(draft.id)?.item
    }

    /// The item is gone from the server: a draft whose photo was still to follow goes with it.
    private func forgetDraft(ofItem itemID: String) throws {
        guard let store = server.drafts else { return }
        for draft in try store.all() where draft.itemID == itemID { try store.remove(draft.id) }
    }

    /// Sends the drafts in the background (the screen does not wait for the server).
    private func sendSoon(_ id: String) {
        guard let sender = server.sender else { return }
        Task { _ = await sender.send(id) }
    }

    /// "Send anyway" for a draft the person checked, "Try again" for a refused one: it waits to be
    /// sent again (Send anyway with a new key, so the server makes a new item) and goes now.
    public func retryDraft(_ id: String) async throws {
        guard let store = server.drafts, let draft = try store.draft(id), draft.itemID == nil else { return }
        try store.retry(id, newKey: draft.state == .check)
        await server.hooks.changed()
        sendSoon(id)
    }

    public func delete(_ id: String) async throws -> DeletionResult {
        if let store = server.drafts, let draft = try store.draft(id), draft.itemID == nil {
            try store.remove(draft.id)
            await server.hooks.changed()
            return DeletionResult(deleted: true, orphanedPhotoUris: [])
        }
        let id = serverID(id)
        guard let row = try await server.cachedRow("inventory_items", id: id) else { return .notDeleted }
        do {
            try await server.call {
                try await server.client.inventoryItemDelete(
                    path: .init(itemId: id), headers: .init(ifMatch: RowVersion(row.version).ifMatch)
                ).value { _ = try $0.noContent }
            }
        } catch let problem as ThuisProblem {
            if problem.code == .notFound {
                try forgetDraft(ofItem: id)
                try await server.markDeleted("inventory_items", id: id)
                await server.wrote()
                return .notDeleted
            }
            try await refetch(id)
            throw ConflictError(updatedAt: nil)
        }
        try forgetDraft(ofItem: id)
        try await server.markDeleted("inventory_items", id: id)
        await server.wrote()
        return DeletionResult(deleted: true, orphanedPhotoUris: [])
    }
}

// MARK: - QR labels

public struct ServerQrRepository: QrRepository {
    let server: InventoryServer

    /// From the cache first (offline too); an unknown token asks the server, online only.
    public func resolveScan(_ raw: String) async throws -> ScanOutcome {
        guard let token = parseQrPayload(raw) else { return .invalid(raw: raw) }
        if let (_, container) = try await server.read({ db, visibility in
            try InventoryCacheReads.binding(token: token, visibility: visibility, in: db)
        }) {
            return .bound(container: container, token: token)
        }
        let scan = try await server.call {
            try await server.client.inventoryQrResolve(body: .json(.init(payload: formatQrPayload(token)))).value { try $0.ok.body.json }
        }
        switch scan.outcome {
        case .bound:
            if let detail = scan.container {
                try await server.apply { db in try InventoryCacheRows.apply(detail, in: db) }
                await server.hooks.changed()
                if let cached = try await server.read({ db, visibility in
                    try InventoryCacheReads.binding(token: token, visibility: visibility, in: db)
                }) {
                    return .bound(container: cached.1, token: token)
                }
            }
            // Bound in a space this person does not see.
            return .unknown(token: token)
        case .unknown:
            return .unknown(token: token)
        case .invalid:
            return .invalid(raw: raw)
        }
    }

    public func getByContainer(_ containerId: String) async throws -> QrBinding? {
        guard containerId != DropZone.containerId else { return nil }
        return try await server.read { db, _ in try InventoryCacheReads.binding(container: containerId, in: db) }
    }

    public func getByToken(_ token: String) async throws -> QrBinding? {
        try await server.read { db, visibility in try InventoryCacheReads.binding(token: token, visibility: visibility, in: db)?.0 }
    }

    public func bind(token: String, containerId: String) async throws -> QrBinding {
        guard containerId != DropZone.containerId else { throw InventoryError.systemRecord }
        let binding = try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
            try await server.client.inventoryQrBind(body: .json(.init(containerId: containerId, payload: formatQrPayload(token))))
                .value { try $0.created.body.json }
        }
        return try await applyBinding(binding)
    }

    public func createAndBind(_ containerId: String) async throws -> QrBinding {
        guard containerId != DropZone.containerId else { throw InventoryError.systemRecord }
        let binding = try await server.call(conflictText: L10n.Inventory.Refused.dropZone) {
            try await server.client.inventoryContainerQrCreate(path: .init(containerId: containerId)).value { try $0.created.body.json }
        }
        return try await applyBinding(binding)
    }

    /// The new binding replaces any other of its container or token (as the server did).
    private func applyBinding(_ binding: Components.Schemas.InventoryQrBinding) async throws -> QrBinding {
        let now = server.now()
        try await server.apply { db in
            try db.execute(
                sql: """
                    UPDATE inventory_qr_bindings SET deleted_at = ?
                     WHERE (container_id = ? OR token = ?) AND id != ? AND deleted_at IS NULL
                    """,
                arguments: [now, binding.containerId, binding.token, binding.id]
            )
            try InventoryCacheRows.apply(binding, in: db)
        }
        await server.wrote()
        return QrBinding(
            id: binding.id, token: binding.token, containerId: binding.containerId,
            createdAt: millis(binding.createdAt), updatedAt: millis(binding.updatedAt)
        )
    }

    public func unbind(_ containerId: String) async throws -> Bool {
        guard containerId != DropZone.containerId else { throw InventoryError.systemRecord }
        do {
            try await server.call {
                try await server.client.inventoryContainerQrDelete(path: .init(containerId: containerId)).value { _ = try $0.noContent }
            }
        } catch let problem as ThuisProblem where problem.code == .notFound {
            return false
        }
        let now = server.now()
        try await server.apply { db in
            try db.execute(
                sql: "UPDATE inventory_qr_bindings SET deleted_at = ? WHERE container_id = ? AND deleted_at IS NULL",
                arguments: [now, containerId]
            )
        }
        await server.wrote()
        return true
    }
}

// MARK: - Search

public struct ServerSearchRepository: SearchRepository {
    let server: InventoryServer

    public func search(_ rawQuery: String) async throws -> SearchResults {
        try await server.read { db, visibility in try InventoryCacheReads.search(rawQuery, visibility: visibility, in: db) }
    }

    public func searchSpaces(_ terms: [String]) async throws -> [LocationSearchResult] {
        try await server.read { db, visibility in try InventoryCacheReads.searchPlaces(terms, visibility: visibility, in: db) }
    }

    public func searchContainers(_ terms: [String]) async throws -> [LocationSearchResult] {
        try await server.read { db, visibility in try InventoryCacheReads.searchContainers(terms, visibility: visibility, in: db) }
    }

    /// The words the visible inventory uses (Home's spelling correction).
    public func vocabulary() async throws -> SearchVocabulary {
        let texts = try await server.read { db, visibility in try InventoryCacheReads.vocabularyTexts(visibility: visibility, in: db) }
        try Task.checkCancellation()
        return SearchVocabulary(texts: texts)
    }
}
