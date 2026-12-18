import AppCore
import Foundation
import InventoryStrings
import Observation
import OpenAPIRuntime
import OpenAPIURLSession
import SwiftUI
import ThuisAPI
import UIKit

/// The composition root (docs/thuis/README.md, "How the areas meet"): config, session, client,
/// cache, connectivity and the router for the process; per signed-in person a ``SignedInScope``
/// with `/me`, the switcher, notifications, the event stream and each feature, in that order.
@MainActor
@Observable
final class ThuisContainer: SessionLifecycle {
    let config: ThuisConfig
    let session: SessionModel
    let client: Client
    let connectivity: Connectivity
    let signIn: SignInCoordinator
    let router: ThuisRouter
    /// The app's version for Account ("Thuis 0.3.0 (19)") and the User-Agent.
    let appVersion: String
    /// Demo mode (Debug `-demo YES`): no Keychain, no network.
    let isDemo: Bool

    /// The signed-in person's world; nil while signed out.
    private(set) var scope: SignedInScope?
    /// The cache could not be opened even after starting over (no space left): the app runs
    /// without it, from the network.
    private(set) var cacheUnavailable = false
    /// A Voorraad inventory is on this phone (migration.md): the sign-in screen says it is safe.
    private(set) var hasLegacyInventory = false

    @ObservationIgnored private let files: ThuisFiles?
    @ObservationIgnored private var cache: ThuisCache?
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let entries: [ThuisFeatureEntry]
    @ObservationIgnored private var launched = false

    init(
        config: ThuisConfig,
        store: any SessionStore,
        transport: any ClientTransport,
        files: ThuisFiles?,
        defaults: UserDefaults,
        isDemo: Bool,
        entries: [ThuisFeatureEntry] = ThuisFeatureCatalog.entries
    ) {
        self.config = config
        self.files = files
        self.defaults = defaults
        self.isDemo = isDemo
        self.entries = entries
        appVersion = Self.version()
        connectivity = Connectivity()
        session = SessionModel(config: config, store: store)
        client = ThuisClientFactory.make(
            config: config,
            session: session,
            appVersion: appVersion,
            connectivity: connectivity,
            transport: transport
        )
        signIn = SignInCoordinator(session: session, config: config)
        router = ThuisRouter(config: config)
        session.attach(client: client)
        session.lifecycle = self
        router.container = self
    }

    /// The app's container: production in Release; in Debug the development origin, the dev
    /// session and demo mode when asked for (ThuisDevLaunch, dev-loop.md).
    static func live() -> ThuisContainer {
        let device = UIDevice.current
        let language = Bundle.main.preferredLocalizations.first == "nl" ? "nl" : "en"
        let platform = device.userInterfaceIdiom == .pad ? "ipados" : "ios"
        var origin = ThuisConfig.productionOrigin
        var isDemo = false
        #if DEBUG
        origin = ThuisDevLaunch.origin ?? origin
        isDemo = ThuisDevLaunch.isDemo
        #endif
        let config = ThuisConfig(origin: origin, deviceName: device.name, language: language, platform: platform)
        #if DEBUG
        if isDemo {
            return ThuisContainer(
                config: config,
                store: InMemorySessionStore(),
                transport: DemoTransport.make(),
                files: nil,
                defaults: DemoDefaults.make(),
                isDemo: true
            )
        }
        #endif
        return ThuisContainer(
            config: config,
            store: KeychainSessionStore(),
            transport: ThuisClientFactory.liveTransport(),
            files: try? ThuisFiles.live(),
            defaults: .standard,
            isDemo: false
        )
    }

    // MARK: Launch

    /// Opens the cache, reads the Keychain and signs in from it when it can (no network before the
    /// shell shows; `/me` refreshes behind it).
    func launch() async {
        guard !launched else { return }
        launched = true
        connectivity.startMonitoring()
        openCache()
        hasLegacyInventory = LegacyInventoryProbe.hasInventory()
        #if DEBUG
        if isDemo {
            try? await session.use(DemoTransport.session(origin: config.origin))
            return
        }
        if await ThuisDevLaunch.signIn(container: self) { return }
        #endif
        await session.restore()
    }

