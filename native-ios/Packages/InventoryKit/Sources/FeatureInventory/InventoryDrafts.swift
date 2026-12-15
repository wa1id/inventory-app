import AppCore
import Foundation
import GRDB
import InventoryCore
import Synchronization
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
    /// Draft id -> the server's item id, for every draft sent in this process (the draft itself
    /// leaves the store once it is all on the server, but a screen may still hold its id).
    private let sentIDs = Mutex<[String: String]>([:])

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

    /// The id the server knows an item by: for a draft that was sent (even one that has left the
    /// store since), the server's item id; for anything else `id` itself.
    public func serverID(for id: String) -> String {
        if let mapped = sentIDs.withLock({ $0[id] }) { return mapped }
        if let itemID = (try? draft(id))?.itemID { return itemID }
        return id
    }

    /// The draft whose item is `itemID` on the server and whose photo is not all there yet.
    public func pendingPhoto(ofItem itemID: String) throws -> InventoryDraft? {
        try all().first { $0.itemID == itemID && $0.photoFile != nil && !$0.isComplete }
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

    /// Gives a draft whose photo has not been sent another photo (copied into the store), or none;
    /// the draft's old photo files are deleted. A photo already on the server is not changed here.
    public func replacePhoto(of id: String, with photo: ItemPhotoInput?) throws -> InventoryDraft? {
        guard var draft = try draft(id), draft.photoID == nil else { return nil }
        let old = [draft.photoFile, draft.thumbFile].compactMap { $0 }
        // A new name each time, so the old files and the new ones never share a path.
        let stem = "\(id)-\(UUID().uuidString.prefix(8).lowercased())"
        draft.photoFile = try photo.flatMap { try copyIn($0.uri, as: "\(stem)-full") }
        draft.thumbFile = draft.photoFile == nil ? nil : try photo?.thumbUri.flatMap { try copyIn($0, as: "\(stem)-thumb") }
        draft.photoWidth = draft.photoFile == nil ? nil : photo?.width
        draft.photoHeight = draft.photoFile == nil ? nil : photo?.height
        draft.photoBytes = draft.photoFile == nil ? nil : photo?.byteSize
        draft.thumbDone = false
        // The old photo may have reached the server under the old key with other bytes.
        draft.photoKey = IdempotencyKey.make().value
        try save(draft)
        for name in old where name != draft.photoFile && name != draft.thumbFile {
            try? FileManager.default.removeItem(at: photoURL(name))
        }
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

    /// Writes `draft` back (its fields, state and keys). What the server made for it (`item_id`,
    /// `photo_id`, `thumb_done`) is written only by the sender, so an edit saved while the draft is
    /// on its way never undoes that.
    public func save(_ draft: InventoryDraft, inserting: Bool = false) throws {
        if let itemID = draft.itemID { sentIDs.withLock { $0[draft.id] = itemID } }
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
                let senderOwned: Set<String> = ["item_id", "photo_id", "thumb_done"]
                let kept = zip(columns, values).dropFirst().filter { !senderOwned.contains($0.0) }
                let sets = kept.map { "\($0.0) = ?" }.joined(separator: ", ")
                try db.execute(
                    sql: "UPDATE drafts SET \(sets) WHERE id = ?",
                    arguments: StatementArguments(kept.map(\.1) + [draft.id])
                )
            }
        }
    }

    // MARK: The sender's progress
    //
    // The sender writes only the columns it owns, so an edit the person makes while a draft is
    // on its way (a name, another photo) is never overwritten by the sender's older copy.

    func setState(_ id: String, _ state: InventoryDraft.State, refusal: String? = nil) throws {
        try queue.write { db in
            try db.execute(sql: "UPDATE drafts SET state = ?, refusal = ? WHERE id = ?", arguments: [state.rawValue, refusal, id])
        }
    }

    func markAttempt(_ id: String, at time: Int64) throws {
        try queue.write { db in
            try db.execute(
                sql: "UPDATE drafts SET state = 'sending', first_attempt_at = COALESCE(first_attempt_at, ?) WHERE id = ?",
                arguments: [time, id]
            )
        }
    }

    func markCreated(_ id: String, itemID: String) throws {
        sentIDs.withLock { $0[id] = itemID }
        try queue.write { db in try db.execute(sql: "UPDATE drafts SET item_id = ? WHERE id = ?", arguments: [itemID, id]) }
    }

    /// Records the photo the server made for `photoFile`; false when the person replaced the
    /// photo meanwhile (the new one goes next).
    func markPhotoSent(_ id: String, photoFile: String, photoID: String) throws -> Bool {
        try queue.write { db in
            try db.execute(sql: "UPDATE drafts SET photo_id = ? WHERE id = ? AND photo_file = ?", arguments: [photoID, id, photoFile])
            return db.changesCount > 0
        }
    }

    func markThumbDone(_ id: String) throws {
        try queue.write { db in try db.execute(sql: "UPDATE drafts SET thumb_done = 1 WHERE id = ?", arguments: [id]) }
    }

    /// The draft's photo file is gone from the store: the item goes on without it.
    func dropMissingPhoto(_ id: String, photoFile: String) throws {
        try queue.write { db in
            try db.execute(
                sql: """
                    UPDATE drafts SET photo_file = NULL, thumb_file = NULL, photo_width = NULL, photo_height = NULL,
                           photo_bytes = NULL WHERE id = ? AND photo_file = ?
                    """,
                arguments: [id, photoFile]
            )
        }
    }

    /// The thumbnail file is gone: the photo stays without it (the server makes none).
    func dropMissingThumb(_ id: String) throws {
        try queue.write { db in
            try db.execute(sql: "UPDATE drafts SET thumb_file = NULL WHERE id = ?", arguments: [id])
        }
    }

    /// The item's photo was replaced on the server: a thumbnail still waiting for the old photo
    /// is not sent.
    public func forgetThumbnail(ofItem itemID: String) throws {
        for draft in try all() where draft.itemID == itemID && draft.photoID != nil && !draft.thumbDone {
            try queue.write { db in
                try db.execute(sql: "UPDATE drafts SET thumb_file = NULL WHERE id = ?", arguments: [draft.id])
            }
            if let thumb = draft.thumbFile { try? FileManager.default.removeItem(at: photoURL(thumb)) }
        }
    }

    // MARK: What the person decides

    /// "Send anyway" (a draft in `check`) or "Try again" (a refused one): the draft waits to be
    /// sent again. Send anyway goes with a new key, so the server makes a new item even when it
    /// made one for the old key.
    public func retry(_ id: String, newKey: Bool) throws {
        guard var draft = try draft(id), draft.itemID == nil else { return }
        if newKey {
            draft.key = IdempotencyKey.make().value
            draft.photoKey = IdempotencyKey.make().value
            draft.firstAttemptAt = nil
        }
        draft.state = .waiting
        draft.refusal = nil
        try save(draft)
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
/// server answers with what it made the first time. Only an answer that judges the request itself
/// (400, 403, 404, 409, 410, 413, 415, 422) marks the draft `refused` with its words;
/// `inventory.key_reused` (the draft changed after an attempt the server recorded) marks it
/// `check`. Anything else (offline, 401, 408, 429, 5xx) leaves it waiting and ends the pass, so a
/// signed-out session or a server restart never refuses what is queued. A photo file that is gone
/// from the store is skipped (the item goes without it) rather than stopping every later draft. A
/// draft leaves the store only when the server has all of it and the cache holds the item.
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
    private var stopped = false
    private var waiters: [String: [CheckedContinuation<Components.Schemas.InventoryItemDetail?, Never>]] = [:]
    /// The last refusal of each draft refused in this process (the screen that made it says why).
    private var refusals: [String: ThuisProblem] = [:]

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

    /// Whether a refusal judges the request itself, so sending it again would get the same answer.
    /// 401 (signed out), 408, 429 and 5xx say nothing about the draft: it waits.
    static func judges(_ problem: ThuisProblem) -> Bool {
        switch problem.status {
        case 400, 403, 404, 409, 410, 413, 415, 422: true
        default: false
        }
    }

    /// The person signed out (or the session ended): nothing more is sent by this sender. Their
    /// drafts stay in their folder and go when they sign in again (a new sender).
    public func stop() {
        stopped = true
    }

    /// Sends every waiting draft, in order (after a launch, a reconnect, a sign-in).
    public func sendAll() async {
        guard !stopped else { return }
        if running != nil {
            again = true
            await running?.value
            return
        }
        let task = Task { await loop() }
        running = task
        await task.value
    }

    /// Sends the waiting drafts in order (a draft never goes before the ones made earlier), and
    /// returns `id`'s item once the server has made it (the photo may still be on its way); nil
    /// when it could not be sent now. Screens that still hold a draft's id after it went find the
    /// server's item through ``InventoryDraftStore/serverID(for:)``.
    public func send(_ id: String) async -> Components.Schemas.InventoryItemDetail? {
        guard !stopped else { return nil }
        return await withCheckedContinuation { continuation in
            waiters[id, default: []].append(continuation)
            if running == nil {
                running = Task { await loop() }
            } else {
                again = true
            }
        }
    }

    /// Why the server refused `id` in this process, nil when it did not.
    public func refusal(of id: String) -> ThuisProblem? {
        refusals[id]
    }

    private func loop() async {
        repeat {
            again = false
            await sendPending()
        } while again && !stopped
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
        guard let ids = try? store.all().map(\.id) else { return }
        for id in ids {
            guard !stopped else { return }
            // Read again: the person may have edited or deleted it while the one before went.
            guard let draft = try? store.draft(id) else { continue }
            switch draft.state {
            case .refused:
                resolve(id, with: nil)
                continue
            case .check:
                // Unsettled: the person must look before anything after it is sent.
                resolve(id, with: nil)
                return
            case .waiting, .sending:
                break
            }
            do {
                let detail = try await deliver(id)
                resolve(id, with: detail)
            } catch let problem as ThuisProblem where Self.judges(problem) {
                let check = problem.reason == "inventory.key_reused" || problem.reason == "inventory.key_invalid"
                if check {
                    try? store.setState(id, .check)
                } else {
                    refusals[id] = problem
                    try? store.setState(id, .refused, refusal: hooks.text(problem))
                }
                resolve(id, with: nil)
                await hooks.changed()
                if check { return }
            } catch {
                // Offline, a lost response, signed out, or the server busy: everything waits,
                // with the same keys.
                try? store.setState(id, .waiting)
                resolve(id, with: nil)
                return
            }
        }
    }

    /// The steps that are still missing for draft `id`, in order.
    private func deliver(_ id: String) async throws -> Components.Schemas.InventoryItemDetail? {
        guard let draft = try store.draft(id) else { return nil }
        try store.markAttempt(id, at: now())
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
            try store.markCreated(id, itemID: created.id)
            detail = created
            await hooks.changed()
            // The screen that made it may go on now; the photo follows.
            if draft.photoFile != nil { resolve(id, with: created) }
        }
        // The photo as it is now: the person may have replaced or removed it meanwhile.
        guard let current = try store.draft(id), let itemID = current.itemID else { return detail }
        if let photoFile = current.photoFile, current.photoID == nil {
            let file = store.photoURL(photoFile)
            if FileManager.default.fileExists(atPath: file.path) {
                // A file that is there but cannot be read now (the phone still locked) throws:
                // the draft waits, it is not sent without its photo.
                let data = try Data(contentsOf: file)
                let photo = try await uploader.create(itemID: itemID, full: data, fileName: photoFile, key: IdempotencyKey(current.photoKey))
                try await writer.write { db in try InventoryCacheRows.apply(photo, in: db) }
                _ = try store.markPhotoSent(id, photoFile: photoFile, photoID: photo.id)
            } else {
                try store.dropMissingPhoto(id, photoFile: photoFile)
            }
        }
        if let latest = try store.draft(id), let thumbFile = latest.thumbFile, let photoID = latest.photoID, !latest.thumbDone {
            let file = store.photoURL(thumbFile)
            if FileManager.default.fileExists(atPath: file.path) {
                let data = try Data(contentsOf: file)
                let photo = try await uploader.putThumbnail(photoID: photoID, thumbnail: data)
                try await writer.write { db in try InventoryCacheRows.apply(photo, in: db) }
                try store.markThumbDone(id)
            } else {
                try store.dropMissingThumb(id)
            }
        }
        if let final = try store.draft(id), final.isComplete {
            let cached = try await writer.read { db in
                try Bool.fetchOne(db, sql: "SELECT EXISTS (SELECT 1 FROM inventory_items WHERE id = ?)", arguments: [itemID]) ?? false
            }
            if cached { try store.remove(id) }
            await hooks.changed()
        } else if let unfinished = try store.draft(id), unfinished.state == .sending {
            // Another photo came while this one went: the next pass sends it.
            try store.setState(id, .waiting)
            again = true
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
