import AppCore
import Foundation
import GRDB
import InventoryCore
import InventoryStrings
import OpenAPIRuntime
import ThuisAPI

/// The phone is offline: every edit is refused with these words, except item creates, which
/// become drafts (cache-and-sync.md, "Offline").
public struct InventoryOffline: DescribedFailure, Sendable, Hashable {
    public init() {}

    public func describe(context: ErrorContext, subject: ErrorSubject) -> ErrorCopy {
        ErrorCopy(kind: .offline, title: L10n.Inventory.Offline.title, body: L10n.Inventory.Offline.body)
    }
}

/// A new item cannot be kept: the person's folder on this phone (drafts) could not be made, so
/// there is nowhere safe to hold it until the server has it (DATA-8: never a shared temporary folder).
public struct InventoryDraftsUnavailable: DescribedFailure, Sendable, Hashable {
    public init() {}

    public func describe(context: ErrorContext, subject: ErrorSubject) -> ErrorCopy {
        ErrorCopy(kind: .server, title: L10n.Inventory.Refused.title, body: L10n.Inventory.Drafts.unavailable)
    }
}

/// The server refused a write; ``text`` is what the person reads (the reason's text, the words
/// inventory has for the operation, or the code's text).
public struct InventoryRefusal: DescribedFailure, Sendable, Hashable {
    public let problem: ThuisProblem
    public let text: String

    public init(problem: ThuisProblem, text: String) {
        self.problem = problem
        self.text = text
    }

    public func describe(context: ErrorContext, subject: ErrorSubject) -> ErrorCopy {
        ErrorCopy(kind: .server, title: L10n.Inventory.Refused.title, body: text)
    }
}

/// What the server repositories share: the client, the cache, the drafts and the account's view.
public final class InventoryServer: Sendable {
    public struct Hooks: Sendable {
        /// What the switcher shows and where the person may write, now.
        public var visibility: @Sendable () async -> InventoryVisibility
        /// The words for a refusal (core's `ProblemTexts`).
        public var text: @Sendable (ThuisProblem) -> String
        /// The cache changed: bump the screens' revision once.
        public var changed: @Sendable () async -> Void
        /// A write went through: sync soon (the response is already in the cache).
        public var afterWrite: @Sendable () async -> Void
        /// The Thuis space a new item or location goes to when nothing else says
        /// (core.md, "Where new things go"; nil when the person may not add anywhere).
        public var newThingSpace: @Sendable () async -> String?

        public init(
            visibility: @escaping @Sendable () async -> InventoryVisibility,
            text: @escaping @Sendable (ThuisProblem) -> String,
            changed: @escaping @Sendable () async -> Void,
            afterWrite: @escaping @Sendable () async -> Void,
            newThingSpace: @escaping @Sendable () async -> String?
        ) {
            self.visibility = visibility
            self.text = text
            self.changed = changed
            self.afterWrite = afterWrite
            self.newThingSpace = newThingSpace
        }
    }

    public let client: Client
    public let writer: any DatabaseWriter
    public let drafts: InventoryDraftStore?
    public let sender: InventoryDraftSender?
    public let uploader: InventoryPhotoUploader
    public let hooks: Hooks
    let now: @Sendable () -> Int64

    public init(
        client: Client,
        writer: any DatabaseWriter,
        drafts: InventoryDraftStore?,
        sender: InventoryDraftSender?,
        uploader: InventoryPhotoUploader,
        hooks: Hooks,
        now: @escaping @Sendable () -> Int64 = { epochMillis() }
    ) {
        self.client = client
        self.writer = writer
        self.drafts = drafts
        self.sender = sender
        self.uploader = uploader
        self.hooks = hooks
        self.now = now
    }

    // MARK: Reads

    func read<T: Sendable>(_ body: @escaping @Sendable (Database, InventoryVisibility) throws -> T) async throws -> T {
        let visibility = await hooks.visibility()
        return try await writer.read { db in try body(db, visibility) }
    }

    // MARK: Writes

    /// Whether `error` means the request never got an answer (offline, timeout).
    static func isTransport(_ error: any Error) -> Bool {
        if error is URLError { return true }
        if let client = error as? ClientError { return client.underlyingError is URLError }
        return false
    }