    private func openCache() {
        let schemas: [any CacheSchema.Type] = entries.flatMap(\.schemas)
        do {
            if let files {
                cache = try files.openCache(schemas: schemas)
            } else {
                cache = try ThuisCache.inMemory(schemas: schemas)
            }
        } catch {
            cache = try? ThuisCache.inMemory(schemas: schemas)
            cacheUnavailable = true
        }
    }

    // MARK: SessionLifecycle

    func sessionStarted(_ session: ThuisSession, signedInNow: Bool) async {
        scope?.stop()
        scope = nil
        guard var cache else { return }
        // Another person's cache (or one nobody owns, which a late request of the last person may
        // have written into) goes before anything of this person is shown or stored.
        do {
            try await cache.adopt(userID: session.userID)
        } catch {
            // It could not be erased (no space left): this person never sees the last one's data;
            // they run on an empty cache in memory until the next launch.
            guard let fresh = try? ThuisCache.inMemory(schemas: entries.flatMap(\.schemas)) else { return }
            _ = try? await fresh.adopt(userID: session.userID)
            cache = fresh
            self.cache = fresh
            cacheUnavailable = true
        }
        let scope = SignedInScope(
            session: session,
            container: self,
            cache: cache,
            localDataDirectory: localDataDirectory(for: session.userID),
            defaults: defaults,
            entries: entries
        )
        await scope.prepare(waitForMe: signedInNow)
        // A 401 while preparing (an expired session's `/me`) already signed out.
        guard await self.session.currentToken() == session.token else { return }
        self.scope = scope
        scope.start()
        router.signedIn()
    }

    func sessionEnded(_ reason: SignedOutReason, eraseCache: Bool) async {
        scope?.stop()
        scope = nil
        // Nothing the last person had open comes back for whoever signs in next.
        router.sessionEnded()
        if eraseCache {
            try? await cache?.eraseAll()
            eraseFiles()
        }
    }

    /// The person's folder for what exists only on this phone (inventory's drafts). Nil when it
    /// cannot be made: drafts are then not kept at all rather than put where iOS purges them or
    /// another person would find them (a shared temporary folder). Demo mode has no files and
    /// keeps its drafts in a temporary folder; it has no real data.
    private func localDataDirectory(for userID: String) -> URL? {
        guard let files else {
            return isDemo ? FileManager.default.temporaryDirectory.appending(path: "thuis-demo-local", directoryHint: .isDirectory) : nil
        }
        return try? files.localDataDirectory(for: userID)
    }

    /// What this phone kept of the person beside the cache, which sign-out removes too (Privacy:
    /// "The copy is removed when you sign out"): each area's files (downloaded photos), and
    /// anything the system's URL cache kept from before the client stopped using one.
    private func eraseFiles() {
        for entry in entries { entry.eraseFiles?() }
        // Receipts build 19 opened in Returns (build 20 has none): kept for one build, so a phone
        // updated from 19 still loses them when the person signs out.
        let tmp = FileManager.default.temporaryDirectory
        for name in (try? FileManager.default.contentsOfDirectory(atPath: tmp.path)) ?? [] where name.hasPrefix("returns-receipt-") {
            try? FileManager.default.removeItem(at: tmp.appending(path: name, directoryHint: .isDirectory))
        }
        URLCache.shared.removeAllCachedResponses()
    }

    func unsentCount() -> Int {
        scope?.unsentCount() ?? 0
    }

    // MARK: Scene

    func activityChanged(_ phase: ScenePhase) {
        switch phase {
        case .active: scope?.foreground()
        case .background: scope?.background()
        default: break
        }
    }

    private static func version() -> String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "0"
        let build = info?["CFBundleVersion"] as? String ?? "0"
        return "\(short) (\(build))"
    }
}

/// Everything that belongs to one signed-in person. Made at sign-in (or launch), dropped at
/// sign-out or a 401.
@MainActor
@Observable
final class SignedInScope {
    let session: ThuisSession
    let account: AccountModel
    let notifications: NotificationsModel
    let problemTexts: ProblemTexts
    let dependencies: ThuisDependencies
    /// The features this build has, in the catalog's order, with their views.
    let parts: [ThuisFeatureParts]
    /// A notice the shell shows once (the space that went away).
    var notice: String?

    @ObservationIgnored private let stream: EventStream
    @ObservationIgnored private weak var container: ThuisContainer?
    @ObservationIgnored private var started = false
    /// `/me` came from the network while preparing (no second request at start).
    @ObservationIgnored private var meIsFresh = false

