import FeatureInventory
import Foundation
import InventoryCore
import InventoryNetwork
import InventoryServices
import InventoryStorage
import InventoryStrings
import Observation

/// The composition root: every app-scoped model and service, built once and wired together
/// (09 §13.2, §3.2; the wave 3 hand-off list).
///
/// Building it does no disk, keychain or network I/O (09 §3.2 step 0): the root view's `.task`
/// runs ``boot`` (`AppBoot.run()`), which waits for protected data, imports the RN preferences
/// and opens the database. In Thuis the feature's finished syncs and applied writes bump the
/// database's revision, so every screen reads again.
///
/// Build 18's household client and its local shadow, the backup and photo sync, the Vercel
/// recognition client and the app-activity handlers went with build 19 (docs/thuis/inventory.md,
/// "Retired").
///
/// Factories: ``thuis(feature:platform:preferences:)`` for the app,
/// ``preview(platform:seed:onboardingCompleted:recognizer:repositoryOverlay:)`` for `#Preview`s and the DEBUG demo,
/// ``test(resolver:keychain:preferences:openDatabase:clock:telemetry:platform:)`` for tests.
@MainActor
@Observable
public final class AppContainer {
    /// Recognises the photo at a file URL, anchored to an optional name hint.
    public typealias Recognizer = @Sendable (_ imageAt: URL, _ nameHint: String?) async -> RecognitionResult

    /// Repositories laid over the local ones.
    public typealias RepositoryOverlay = @MainActor @Sendable (LocalRepositories) -> any InventoryRepositories

    /// Where the I/O goes. Live, preview and test containers differ only here.
    public struct Dependencies: Sendable {
        public var keychain: any KeychainStore
        public var preferences: any PreferenceStoring
        /// Opens and migrates the database (the live file, or an in-memory one).
        public var openDatabase: DatabaseModel.Opener
        public var repositoryEnvironment: RepositoryEnvironment
        /// The container's `Documents` and `Library/Caches` (photos).
        public var photoPathResolver: PhotoPathResolver
        /// The timers' clock.
        public var clock: any Clock<Duration>
        public var telemetry: TelemetryReporter
        /// The boot steps that touch the system (protected data, the legacy preference import,
        /// the cache purge); nil runs the live ones (`AppBoot.Steps.live`).
        public var bootSystem: BootSystem?
        /// Epoch milliseconds.
        public var now: @Sendable () -> Int64
        /// Thuis (build 19): the inventory feature the screens read and write through; nil keeps
        /// the local repositories (the package tests and the DEBUG demos).
        public var inventory: InventoryFeature?
        /// Without ``inventory``: photo suggestions answered in the app (the DEBUG demos); nil
        /// leaves recognition not configured.
        public var recognizer: Recognizer?
        /// Without ``inventory``: what the screens use over the local repositories (the DEBUG
        /// demos' reads that fail or never answer); nil uses them as they are.
        public var repositoryOverlay: RepositoryOverlay?

        public init(
            keychain: any KeychainStore,
            preferences: any PreferenceStoring,
            openDatabase: @escaping DatabaseModel.Opener,
            repositoryEnvironment: RepositoryEnvironment = .live,
            photoPathResolver: PhotoPathResolver,
            clock: any Clock<Duration> = ContinuousClock(),
            telemetry: TelemetryReporter = .shared,
            bootSystem: BootSystem? = nil,
            now: @escaping @Sendable () -> Int64 = { epochMillis() },
            inventory: InventoryFeature? = nil,
            recognizer: Recognizer? = nil,
            repositoryOverlay: RepositoryOverlay? = nil
        ) {
            self.keychain = keychain
            self.preferences = preferences
            self.openDatabase = openDatabase
            self.repositoryEnvironment = repositoryEnvironment
            self.photoPathResolver = photoPathResolver
            self.clock = clock
            self.telemetry = telemetry
            self.bootSystem = bootSystem
            self.now = now
            self.inventory = inventory
            self.recognizer = recognizer
            self.repositoryOverlay = repositoryOverlay
        }

        // Build 19 has no live build 18 container: the app makes ``AppContainer/thuis(feature:platform:preferences:)``,
        // which never opens (or migrates) `Documents/SQLite/inventory.db` and reads no `INV…` keys.
    }

