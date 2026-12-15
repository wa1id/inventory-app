import AppCore
import Foundation
import GRDB
import InventoryCore
import Observation
import ThuisAPI

/// The inventory module (docs/thuis/inventory.md): syncs the cache, receives events, sends
/// drafts, opens `inventory://c/<token>` and Quick Snap's quick action. The app's composition
/// (InventoryAppModels' `AppContainer`) reads ``repositories`` and sets ``onChange`` to its
/// revision, so screens re-read once per finished sync or applied write.
@MainActor
public final class InventoryFeature: ThuisFeature {
    public nonisolated static let quickSnapAction = "com.wystudio.inventory.quickSnap"

    public let key: ThuisModuleKey = .inventory
    public let dependencies: ThuisDependencies
    public let engine: InventorySyncEngine
    public let server: InventoryServer
    public let repositories: ServerInventoryRepositories
    public let photoFiles: InventoryPhotoFiles
    public let recognition: InventoryRecognitionClient
    public let drafts: InventoryDraftStore?
    public let sender: InventoryDraftSender?

    /// The screens' revision bump (the app's `DatabaseModel.invalidate`).
    public var onChange: @MainActor () -> Void = {}
    /// Opens a container scanned or linked by its label token (the app's router).
    public var openLabel: (@MainActor (String) -> Void)?
    /// Starts Quick Snap (the app's router).
    public var openQuickSnap: (@MainActor () -> Void)?
    /// The person's last chosen space for new things (Quick Snap's "Into", a new location).
    public var rememberedSpace: String? {
        get { UserDefaults.standard.string(forKey: rememberedKey) }
        set { UserDefaults.standard.set(newValue, forKey: rememberedKey) }
    }

    /// When the last sync finished; nil before the first.
    public private(set) var lastSynced: Date?
    /// The last sync's failure, nil after a good one.
    public private(set) var lastSyncError: (any Error)?

    private var debounce: Task<Void, Never>?
    private var observing = false
    /// The session ended (sign-out, a 401): this feature sends and syncs nothing more.
    private var stopped = false
    private var lastScope: Components.Schemas.SpaceScope??
    private var lastVisibility: InventoryVisibility?
    private var lastOnline: Bool?
    private var rememberedKey: String { "thuis.inventory.\(dependencies.account.userID).space" }

    public static func make(_ dependencies: ThuisDependencies) -> InventoryFeature {
        InventoryFeature(dependencies: dependencies)
    }

    public init(
        dependencies: ThuisDependencies,
        photoDirectory: URL = InventoryPhotoFiles.defaultDirectory,
        drafts: InventoryDraftStore? = nil
    ) {
        self.dependencies = dependencies
        dependencies.problemTexts.register(InventoryProblemTextProvider())
        let client = dependencies.client
        let writer = dependencies.cache.writer
        let files = InventoryPhotoFiles(client: client, directory: photoDirectory)
        photoFiles = files
        let uploader = InventoryPhotoUploader(client: client, files: files)
        recognition = InventoryRecognitionClient(client: client, language: dependencies.config.language)
        let store = drafts ?? dependencies.localDataDirectory.flatMap { try? InventoryDraftStore(directory: $0) }
        self.drafts = store

        // The hooks reach back to this feature on the main actor; it outlives every caller.
        let box = InventoryFeatureBox()
        let texts = dependencies.problemTexts
        let changed: @Sendable () async -> Void = { @MainActor in box.feature?.onChange() }
        let visibility: @Sendable () async -> InventoryVisibility = {
            @MainActor in box.feature?.visibility ?? .none
        }
        engine = InventorySyncEngine(
            client: client,
            writer: writer,
            hooks: .init(
                selection: { @MainActor in box.feature?.dependencies.account.selection ?? .mySpaces },
                changed: changed,
                forbidden: { @MainActor in await box.feature?.dependencies.account.refreshMe() }
            )
        )
        sender = store.map { store in
            InventoryDraftSender(
                store: store,
                client: client,
                writer: writer,
                uploader: uploader,
                hooks: .init(text: { texts.text(for: $0) }, changed: changed)
            )
        }
        let engine = engine
        server = InventoryServer(
            client: client,
            writer: writer,
            drafts: store,
            sender: sender,
            uploader: uploader,
            hooks: .init(
                visibility: visibility,
                text: { texts.text(for: $0) },
                changed: changed,
                afterWrite: { try? await engine.sync(.afterWrite) },
                newThingSpace: { @MainActor in box.feature?.newThingSpace() }
            )
        )
        repositories = ServerInventoryRepositories(server: server)
        box.feature = self
    }

