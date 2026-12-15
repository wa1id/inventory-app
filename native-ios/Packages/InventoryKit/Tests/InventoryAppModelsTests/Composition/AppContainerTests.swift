import Foundation
import InventoryCore
import InventoryServices
import InventoryStorage
import InventoryTestSupport
import Synchronization
import Testing
@testable import InventoryAppModels

// The composition root (09 §13.2, §3.2): the wave 3 integration test, extended to the real
// AppContainer. Names carry the Composition prefix.

/// Records every keychain call.
private final class CompositionRecordingKeychain: KeychainStore {
    private let inner = InMemoryKeychain()
    private let calls = Mutex<[String]>([])

    var log: [String] { calls.withLock { $0 } }

    func string(forKey key: String) throws(KeychainError) -> String? {
        calls.withLock { $0.append("get \(key)") }
        return try inner.string(forKey: key)
    }

    func set(_ value: String, forKey key: String) throws(KeychainError) {
        calls.withLock { $0.append("set \(key)") }
        try inner.set(value, forKey: key)
    }

    func delete(forKey key: String) {
        calls.withLock { $0.append("delete \(key)") }
        inner.delete(forKey: key)
    }
}

/// Records every preference call.
private final class CompositionRecordingPreferences: PreferenceStoring {
    private let inner: InMemoryPreferences
    private let calls = Mutex<[String]>([])

    init(_ values: [String: String] = [:]) {
        inner = InMemoryPreferences(values)
    }

    var log: [String] { calls.withLock { $0 } }

    func storedString(forKey key: String) -> String? {
        calls.withLock { $0.append("read \(key)") }
        return inner.storedString(forKey: key)
    }

    func setString(_ value: String, forKey key: String) {
        calls.withLock { $0.append("write \(key)") }
        inner.setString(value, forKey: key)
    }

    func removeValue(forKey key: String) {
        calls.withLock { $0.append("remove \(key)") }
        inner.removeValue(forKey: key)
    }
}

/// Counts calls from any isolation domain.
private final class CompositionCounter: Sendable {
    private let value = Mutex(0)
    var count: Int { value.withLock { $0 } }
    func increment() { value.withLock { $0 += 1 } }
}

/// A container over temporary directories, with its keychain, preferences and opens recorded.
@MainActor
private struct CompositionFixture {
    let directory: TemporaryDirectory
    let keychain = CompositionRecordingKeychain()
    let preferences: CompositionRecordingPreferences
    let opens = CompositionCounter()
    let telemetry = RecordingTelemetry()
    let container: AppContainer

    init(onboardingCompleted: Bool = false, clock: any Clock<Duration> = ContinuousClock()) throws {
        let directory = try TemporaryDirectory(prefix: "composition")
        self.directory = directory
        preferences = CompositionRecordingPreferences(onboardingCompleted ? [PreferenceKey.onboardingCompleted: "true"] : [:])
        let opens = opens
        container = AppContainer.test(
            resolver: PhotoPathResolver(documents: directory.documents, caches: directory.caches),
            keychain: keychain,
            preferences: preferences,
            openDatabase: {
                opens.increment()
                let store = try DatabaseStore.temporary()
                try await store.migrate()
                return store
            },
            clock: clock,
            telemetry: TelemetryReporter(sink: telemetry)
        )
    }
}

@Suite("AppContainer")
@MainActor
struct CompositionAppContainerTests {
    @Test("building the container does no disk, keychain or preference I/O")
    func noIOBeforeBoot() async throws {
        let fixture = try CompositionFixture()
        let app = fixture.container

        #expect(fixture.opens.count == 0)
        #expect(fixture.keychain.log.isEmpty)
        #expect(fixture.preferences.log.isEmpty)
        #expect(fixture.directory.contents(of: "Documents").isEmpty)
        #expect(app.database.status == .loading)
        #expect(app.boot.phase == .booting)
        #expect(app.boot.progress == .notStarted)
        #expect(app.onboarding.status == .loading)

        // The stable repositories exist from the start and say "not ready" until the database opens.
        await #expect(throws: CurrentRepositoriesNotReady.self) {
            _ = try await app.repositories.spaces.listWithCounts()
        }
        #expect(fixture.opens.count == 0)