    /// Runs a server call. Transport failures become ``InventoryOffline``; a refusal other than
    /// 412 and 404 becomes ``InventoryRefusal`` (with `conflictText` for a 409 without a reason);
    /// 412 and 404 are thrown as they are, for the caller's conflict and gone handling.
    func call<T>(conflictText: String? = nil, _ body: () async throws -> T) async throws -> T {
        do {
            return try await body()
        } catch let problem as ThuisProblem {
            if problem.code == .preconditionFailed || problem.code == .notFound { throw problem }
            throw refusal(problem, conflictText: conflictText)
        } catch {
            if Self.isTransport(error) { throw InventoryOffline() }
            throw error
        }
    }

    func refusal(_ problem: ThuisProblem, conflictText: String? = nil) -> InventoryRefusal {
        if problem.code == .conflict, problem.reason == nil, let conflictText {
            return InventoryRefusal(problem: problem, text: conflictText)
        }
        return InventoryRefusal(problem: problem, text: hooks.text(problem))
    }

    /// The cache changed because of a write: the screens re-read, and a sync follows.
    func wrote() async {
        await hooks.changed()
        let afterWrite = hooks.afterWrite
        Task { await afterWrite() }
    }

    func apply(_ body: @escaping @Sendable (Database) throws -> Void) async throws {
        try await writer.write { db in try body(db) }
    }

    /// Marks a row and what hangs below it deleted in the cache at once (the next sync brings the
    /// server's tombstones, with the same effect).
    func markDeleted(_ table: String, id: String) async throws {
        let now = now()
        try await apply { db in
            try db.execute(sql: "UPDATE \(table) SET deleted_at = ? WHERE id = ? AND deleted_at IS NULL", arguments: [now, id])
            switch table {
            case "inventory_places":
                try db.execute(sql: "UPDATE inventory_containers SET deleted_at = ? WHERE place_id = ? AND deleted_at IS NULL", arguments: [now, id])
                try db.execute(sql: """
                    UPDATE inventory_items SET deleted_at = ? WHERE deleted_at IS NULL
                       AND container_id IN (SELECT id FROM inventory_containers WHERE place_id = ?)
                    """, arguments: [now, id])
            case "inventory_containers":
                try db.execute(sql: "UPDATE inventory_items SET deleted_at = ? WHERE container_id = ? AND deleted_at IS NULL", arguments: [now, id])
                try db.execute(sql: "UPDATE inventory_qr_bindings SET deleted_at = ? WHERE container_id = ? AND deleted_at IS NULL", arguments: [now, id])
            case "inventory_items":
                try db.execute(sql: "UPDATE inventory_photos SET deleted_at = ? WHERE item_id = ? AND deleted_at IS NULL", arguments: [now, id])
                try db.execute(sql: "UPDATE inventory_item_tags SET deleted_at = ? WHERE item_id = ? AND deleted_at IS NULL", arguments: [now, id])
            default:
                break
            }
        }
    }

    /// The cached version and Thuis space of a live row, nil when it is not (or no longer) cached.
    func cachedRow(_ table: String, id: String) async throws -> (version: Int64, spaceID: String, updatedAt: Int64)? {
        try await writer.read { db in
            try Row.fetchOne(
                db,
                sql: "SELECT version, space_id, updated_at FROM \(table) WHERE id = ? AND deleted_at IS NULL",
                arguments: [id]
            ).map { ($0["version"], $0["space_id"], $0["updated_at"]) }
        }
    }

    /// The drop zone container of a Thuis space.
    func dropZoneContainer(of spaceID: String) async throws -> String? {
        try await writer.read { db in
            try String.fetchOne(
                db,
                sql: "SELECT id FROM inventory_containers WHERE kind = 'drop_zone' AND space_id = ? AND deleted_at IS NULL",
                arguments: [spaceID]
            )
        }
    }

    /// The space a new thing goes to: the given one, else the shell's rule.
    func targetSpace(_ given: String?) async throws -> String {
        let visibility = await hooks.visibility()
        if let given, visibility.mayWrite(in: given) { return given }
        if let space = await hooks.newThingSpace(), visibility.mayWrite(in: space) { return space }
        if let first = visibility.writableSpacesInOrder.first { return first }
        throw InventoryRefusal(problem: ThuisProblem(status: 403, code: .forbidden), text: L10n.Inventory.Refused.noSpace)
    }
}