    init(
        session: ThuisSession,
        container: ThuisContainer,
        cache: ThuisCache,
        localDataDirectory: URL?,
        defaults: UserDefaults,
        entries: [ThuisFeatureEntry]
    ) {
        self.session = session
        self.container = container
        let me = MeModel(userID: session.userID, client: container.client, cache: cache)
        account = AccountModel(
            userID: session.userID,
            meModel: me,
            switcher: SpaceSwitcherModel(userID: session.userID, defaults: defaults),
            connectivity: container.connectivity
        )
        notifications = NotificationsModel(client: container.client, language: container.config.language)
        problemTexts = .thuis(language: container.config.language)
        let dependencies = ThuisDependencies(
            config: container.config,
            client: container.client,
            cache: cache,
            problemTexts: problemTexts,
            account: account,
            localDataDirectory: localDataDirectory
        )
        self.dependencies = dependencies
        parts = entries.map { $0.make(dependencies) }
        let relay = MessageRelay()
        stream = EventStream(client: container.client) { message in relay.target?(message) }
        relay.target = { [weak self] message in self?.receive(message) }
    }

    /// The cached `/me` at once; the network one too when there is none yet (a first sign-in) or
    /// `waitForMe` (a sign-in just now), else behind the shell.
    func prepare(waitForMe: Bool) async {
        await account.meModel.loadCached()
        account.reconcile()
        if account.me == nil || waitForMe {
            meIsFresh = await account.meModel.refresh()
            account.reconcile()
        }
        takeGoneSpace()
    }

    func start() {
        guard !started else { return }
        started = true
        Task {
            if !meIsFresh { await refreshMeAndTell() }
            await notifications.load()
        }
        for part in parts {
            let feature = part.feature
            Task { await feature.start() }
        }
        let stream = stream
        Task { await stream.start() }
    }

    func stop() {
        let stream = stream
        Task { await stream.stop() }
        for part in parts { part.feature.stop() }
        notifications.clear()
    }

    func foreground() {
        guard started else { return }
        Task {
            await refreshMeAndTell()
            await notifications.refreshCount()
        }
        for part in parts {
            let feature = part.feature
            Task { await feature.start() }
        }
        let stream = stream
        Task { await stream.start() }
    }

    func background() {
        let stream = stream
        Task { await stream.stop() }
    }

    func unsentCount() -> Int {
        parts.reduce(0) { $0 + $1.feature.unsentCount() }
    }

    /// The views of the modules `/me` lists and this build has, in the server's order.
    var tabs: [(module: ThuisModule, views: any ThuisFeatureViews)] {
        account.modules.compactMap { module in
            parts.first { $0.views.key == module.key }.map { (module, $0.views) }
        }
    }

    func feature(_ key: ThuisModuleKey) -> ThuisFeatureParts? {
        parts.first { $0.feature.key == key }
    }

    // MARK: Events (cache-and-sync.md, "Live updates")

    private func receive(_ message: EventStreamMessage) {
        switch message {
        case .event(let event):
            if event.type == "identity.session_revoked", event.entityID == session.sessionID || event.entityID == account.me?.session.id {
                Task { await account.meModel.refresh() }
            } else if event.module == "space" || event.module == "person" {
                Task { await refreshMeAndTell() }
            }
        case .reset:
            Task {
                await refreshMeAndTell()
                await notifications.load()
            }
        case .closed(.accessLost):
            // One `/me`: its 401 signs out; anything else means the stream may come back.
            let stream = stream
            Task {
                await account.meModel.refresh()
                if container?.scope === self { await stream.start() }
            }
        case .closed:
            break
        }
        notifications.receive(message)
        for part in parts { part.feature.receive(message) }
    }

    private func refreshMeAndTell() async {
        await account.refreshMe()
        takeGoneSpace()
    }

    /// A space the switcher fell back from becomes the shell's notice.
    private func takeGoneSpace() {
        guard let gone = account.goneSpace else { return }
        account.goneSpace = nil
        notice = L10n.Thuis.Spaces.gone(name: gone)
    }
}

/// Hands the event stream's messages to the scope, which exists only after the stream is made.
@MainActor
private final class MessageRelay {
    var target: ((EventStreamMessage) -> Void)?
}
