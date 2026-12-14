import AppCore
import Foundation
import GRDB
import InventoryCore
import ThuisAPI

/// An item create that exists only on this phone so far (docs/thuis/cache-and-sync.md, "Drafts").
public struct InventoryDraft: Sendable, Hashable, Identifiable {
    public enum State: String, Sendable, Hashable {
        case waiting, sending, check, refused
    }

    /// The client's id; also the id the screens see until the server has the item.
    public var id: String
    public var createdAt: Int64
    /// The create's Idempotency-Key (one per draft, reused on every retry).
    public var key: String
    /// The photo create's own key.
    public var photoKey: String
    public var spaceID: String
    /// The real container, or nil for the space's drop zone.
    public var containerID: String?
    public var name: String?
    public var category: String?
    public var quantity: Int?
    public var notes: String?
    public var tags: [String]?
    /// File names in the store's photo folder.
    public var photoFile: String?
    public var thumbFile: String?
    public var photoWidth: Int?
    public var photoHeight: Int?
    public var photoBytes: Int?
    public var firstAttemptAt: Int64?
    public var state: State
    /// The refusal's words (state `refused`).
    public var refusal: String?
    /// The server's item, once created.
    public var itemID: String?
    /// The server's photo, once created.
    public var photoID: String?
    public var thumbDone: Bool

    /// What the screens show for it.
    public var status: ItemDraftStatus {
        switch state {
        case .waiting: .waiting
        case .sending: .sending
        case .check: .check
        case .refused: .refused(refusal ?? "")
        }
    }

    /// Whether everything is on the server.
    var isComplete: Bool {
        itemID != nil && (photoFile == nil || photoID != nil) && (thumbFile == nil || photoFile == nil || thumbDone)
    }
}

/// Drafts in the person's local folder (`drafts.sqlite` and `draft-photos/` in
/// ``ThuisDependencies/localDataDirectory``): included in the device backup and never touched by a
/// cache erase, a reset, a 403 or sign-out. Only the person deleting a draft, or the server
/// confirming it, removes one.
public final class InventoryDraftStore: Sendable {
    public let directory: URL
    private let queue: DatabaseQueue