    // MARK: Where new things go

    /// core.md, "Where new things go": the chosen space, the remembered one, the only writable
    /// one; with several and none remembered, the personal space (Quick Snap shows "Into" and lets
    /// the person change it, so it never asks twice in a row).
    public func newThingSpace() -> String? {
        guard let me = dependencies.account.me else { return nil }
        switch NewThingSpace.resolve(
            permission: InventoryVisibility.writePermission, me: me,
            selection: dependencies.account.selection, remembered: rememberedSpace
        ) {
        case .space(let id): return id
        case .ask(let options):
            if let personal = me.personalSpace?.id, options.contains(personal) { return personal }
            return options.first
        case .none: return nil
        }
    }

    /// What the switcher shows and where the person may write.
    public var visibility: InventoryVisibility {
        InventoryVisibility(me: dependencies.account.me, selection: dependencies.account.selection)
    }

    // MARK: ThuisFeature

    public func start() async {
        guard !stopped else { return }
        observeAccount()
        await sync(.launch)
        // A 401 on the sync ended the session: nothing goes out under it any more.
        guard !stopped else { return }
        await sender?.sendAll()
    }

    /// The session ended: the debounce, the sync engine and the draft sender stop for good (a new
    /// feature is made at the next sign-in). Drafts stay in the person's folder.
    public func stop() {
        stopped = true
        debounce?.cancel()
        debounce = nil
        let engine = engine
        let sender = sender
        Task {
            await engine.stop()
            await sender?.stop()
        }
    }

    /// Runs a sync now and records how it went (pull to refresh awaits it).
    public func sync(_ trigger: InventorySyncTrigger) async {
        guard !stopped else { return }
        do {
            try await engine.sync(trigger)
            lastSynced = Date()
            lastSyncError = nil
        } catch {
            lastSyncError = error
        }
    }

    public func receive(_ message: EventStreamMessage) {
        switch message {
        case .reset:
            Task { await sync(.reset) }
        case .event(let event):
            guard ["inventory", "space", "person"].contains(event.module) else { return }
            debounce?.cancel()
            debounce = Task { [weak self] in
                try? await Task.sleep(for: .seconds(1))
                guard !Task.isCancelled, let self else { return }
                await self.sync(.event)
            }
        case .closed:
            break
        }
    }

    public func open(_ url: URL) -> Bool {
        guard url.scheme == "inventory", url.host == "c", let token = parseQrPayload(url.absoluteString) else { return false }
        openLabel?(token)
        return openLabel != nil
    }

    public func handleQuickAction(_ type: String) -> Bool {
        guard type == Self.quickSnapAction, let openQuickSnap else { return false }
        openQuickSnap()
        return true
    }

    public func unsentCount() -> Int {
        drafts?.unsentCount() ?? 0
    }

    // MARK: The switcher

    /// Every change of `/me` or the switcher re-reads the screens; a change of the sync scope
    /// (All on or off) syncs with the one cursor (cache-and-sync.md, "Scope").
    private func observeAccount() {
        guard !observing else { return }
        observing = true
        track()
    }

    private func track() {
        guard !stopped else { return }
        let account = dependencies.account
        let (visibility, online) = withObservationTracking {
            (InventoryVisibility(me: account.me, selection: account.selection), account.isOnline)
        } onChange: { [weak self] in
            Task { @MainActor [weak self] in self?.track() }
        }
        let scope = account.selection.inventorySyncScope
        let wasOnline = lastOnline
        defer {
            lastVisibility = visibility
            lastScope = .some(scope)
            lastOnline = online
        }
        // Online again (a path came back, or a request got an answer after failing): the drafts
        // made meanwhile go now, and the cache catches up (cache-and-sync.md, "Drafts").
        if wasOnline == false, online {
            Task {
                await sync(.reconnect)
                guard !stopped else { return }
                await sender?.sendAll()
            }
        }
        guard let previous = lastVisibility else { return }
        if previous != visibility { onChange() }
        if let lastScope, lastScope != scope {
            Task { await sync(.scopeChanged) }
        }
    }
}

/// The feature, weakly, for the hooks of its services (which run off the main actor).
@MainActor
final class InventoryFeatureBox {
    weak var feature: InventoryFeature?
}