    /// Boot steps that stand in for the system ones (tests, previews).
    public struct BootSystem: Sendable {
        public var waitForProtectedData: @MainActor @Sendable () async -> Void
        public var importLegacyPreferences: @MainActor @Sendable () -> Void
        public var purgeTemporaryCaches: @Sendable () async -> Void

        public init(
            waitForProtectedData: @escaping @MainActor @Sendable () async -> Void = {},
            importLegacyPreferences: @escaping @MainActor @Sendable () -> Void = {},
            purgeTemporaryCaches: @escaping @Sendable () async -> Void = {}
        ) {
            self.waitForProtectedData = waitForProtectedData
            self.importLegacyPreferences = importLegacyPreferences
            self.purgeTemporaryCaches = purgeTemporaryCaches
        }

        /// Nothing to wait for, import or purge.
        public static let inert = BootSystem()
    }

    // MARK: Platform and configuration

    public let platform: AppPlatform
    public let telemetry: TelemetryReporter
    /// The timers' clock (the screen models take it).
    public let clock: any Clock<Duration>
    /// Epoch milliseconds (the screen models take it).
    public let now: @Sendable () -> Int64

    // MARK: Services

    public let photoPathResolver: PhotoPathResolver
    /// Item photos on disk.
    public let imageStore: ImageStore
    /// The app-scoped Quick Snap pipeline: shots keep processing after the camera closes.
    public let fastCapture: FastCapturePipeline
    /// Thuis: the inventory feature (sync, server repositories, recognition, drafts).
    public let inventory: InventoryFeature?

    // MARK: Preferences and memory

    public let preferences: any PreferenceStoring
    public let keychain: any KeychainStore
    public let recentPlaces: RecentPlacesStore
    public let categories: CategoryMemory
    /// The one Add-sheet draft.
    public let drafts: AddDraftStore

    // MARK: Models

    public let database: DatabaseModel
    public let onboarding: OnboardingModel
    public let toasts: ToastCenter
    public let repositoryProvider: RepositoryProvider
    public let boot: AppBoot
    public let router: Router
    /// The tab shell's shared drop-zone read (badge, Home card, Drop zone list).
    public let dropZone: DropZoneModel
    /// The repositories in use at each call; hand this to models created once (see
    /// ``CurrentRepositories``).
    public let repositories: CurrentRepositories

    @ObservationIgnored private var homeModel: HomeModel?
    /// The Thuis server's photo suggestions, or a demo's; nil when not configured.
    @ObservationIgnored private let recognizer: Recognizer?

    // MARK: Factories

    /// The Inventory tab's container in Thuis (docs/thuis/inventory.md, "Composition"): the
    /// screens read the cache and write to the server through `feature`; the legacy database is
    /// never opened (the import offer reads a copy), and nothing here reaches the network but the
    /// feature's client.
    ///
    /// The camera's and the library's photos go to ``thuisCaptureRoot``, not build 18's
    /// `Documents/item-photos`: an item keeps its own copy (the drafts) or the server has it, so
    /// the capture is needed only for a moment and never belongs in a backup.
    public static func thuis(feature: InventoryFeature, platform: AppPlatform, preferences: any PreferenceStoring = UserDefaults.standard) -> AppContainer {
        AppContainer(
            dependencies: Dependencies(
                keychain: InMemoryKeychain(),
                preferences: preferences,
                openDatabase: AppContainer.inMemoryDatabase,
                photoPathResolver: PhotoPathResolver(documents: thuisCaptureRoot),
                bootSystem: .inert,
                inventory: feature
            ),
            platform: platform
        )
    }

    // MARK: Rights (Thuis)

    /// Whether the person may change things in the Thuis space `thuisSpaceID`: `inventory.write`
    /// there (docs/thuis/inventory.md, "Rights"). A viewer gets no Add, Edit, Move, Delete,
    /// labels or Quick Snap. Without the feature (build 18's demos and the package tests)
    /// everything may change, as before.
    public func mayWrite(inSpace thuisSpaceID: String?) -> Bool {
        guard let inventory else { return true }
        return inventory.visibility.mayWrite(in: thuisSpaceID)
    }