        await app.boot.run()
        #expect(fixture.opens.count == 1)
        // Build 18 read the household session and the backup account here; nothing reads the
        // keychain now.
        #expect(fixture.keychain.log.isEmpty)
        #expect(fixture.preferences.log.contains("read \(PreferenceKey.onboardingCompleted)"))
    }

    @Test("one boot reaches the onboarding gate, then the main shell, over the local repositories")
    func bootsToReady() async throws {
        let fixture = try CompositionFixture()
        let app = fixture.container

        await app.boot.run()
        #expect(app.database.status == .ready)
        #expect(app.boot.phase == .onboarding)
        #expect(app.repositoryProvider.repositories is LocalRepositories)

        app.onboarding.complete()
        #expect(app.boot.phase == .main)
        app.rootPhaseChanged(app.boot.phase)
        #expect(app.router.acceptsNavigation)
    }

    @Test("a failed open shows the failure gate, and Try again reaches the onboarding gate")
    func retryReachesOnboarding() async throws {
        let directory = try TemporaryDirectory(prefix: "composition")
        let failures = CompositionCounter()
        let app = AppContainer.test(
            resolver: PhotoPathResolver(documents: directory.documents, caches: directory.caches),
            openDatabase: {
                failures.increment()
                if failures.count == 1 { throw ShellTestError("migrate") }
                return try await AppContainer.inMemoryDatabase()
            }
        )
        await app.boot.run()
        #expect(app.boot.phase == .failed)
        #expect(app.repositoryProvider.repositories == nil)

        await app.database.retry()
        #expect(app.database.status == .ready)
        #expect(app.boot.phase == .onboarding)
        #expect(app.repositoryProvider.repositories != nil)
    }

    @Test("the stable repositories read and write the local database")
    func forwarderReadsLocal() async throws {
        let fixture = try CompositionFixture(onboardingCompleted: true)
        let app = fixture.container
        await app.boot.run()

        let repositories = app.repositories
        _ = try await repositories.spaces.create(CreateSpaceInput(name: "Garage", icon: "🧰", color: "#5B8DEF"))
        #expect(try await repositories.spaces.listWithCounts().map(\.space.name) == ["Garage"])
    }

    @Test("Home is made once over the stable repositories")
    func homeIsMadeOnce() async throws {
        let fixture = try CompositionFixture(onboardingCompleted: true)
        let app = fixture.container
        await app.boot.run()

        let home = app.home
        #expect(app.home === home)
        #expect(home.dropZone === app.dropZone)
        home.focusChanged(true, revision: app.database.revision)
        app.dropZone.focusChanged(true, revision: app.database.revision)
        await ShellWait.until("Home's first read") { home.spaces.data != nil && !app.dropZone.loading }
        #expect(home.spaces.data?.isEmpty == true)
        #expect(!home.paired)
    }

    @Test("the router waits for the main shell before opening a deep link")
    func gate() async throws {
        let fixture = try CompositionFixture()
        let app = fixture.container
        app.rootPhaseChanged(app.boot.phase)
        app.router.open(try #require(URL(string: "inventory://c/abc")))
        await app.boot.run()
        app.rootPhaseChanged(app.boot.phase)
        #expect(app.router.pendingExternalRequest == .deepLink(.label(token: "abc")))
        app.onboarding.complete()
        app.rootPhaseChanged(app.boot.phase)
        #expect(app.router.path(.home).map(\.route) == [.label(token: "abc")])
    }

    @Test("helpers for the screens: camera permission from the platform, recognition off without the Thuis server")
    func helpers() async throws {
        let fixture = try CompositionFixture()
        let app = fixture.container
        let permission = app.makeCameraPermission(purpose: .scan)
        #expect(permission.authorization == .authorized)
        let result = await app.recognize("file:///nowhere/a.webp", nil)
        #expect(result == .failed(.notConfigured))
    }

    @Test("recognition gets the stored photo in the current container, with the Add sheet's hint")
    func recognizerResolvesStalePaths() async throws {
        let directory = try TemporaryDirectory(prefix: "composition")
        let resolver = PhotoPathResolver(documents: directory.documents, caches: directory.caches)
        try FileManager.default.createDirectory(at: resolver.itemPhotosDirectory, withIntermediateDirectories: true)
        let photo = resolver.itemPhotosDirectory.appending(path: "x.webp")
        try Data("RIFF".utf8).write(to: photo)
        let asked = Mutex<[String]>([])
        let app = AppContainer(
            dependencies: AppContainer.Dependencies(
                keychain: InMemoryKeychain(),
                preferences: InMemoryPreferences(),
                openDatabase: AppContainer.inMemoryDatabase,
                photoPathResolver: resolver,
                bootSystem: .inert,
                recognizer: { url, hint in
                    asked.withLock { $0.append("\(url.lastPathComponent) \(hint ?? "-") \(url.standardizedFileURL == photo.standardizedFileURL)") }
                    return .failed(.unrecognized)
                }
            ),
            platform: .silent()
        )
        let stale = "file:///var/mobile/Containers/Data/Application/0000-OLD/Documents/item-photos/x.webp"
        #expect(await app.recognize(stale, "Drill") == .failed(.unrecognized))
        #expect(asked.withLock { $0 } == ["x.webp Drill true"])
    }

    @Test("a repository overlay stands in front of the local repositories once the database is open")
    func repositoryOverlay() async throws {
        let overlaid = CompositionCounter()
        let app = AppContainer.preview(seed: false, repositoryOverlay: { local in
            overlaid.increment()
            return local
        })
        #expect(app.repositoryProvider.repositories == nil)
        await app.boot.run()
        let spaces = try await app.repositories.spaces.listWithCounts()
        #expect(spaces.isEmpty)
        #expect(overlaid.count >= 1)
    }

    @Test("the preview container boots seeded: spaces, containers with codes, items with photos and a drop-zone backlog")
    func preview() async throws {
        let app = AppContainer.preview()
        await app.boot.run()
        #expect(app.boot.phase == .main)
        let local = try #require(app.database.repositories)
        let spaces = try await local.spaces.listWithCounts()
        #expect(spaces.map(\.space.name) == ["Attic", "Garage", "Kitchen"])
        let containers = try await local.containers.listAllWithSpace()
        #expect(containers.count == 6)
        #expect(containers.allSatisfy { !$0.container.shortCode.isEmpty })
        let waiting = try await local.items.listUnsorted()
        #expect(waiting.count == 4)
        let withPhotos = try await local.items.listRecent(limit: 100).filter { $0.photoUri != nil }
        #expect(withPhotos.count == 4)
        for item in withPhotos {
            let uri = try #require(item.photoThumbUri)
            let url = try #require(app.photoPathResolver.resolve(uri))
            #expect(FileManager.default.fileExists(atPath: url.path))
        }
    }
}
