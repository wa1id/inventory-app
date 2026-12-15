import AppCore
import Foundation
import GRDB
import ThuisAPI

/// Why a sync runs (docs/thuis/cache-and-sync.md, "When").
public enum InventorySyncTrigger: String, Sendable, Hashable, CaseIterable {
    case launch
    case foreground
    case afterWrite
    case event
    case pullToRefresh
    case reset
    case scopeChanged
    /// The phone is online again after being offline.
    case reconnect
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

/// The sync loop (docs/thuis/cache-and-sync.md, "The sync loop", rules 1 to 9).
///
/// One sync at a time: a trigger while one runs queues exactly one more, which every later
/// trigger joins until it starts. Each page is one transaction; the cursor is stored only with the
/// last page's, so a sync that stops half-way starts again from the old cursor next time and the
/// version rule makes the replay harmless.
public actor InventorySyncEngine: InventorySyncing {
    /// What the engine reads from the account each time it starts a sync.
    public struct Hooks: Sendable {
        /// The switcher's selection now (for `scope=all`).
        public var selection: @Sendable () async -> SpaceSelection
        /// The cache changed: bump the screens' revision (once per finished sync, never per page).
        public var changed: @Sendable () async -> Void
        /// A 403 on the sync: the cache was dropped; refresh `/me` (a role may have changed).
        public var forbidden: @Sendable () async -> Void

        public init(
            selection: @escaping @Sendable () async -> SpaceSelection,
            changed: @escaping @Sendable () async -> Void,
            forbidden: @escaping @Sendable () async -> Void
        ) {
            self.selection = selection
            self.changed = changed
            self.forbidden = forbidden
        }
    }

    /// Tombstones older than this leave the cache (rule 7).
    public static let tombstoneLifetime: TimeInterval = 30 * 24 * 60 * 60
    /// `sync_restart` answers in a row before the sync gives up until the next trigger.
    static let maxRestarts = 3

    private let client: Client
    private let writer: any DatabaseWriter
    private let hooks: Hooks
    private let pageLimit: Int32
    private let now: @Sendable () -> Date

    private var running: Task<Void, any Error>?
    private var queued: Task<Void, any Error>?
    /// The session ended: no sync starts and no page is written any more (a page that arrives
    /// after sign-out must not land in the next person's cache).
    private var stopped = false
    /// Finished syncs (for tests and the "updated" line).
    public private(set) var completedSyncs = 0

    public init(
        client: Client,
        writer: any DatabaseWriter,
        hooks: Hooks,
        pageLimit: Int32 = 500,
        now: @escaping @Sendable () -> Date = { Date() }
    ) {
        self.client = client
        self.writer = writer
        self.hooks = hooks
        self.pageLimit = pageLimit
        self.now = now
    }

    /// Stops for good: the run in progress writes no further page, and later triggers do nothing.
    public func stop() {
        stopped = true
    }

    public func sync(_ trigger: InventorySyncTrigger) async throws {
        if stopped { throw CancellationError() }
        let task: Task<Void, any Error>
        if let running {
            if let queued {
                task = queued
            } else {
                let next = makeRun(after: running)
                queued = next
                task = next
            }
        } else {
            let next = makeRun(after: nil)
            running = next
            task = next
        }
        try await task.value
    }

    private func makeRun(after previous: Task<Void, any Error>?) -> Task<Void, any Error> {
        Task.detached { [self] in
            if let previous {
                _ = try? await previous.value
                await promoteQueued()
            }
            let outcome: Result<Void, any Error>
            do {
                try await performSync()
                outcome = .success(())
            } catch {
                outcome = .failure(error)
            }
            await finishRun()
            try outcome.get()
        }
    }

    private func promoteQueued() {
        running = queued
        queued = nil
    }

    private func finishRun() {
        if queued == nil { running = nil }
    }

    /// One sync: the stored cursor's first page, then every next page.
    private func performSync() async throws {
        var restarts = 0
        while true {
            do {
                try await pullAllPages()
                completedSyncs += 1
                await hooks.changed()
                return
            } catch let problem as ThuisProblem where problem.reason == "inventory.sync_restart" && restarts < Self.maxRestarts {
                // Rule 8: throw the page token away and start again from the stored cursor.
                restarts += 1
            } catch let problem as ThuisProblem where problem.code == .forbidden {
                // Rule 8: the person lost access: drop the inventory cache (drafts are elsewhere).
                try await writer.write { db in try InventoryCacheSchema.erase(db) }
                await hooks.changed()
                await hooks.forbidden()
                throw problem
            }
        }
    }

    private func pullAllPages() async throws {
        let selection = await hooks.selection()
        let cursor = try await writer.read { db in try InventoryCacheSchema.cursor(db) }
        var query = InventorySyncRequest.firstPage(cursor: cursor, selection: selection, limit: pageLimit)
        while true {
            let output = try await client.inventorySyncPull(query: query)
            let page = try output.value { try $0.ok.body.json }
            if stopped { throw CancellationError() }
            let isLast = page.nextPage == nil
            let nowMillis = millis(now())
            let cutoff = nowMillis - Int64(Self.tombstoneLifetime * 1000)
            try await writer.write { db in
                if page.reset {
                    // Rule 2: everything goes, the cursor too; the pages that follow are a full sync.
                    try InventoryCacheSchema.erase(db)
                }
                try InventoryCacheRows.apply(page, in: db)
                if isLast {
                    try InventoryCacheRows.purgeTombstones(before: cutoff, in: db)
                    try InventoryCacheSchema.storeCursor(page.cursor, syncedAt: nowMillis, in: db)
                }
            }
            guard let next = page.nextPage else { return }
            query = InventorySyncRequest.nextPage(next)
        }
    }
}