    /// Whether the person may add anything anywhere (Add, Quick Snap, a new location).
    public var mayWriteAnywhere: Bool {
        guard let inventory else { return true }
        return !inventory.visibility.writableSpaces.isEmpty
    }

    /// Where Thuis's captures are written (`<root>/item-photos`): in Caches, so never in a backup,
    /// swept of anything older than a day when the tab starts and removed at sign-out.
    public nonisolated static let thuisCaptureRoot = URL.cachesDirectory.appending(path: "Thuis/capture", directoryHint: .isDirectory)

    /// A container for tests: in-memory keychain, preferences and database, and no system boot
    /// steps, unless given. Photos go under `resolver` (a temporary directory).
    public static func test(
        resolver: PhotoPathResolver,
        keychain: any KeychainStore = InMemoryKeychain(),
        preferences: any PreferenceStoring = InMemoryPreferences(),
        openDatabase: @escaping DatabaseModel.Opener = AppContainer.inMemoryDatabase,
        clock: any Clock<Duration> = ContinuousClock(),
        telemetry: TelemetryReporter = .shared,
        platform: AppPlatform = .silent()
    ) -> AppContainer {
        AppContainer(
            dependencies: Dependencies(
                keychain: keychain,
                preferences: preferences,
                openDatabase: openDatabase,
                photoPathResolver: resolver,
                clock: clock,
                telemetry: telemetry,
                bootSystem: .inert
            ),
            platform: platform
        )
    }

    /// A migrated private in-memory database.
    public nonisolated static let inMemoryDatabase: DatabaseModel.Opener = {
        let store = try DatabaseStore.inMemory()
        try await store.migrate()
        return store
    }

    /// Builds the graph over `dependencies`. Does no I/O.
    public init(dependencies: Dependencies, platform: AppPlatform) {
        let clock = dependencies.clock
        let telemetry = dependencies.telemetry
        let resolver = dependencies.photoPathResolver
        let preferences = dependencies.preferences

        self.platform = platform
        self.telemetry = telemetry
        self.clock = clock
        now = dependencies.now
        self.preferences = preferences
        keychain = dependencies.keychain
        photoPathResolver = resolver
        let inventory = dependencies.inventory
        self.inventory = inventory

        // Services. Quick Snap asks the Thuis server for suggestions; without it (the package
        // tests and most DEBUG demos) a shot simply gets none.
        let imageStore = ImageStore(resolver: resolver)
        self.imageStore = imageStore
        let recognizer: Recognizer? = if let client = inventory?.recognition {
            { url, hint in await client.recognize(imageAt: url, nameHint: hint) }
        } else {
            dependencies.recognizer
        }
        self.recognizer = recognizer
        fastCapture = FastCapturePipeline(photos: imageStore, recognizer: { storedURI in
            guard let recognizer else { return .failed(.notConfigured) }
            let url = resolver.resolve(storedURI) ?? URL(string: storedURI) ?? URL(filePath: storedURI)
            return await recognizer(url, nil)
        })

        // Preferences and memory (read lazily: nothing is read before boot imports them).
        recentPlaces = RecentPlacesStore(preferences: preferences)
        categories = CategoryMemory(preferences: preferences)
        drafts = AddDraftStore(photos: imageStore)

        // Models.
        let database = DatabaseModel(
            open: dependencies.openDatabase,
            environment: dependencies.repositoryEnvironment,
            clock: clock,
            telemetry: telemetry
        )
        self.database = database
        let onboarding = OnboardingModel(preferences: preferences)
        self.onboarding = onboarding
        toasts = ToastCenter(
            clock: clock,
            isVoiceOverRunning: platform.isVoiceOverRunning(),
            announce: platform.announceQueued
        )
        var serverRepositories: (@MainActor () -> (any InventoryRepositories)?)?
        if let inventory {
            serverRepositories = { [weak inventory] in inventory?.repositories }
        } else if let overlay = dependencies.repositoryOverlay {
            serverRepositories = { [weak database] in database?.repositories.map(overlay) }
        }
        let provider = RepositoryProvider(
            localRepositories: { [weak database] in database?.repositories },
            server: serverRepositories
        )
        repositoryProvider = provider

        let steps: AppBoot.Steps
        if let system = dependencies.bootSystem {
            steps = AppBoot.Steps(
                waitForProtectedData: system.waitForProtectedData,
                importLegacyPreferences: system.importLegacyPreferences,
                purgeTemporaryCaches: system.purgeTemporaryCaches
            )
        } else {
            steps = .live
        }
        boot = AppBoot(database: database, onboarding: onboarding, steps: steps)

        router = Router(haptics: platform.haptics, clock: clock)
        let repositories = CurrentRepositories(provider: provider)
        self.repositories = repositories
        dropZone = DropZoneModel(repositories: repositories, revision: database.revision)

        wire()
    }