    public init(directory: URL) throws {
        self.directory = directory
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: directory.appending(path: "draft-photos"), withIntermediateDirectories: true)
        queue = try DatabaseQueue(path: directory.appending(path: "drafts.sqlite").path)
        var migrator = DatabaseMigrator()
        migrator.registerMigration("drafts.1") { db in
            try db.execute(sql: """
                CREATE TABLE drafts (
                  position INTEGER PRIMARY KEY AUTOINCREMENT,
                  id TEXT NOT NULL UNIQUE, created_at INTEGER NOT NULL, key TEXT NOT NULL,
                  photo_key TEXT NOT NULL, space_id TEXT NOT NULL, container_id TEXT,
                  name TEXT, category TEXT, quantity INTEGER, notes TEXT, tags_json TEXT,
                  photo_file TEXT, thumb_file TEXT, photo_width INTEGER, photo_height INTEGER,
                  photo_bytes INTEGER, first_attempt_at INTEGER, state TEXT NOT NULL,
                  refusal TEXT, item_id TEXT, photo_id TEXT, thumb_done INTEGER NOT NULL DEFAULT 0)
                """)
        }
        try migrator.migrate(queue)
    }

    var photosDirectory: URL { directory.appending(path: "draft-photos", directoryHint: .isDirectory) }

    public func photoURL(_ name: String) -> URL {
        photosDirectory.appending(path: name, directoryHint: .notDirectory)
    }

    /// Every draft, in the order made.
    public func all() throws -> [InventoryDraft] {
        try queue.read { db in try Row.fetchAll(db, sql: "SELECT * FROM drafts ORDER BY position").map(Self.draft) }
    }

    public func draft(_ id: String) throws -> InventoryDraft? {
        try queue.read { db in try Row.fetchOne(db, sql: "SELECT * FROM drafts WHERE id = ?", arguments: [id]).map(Self.draft) }
    }

    /// Drafts the server does not have yet (shown in lists), in the order made.
    public func unsent() throws -> [InventoryDraft] {
        try all().filter { $0.itemID == nil }
    }

    /// How many items have not reached the server (the sign-out question).
    public func unsentCount() -> Int {
        (try? queue.read { db in try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM drafts WHERE item_id IS NULL") }) ?? 0
    }

    /// Saves a new draft, copying its photo files into the store first.
    public func add(
        spaceID: String,
        containerID: String?,
        input: ItemDraft,
        now: Int64,
        makeID: () -> String = { UUID().uuidString.lowercased() }
    ) throws -> InventoryDraft {
        let id = makeID()
        var photoFile: String?
        var thumbFile: String?
        if let photo = input.photo {
            photoFile = try copyIn(photo.uri, as: "\(id)-full")
            if let thumb = photo.thumbUri { thumbFile = try copyIn(thumb, as: "\(id)-thumb") }
        }
        let draft = InventoryDraft(
            id: id, createdAt: now, key: IdempotencyKey.make().value, photoKey: IdempotencyKey.make().value,
            spaceID: spaceID, containerID: containerID, name: input.name, category: input.category,
            quantity: input.quantity, notes: input.notes, tags: input.tags, photoFile: photoFile,
            thumbFile: thumbFile, photoWidth: input.photo?.width, photoHeight: input.photo?.height,
            photoBytes: input.photo?.byteSize, firstAttemptAt: nil, state: .waiting, refusal: nil,
            itemID: nil, photoID: nil, thumbDone: false
        )
        try save(draft, inserting: true)
        return draft
    }

    private func copyIn(_ uri: String, as baseName: String) throws -> String? {
        guard let source = URL(string: uri), source.isFileURL else { return nil }
        let ext = source.pathExtension.isEmpty ? "img" : source.pathExtension
        let name = "\(baseName).\(ext)"
        let target = photoURL(name)
        if FileManager.default.fileExists(atPath: target.path) { try FileManager.default.removeItem(at: target) }
        try FileManager.default.copyItem(at: source, to: target)
        return name
    }

    /// Writes `draft` back (state, progress, edits).
    public func save(_ draft: InventoryDraft, inserting: Bool = false) throws {
        let tagsJSON = try draft.tags.map { String(decoding: try JSONEncoder().encode($0), as: UTF8.self) }
        let columns = [
            "id", "created_at", "key", "photo_key", "space_id", "container_id", "name", "category", "quantity",
            "notes", "tags_json", "photo_file", "thumb_file", "photo_width", "photo_height", "photo_bytes",
            "first_attempt_at", "state", "refusal", "item_id", "photo_id", "thumb_done",
        ]
        let values: [(any DatabaseValueConvertible)?] = [
            draft.id, draft.createdAt, draft.key, draft.photoKey, draft.spaceID, draft.containerID, draft.name,
            draft.category, draft.quantity, draft.notes, tagsJSON, draft.photoFile, draft.thumbFile,
            draft.photoWidth, draft.photoHeight, draft.photoBytes, draft.firstAttemptAt, draft.state.rawValue,
            draft.refusal, draft.itemID, draft.photoID, draft.thumbDone,
        ]
        try queue.write { db in
            if inserting {
                let marks = Array(repeating: "?", count: columns.count).joined(separator: ", ")
                try db.execute(
                    sql: "INSERT INTO drafts (\(columns.joined(separator: ", "))) VALUES (\(marks))",
                    arguments: StatementArguments(values)
                )
            } else {
                let sets = columns.dropFirst().map { "\($0) = ?" }.joined(separator: ", ")
                try db.execute(
                    sql: "UPDATE drafts SET \(sets) WHERE id = ?",
                    arguments: StatementArguments(Array(values.dropFirst()) + [draft.id])
                )
            }
        }
    }

    /// Removes a draft and its photo files (the person deleted it, or the server has all of it).
    public func remove(_ id: String) throws {
        guard let draft = try draft(id) else { return }
        try queue.write { db in try db.execute(sql: "DELETE FROM drafts WHERE id = ?", arguments: [id]) }
        for name in [draft.photoFile, draft.thumbFile].compactMap({ $0 }) {
            try? FileManager.default.removeItem(at: photoURL(name))
        }
    }

    private static func draft(_ row: Row) throws -> InventoryDraft {
        let tagsJSON: String? = row["tags_json"]
        let tags = try tagsJSON.map { try JSONDecoder().decode([String].self, from: Data($0.utf8)) }
        return InventoryDraft(
            id: row["id"], createdAt: row["created_at"], key: row["key"], photoKey: row["photo_key"],
            spaceID: row["space_id"], containerID: row["container_id"], name: row["name"],
            category: row["category"], quantity: row["quantity"], notes: row["notes"], tags: tags,
            photoFile: row["photo_file"], thumbFile: row["thumb_file"], photoWidth: row["photo_width"],
            photoHeight: row["photo_height"], photoBytes: row["photo_bytes"],
            firstAttemptAt: row["first_attempt_at"],
            state: InventoryDraft.State(rawValue: row["state"]) ?? .waiting, refusal: row["refusal"],
            itemID: row["item_id"], photoID: row["photo_id"], thumbDone: row["thumb_done"]
        )
    }
}

/// Sends drafts strictly one at a time, in the order made (cache-and-sync.md, "Sending a draft",
/// with backend request 3): the create with the draft's Idempotency-Key, then the photo with its
/// own key, then the thumbnail (idempotent). A lost response is retried with the same keys, so the
/// server answers with what it made the first time. A refusal marks the draft `refused` with its
/// words; `inventory.key_reused` (the draft changed after an attempt the server recorded) marks it
/// `check`. A draft leaves the store only when the server has all of it and the cache holds the item.
public actor InventoryDraftSender {
    public struct Hooks: Sendable {
        /// The words for a refusal.
        public var text: @Sendable (ThuisProblem) -> String
        /// The cache or the drafts changed: bump the screens' revision.
        public var changed: @Sendable () async -> Void

        public init(text: @escaping @Sendable (ThuisProblem) -> String, changed: @escaping @Sendable () async -> Void) {
            self.text = text
            self.changed = changed
        }
    }

    public let store: InventoryDraftStore
    private let client: Client
    private let writer: any DatabaseWriter
    private let uploader: InventoryPhotoUploader
    private let hooks: Hooks
    private let now: @Sendable () -> Int64

    private var running: Task<Void, Never>?
    private var again = false
    private var waiters: [String: [CheckedContinuation<Components.Schemas.InventoryItemDetail?, Never>]] = [:]

    public init(
        store: InventoryDraftStore,
        client: Client,
        writer: any DatabaseWriter,
        uploader: InventoryPhotoUploader,
        hooks: Hooks,
        now: @escaping @Sendable () -> Int64 = { epochMillis() }
    ) {
        self.store = store
        self.client = client
        self.writer = writer
        self.uploader = uploader
        self.hooks = hooks
        self.now = now
    }

    /// Sends every waiting draft (after a launch, a reconnect, a sign-in).
    public func sendAll() async {
        if running != nil {
            again = true
            await running?.value
            return
        }
        let task = Task { await loop() }
        running = task
        await task.value
    }

    /// Sends the drafts up to and including `id`, and returns its item once the server has made
    /// it (the photo may still be on its way); nil when it could not be sent now.
    public func send(_ id: String) async -> Components.Schemas.InventoryItemDetail? {
        await withCheckedContinuation { continuation in
            waiters[id, default: []].append(continuation)
            if running == nil {
                running = Task { await loop() }
            } else {
                again = true
            }
        }
    }

    private func loop() async {
        repeat {
            again = false
            await sendPending()
        } while again
        running = nil
        // Whoever still waits gets nothing now: their draft waits for the next chance.
        for (_, list) in waiters { for continuation in list { continuation.resume(returning: nil) } }
        waiters = [:]
    }

    private func resolve(_ id: String, with detail: Components.Schemas.InventoryItemDetail?) {
        for continuation in waiters.removeValue(forKey: id) ?? [] { continuation.resume(returning: detail) }
    }

    /// One pass over the store, stopping at the first draft that cannot go now.
    private func sendPending() async {
        guard let drafts = try? store.all() else { return }
        for var draft in drafts {
            switch draft.state {
            case .refused:
                resolve(draft.id, with: nil)
                continue
            case .check:
                // Unsettled: the person must look before anything after it is sent.
                resolve(draft.id, with: nil)
                return
            case .waiting, .sending:
                break
            }
            do {
                let detail = try await deliver(&draft)
                resolve(draft.id, with: detail)
            } catch let problem as ThuisProblem {
                if problem.reason == "inventory.key_reused" || problem.reason == "inventory.key_invalid" {
                    draft.state = .check
                } else {
                    draft.state = .refused
                    draft.refusal = hooks.text(problem)
                }
                try? store.save(draft)
                resolve(draft.id, with: nil)
                await hooks.changed()
                if draft.state == .check { return }
            } catch {
                // Offline or a lost response: everything waits, with the same keys.
                draft.state = .waiting
                try? store.save(draft)
                resolve(draft.id, with: nil)
                return
            }
        }
    }

    /// The steps that are still missing for `draft`, in order.
    private func deliver(_ draft: inout InventoryDraft) async throws -> Components.Schemas.InventoryItemDetail? {
        draft.state = .sending
        if draft.firstAttemptAt == nil { draft.firstAttemptAt = now() }
        try store.save(draft)
        var detail: Components.Schemas.InventoryItemDetail?
        if draft.itemID == nil {
            let output = try await client.inventoryItemCreate(
                headers: .init(idempotencyKey: draft.key),
                body: .json(.init(
                    category: draft.category?.trimmedOrNil,
                    containerId: draft.containerID,
                    name: draft.name,
                    notes: draft.notes?.trimmedOrNil,
                    quantity: draft.quantity.map(Int32.init),
                    spaceId: draft.containerID == nil ? draft.spaceID : nil,
                    tags: draft.tags
                ))
            )
            let created = try output.value { try $0.created.body.json }
            try await writer.write { db in try InventoryCacheRows.apply(created, in: db) }
            draft.itemID = created.id
            try store.save(draft)
            detail = created
            await hooks.changed()
            // The screen that made it may go on now; the photo follows.
            if draft.photoFile != nil { resolve(draft.id, with: created) }
        }
        guard let itemID = draft.itemID else { return detail }
        if let photoFile = draft.photoFile, draft.photoID == nil {
            let data = try Data(contentsOf: store.photoURL(photoFile))
            let photo = try await uploader.create(itemID: itemID, full: data, fileName: photoFile, key: IdempotencyKey(draft.photoKey))
            try await writer.write { db in try InventoryCacheRows.apply(photo, in: db) }
            draft.photoID = photo.id
            try store.save(draft)
        }
        if let thumbFile = draft.thumbFile, let photoID = draft.photoID, !draft.thumbDone {
            let data = try Data(contentsOf: store.photoURL(thumbFile))
            let photo = try await uploader.putThumbnail(photoID: photoID, thumbnail: data)
            try await writer.write { db in try InventoryCacheRows.apply(photo, in: db) }
            draft.thumbDone = true
            try store.save(draft)
        }
        if draft.isComplete {
            let cached = try await writer.read { db in
                try Bool.fetchOne(db, sql: "SELECT EXISTS (SELECT 1 FROM inventory_items WHERE id = ?)", arguments: [itemID]) ?? false
            }
            if cached { try store.remove(draft.id) }
            await hooks.changed()
        }
        return detail
    }
}

extension String {
    /// Trimmed, or nil when blank (a blank optional field is sent as absent).
    var trimmedOrNil: String? {
        let trimmed = jsTrimmed()
        return trimmed.isEmpty ? nil : trimmed
    }
}