    /// The wiring that must be in place before boot runs (09 §3.2 step 4).
    private func wire() {
        // Thuis: one revision per finished sync or applied write (cache-and-sync.md).
        if let inventory {
            let database = database
            inventory.onChange = { [weak database] in database?.invalidate() }
        }
    }

    // MARK: Shell inputs

    /// The root view's gate changed: deep links and quick actions are delivered once the main
    /// shell shows, and navigation resets when onboarding replays.
    public func rootPhaseChanged(_ phase: BootGate.Phase) {
        router.setAcceptsNavigation(phase == .main)
    }

    // MARK: Screen models

    /// Home's reads over the current repositories. A search that finds nothing is corrected
    /// against the inventory's own words: the cache's in Thuis, else the local database's.
    private var homeReads: HomeReads {
        let database = database
        if let inventory {
            return HomeReads(repositories: repositories, vocabulary: { [weak inventory] in
                guard let repositories = await MainActor.run(body: { inventory?.repositories }) else { return .empty }
                return try await repositories.search.vocabulary()
            })
        }
        return HomeReads(repositories: repositories, vocabulary: {
            guard let local = await MainActor.run(body: { database.repositories }) else { return .empty }
            return try await local.search.vocabulary()
        })
    }

    /// Home's model, made the first time Home shows and kept for the life of the app (the tab
    /// root never goes away while the main shell is up).
    public var home: HomeModel {
        if let homeModel { return homeModel }
        let categories = categories
        var context = HomeContext.local
        if let inventory {
            // Thuis: the inventory is on the server (no "join your household"), titled as its tab.
            context = HomeContext(
                householdName: { L10n.Inventory.tabTitle },
                connectionIsOnline: { [weak inventory] in inventory?.dependencies.account.isOnline ?? false },
                whereText: { [weak inventory] in
                    guard let inventory else { return L10n.Inventory.Where.thuis }
                    if !inventory.dependencies.account.isOnline { return L10n.Inventory.Where.offline }
                    return inventory.lastSyncError == nil ? L10n.Inventory.Where.thuis : L10n.Inventory.Sync.failed
                }
            )
        }
        let model = HomeModel(
            revision: database.revision,
            reads: homeReads,
            dropZone: dropZone,
            context: context,
            clock: clock,
            telemetry: telemetry,
            rememberCategories: { categories.rememberCategories($0) },
            announce: platform.announce
        )
        homeModel = model
        return model
    }

    /// Recognises a stored photo, anchored to a name hint (the Add sheet's `recognize`): the URI
    /// is resolved against the current container first (DECISIONS D-4). The Thuis server answers;
    /// without it (the package tests and most DEBUG demos) recognition is not configured.
    public var recognize: AddSheetModel.Recognize {
        let resolver = photoPathResolver
        let recognizer = recognizer
        return { uri, hint in
            guard let recognizer else { return .failed(.notConfigured) }
            let url = resolver.resolve(uri) ?? URL(string: uri) ?? URL(filePath: uri)
            return await recognizer(url, hint)
        }
    }

    /// Onboarding's Welcome (RN app/onboarding.tsx). Finishing flips ``onboarding`` and so the gate.
    public func makeOnboardingFlow() -> OnboardingFlowModel {
        OnboardingFlowModel(onboarding: onboarding, telemetry: telemetry)
    }

    /// The camera permission gate for the capture screen or the Scan tab.
    public func makeCameraPermission(purpose: CameraPermissionPurpose) -> CameraPermissionModel {
        CameraPermissionModel(
            purpose: purpose,
            readAuthorization: platform.cameraAuthorization,
            requestAccess: platform.requestCameraAccess,
            telemetry: telemetry
        )
    }
}
