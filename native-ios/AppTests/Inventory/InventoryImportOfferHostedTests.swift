import AppCore
import FeatureInventory
import Foundation
import HTTPTypes
import InventoryAppModels
import InventoryStorage
@testable import Inventory
import OpenAPIRuntime
import Synchronization
import Testing
import ThuisAPI
import UIKit

/// The import offer end to end in the app (docs/thuis/inventory.md, "Tests"): build 18's database
/// (the recorded v7 fixture) read through a copy, the bundle sent to the person's space, the report,
/// the sync after it, and the offer made only once. The server is a replaying transport.
@Suite("Inventory import offer (hosted)", .serialized)
@MainActor
struct InventoryImportOfferHostedTests {
    /// The personal space of the recorded `/me` (FeatureInventoryTests/Fixtures/README.md).
    private static let personal = "01a2763c-3638-7cc4-811e-79a71e1ec3dc"

    @Test("the offer reads build 18's database, adds it to the personal space, reports it and syncs")
    func offerEndToEnd() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "import-offer-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder) }
        let database = folder.appending(path: "SQLite/inventory.db")
        try FileManager.default.createDirectory(at: database.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: Self.fixture("legacy-v7.db"), to: database)
        let before = try Data(contentsOf: database)

        let transport = ImportReplayTransport([
            "inventory_import_create": Self.report,
            "inventory_sync_pull": try String(contentsOf: Self.fixture("inventory_sync_pull.empty.json"), encoding: .utf8),
        ])
        let me = try ThuisJSON.decoder.decode(Components.Schemas.Me.self, from: Data(contentsOf: Self.fixture("me_get.inventory.json")))
        let config = ThuisConfig(origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        let dependencies = ThuisDependencies(
            config: config,
            client: ThuisClientFactory.make(config: config, session: ImportFixedToken(), appVersion: "test", transport: transport),
            cache: try ThuisCache.inMemory(schemas: [InventoryCacheSchema.self]),
            problemTexts: ProblemTexts.thuis(language: "en"),
            account: ImportHostedAccount(me: me),
            localDataDirectory: folder.appending(path: "local", directoryHint: .isDirectory)
        )
        let feature = InventoryFeature.make(dependencies)
        let suite = "thuis.hostedTest.import.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }

        let model = InventoryImportOfferModel(feature: feature, dependencies: dependencies, file: database, defaults: defaults)
        #expect(model.isOpen, "build 18's database has rows")

        await model.offerOnce()
        #expect(model.isPresented)
        #expect(defaults.bool(forKey: InventoryImportOfferModel.offeredKey))
        let snapshot = try await Self.ready(model)
        #expect(snapshot.counts.items == 5)
        #expect(model.target == Self.personal, "a phone that never paired adds to the personal space")
        #expect(model.choices.first?.kind == .personal)

        await model.add()

        guard case .done(let summary) = model.phase else {
            Issue.record("not done: \(model.phase)")
            return
        }
        #expect(summary.created.items == 5)
        #expect(summary.created.containers == 3)
        #expect(summary.unchanged.places == 0, "build 18's drop zone, which the server reports unchanged, is not counted")
        #expect(!model.isOpen, "a finished import is not offered again in Account")
        let sent = transport.sent("inventory_import_create")
        #expect(sent.count == 1)
        let first = try #require(sent.first)
        let body = try #require(try JSONSerialization.jsonObject(with: first.body) as? [String: Any])
        #expect(body["space_id"] as? String == Self.personal)
        #expect((body["items"] as? [Any])?.count == 5)
        #expect(!transport.sent("inventory_sync_pull").isEmpty, "the cache is brought up to date after the import")
        #expect(try Data(contentsOf: database) == before, "build 18's database is only read")

        // Offered once per phone.
        model.dismissed()
        await model.offerOnce()
        #expect(!model.isPresented)
    }

    @Test("a refused import keeps the offer and says Try again")
    func failureKeepsTheOffer() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "import-offer-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder) }
        let database = folder.appending(path: "inventory.db")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: Self.fixture("legacy-v7.db"), to: database)
        let me = try ThuisJSON.decoder.decode(Components.Schemas.Me.self, from: Data(contentsOf: Self.fixture("me_get.inventory.json")))
        let config = ThuisConfig(origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        let transport = ImportReplayTransport([:])
        let dependencies = ThuisDependencies(
            config: config,
            client: ThuisClientFactory.make(config: config, session: ImportFixedToken(), appVersion: "test", transport: transport),
            cache: try ThuisCache.inMemory(schemas: [InventoryCacheSchema.self]),
            problemTexts: ProblemTexts.thuis(language: "en"),
            account: ImportHostedAccount(me: me),
            localDataDirectory: folder.appending(path: "local", directoryHint: .isDirectory)
        )
        let suite = "thuis.hostedTest.import.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = InventoryImportOfferModel(feature: InventoryFeature.make(dependencies), dependencies: dependencies, file: database, defaults: defaults)

        model.prepare()
        _ = try await Self.ready(model)
        await model.add()

        guard case .failed = model.phase else {
            Issue.record("not failed: \(model.phase)")
            return
        }
        #expect(model.isOpen)
        #expect(transport.sent("inventory_import_create").count == 1)
    }

    /// The sheet's inline title shares the bar with Not now (Done on the report). On an iPhone SE
    /// (375 pt) it has what is left after the two 16 pt margins, the button's capsule (its text and
    /// 16 pt each side) and an 8 pt gap. The Account row's wording, the title before, did not fit
    /// in Dutch.
    @Test("the sheet's title is its short one, the report's once done, and fits an iPhone SE in English and Dutch")
    func titlesFitAnIPhoneSE() throws {
        #expect(InventoryImportOfferSheet.title(for: .reading) == "This phone’s inventory")
        #expect(InventoryImportOfferSheet.title(for: .nothing) == "This phone’s inventory")
        #expect(InventoryImportOfferSheet.title(for: .done(InventoryImportSummary())) == "Added to Thuis")

        let traits = UITraitCollection(preferredContentSizeCategory: .large)
        let headline = UIFont.preferredFont(forTextStyle: .headline, compatibleWith: traits)
        let body = UIFont.preferredFont(forTextStyle: .body, compatibleWith: traits)
        func width(_ text: String, _ font: UIFont) -> CGFloat {
            (text as NSString).size(withAttributes: [.font: font]).width
        }
        func room(beside button: String) -> CGFloat {
            375 - 16 - (width(button, body) + 32) - 8 - 16
        }
        let strings = try #require(Self.stringsBundle(), "the strings package's bundle is in the app")
        for language in ["en", "nl"] {
            let table = try #require(Bundle(url: strings.appending(path: "\(language).lproj")))
            func text(_ key: String) throws -> String {
                let value = table.localizedString(forKey: key, value: nil, table: nil)
                try #require(value != key, "\(language): no \(key)")
                return value
            }
            for (title, button) in [
                ("inventory.importOffer.screenTitle", "inventory.importOffer.notNow"),
                ("inventory.importOffer.reportTitle", "inventory.importOffer.done"),
            ] {
                let shown = try text(title)
                let free = room(beside: try text(button))
                #expect(width(shown, headline) <= free, "\(language): “\(shown)” is \(width(shown, headline)) pt, \(free) pt free")
            }
            if language == "nl" {
                let before = try text("inventory.importOffer.accountRow")
                let free = room(beside: try text("inventory.importOffer.notNow"))
                #expect(width(before, headline) > free, "the measure would have caught “\(before)”")
            }
        }
    }

    /// migration.md step 4 (DATA-6): an import cut off by a lock or a kill goes on at the next
    /// launch, to the same space, without the person finding the Account row.
    @Test("a cut-off import goes on by itself at the next launch")
    func cutOffImportGoesOn() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "import-offer-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder) }
        let database = folder.appending(path: "inventory.db")
        let local = folder.appending(path: "local", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: local, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: Self.fixture("legacy-v7.db"), to: database)
        // What the last launch left: the run had started for the personal space.
        let progress = local.appending(path: "import-progress.json")
        try Data(#"{"spaceID":"\#(Self.personal)","bundlesSent":0,"awaiting":[],"uploaded":[],"refused":[]}"#.utf8).write(to: progress)

        let transport = ImportReplayTransport([
            "inventory_import_create": Self.report,
            "inventory_sync_pull": try String(contentsOf: Self.fixture("inventory_sync_pull.empty.json"), encoding: .utf8),
        ])
        let me = try ThuisJSON.decoder.decode(Components.Schemas.Me.self, from: Data(contentsOf: Self.fixture("me_get.inventory.json")))
        let config = ThuisConfig(origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        let dependencies = ThuisDependencies(
            config: config,
            client: ThuisClientFactory.make(config: config, session: ImportFixedToken(), appVersion: "test", transport: transport),
            cache: try ThuisCache.inMemory(schemas: [InventoryCacheSchema.self]),
            problemTexts: ProblemTexts.thuis(language: "en"),
            account: ImportHostedAccount(me: me),
            localDataDirectory: local
        )
        let suite = "thuis.hostedTest.import.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        // The automatic offer was made at an earlier launch.
        defaults.set(true, forKey: InventoryImportOfferModel.offeredKey)
        let model = InventoryImportOfferModel(feature: InventoryFeature.make(dependencies), dependencies: dependencies, file: database, defaults: defaults)

        await model.offerOnce()
        #expect(model.isPresented)
        #expect(model.target == Self.personal)
        for _ in 0..<250 {
            if case .done = model.phase { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        guard case .done = model.phase else {
            Issue.record("not resumed: \(model.phase)")
            return
        }
        #expect(transport.sent("inventory_import_create").count == 1)
        #expect(!FileManager.default.fileExists(atPath: progress.path))
        #expect(!model.isOpen)
    }

    /// UI-7: build 18's database that cannot be read is not "Nothing added yet".
    @Test("an unreadable database says so and can be read again; no space to add to says why")
    func unreadableAndNoSpace() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "import-offer-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let database = folder.appending(path: "inventory.db")
        try Data("not a database".utf8).write(to: database)
        var me = try ThuisJSON.decoder.decode(Components.Schemas.Me.self, from: Data(contentsOf: Self.fixture("me_get.inventory.json")))
        me.spaces = me.spaces.map { entry in
            var entry = entry
            entry.role = .viewer
            return entry
        }
        let config = ThuisConfig(origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        let dependencies = ThuisDependencies(
            config: config,
            client: ThuisClientFactory.make(config: config, session: ImportFixedToken(), appVersion: "test", transport: ImportReplayTransport([:])),
            cache: try ThuisCache.inMemory(schemas: [InventoryCacheSchema.self]),
            problemTexts: ProblemTexts.thuis(language: "en"),
            account: ImportHostedAccount(me: me),
            localDataDirectory: folder.appending(path: "local", directoryHint: .isDirectory)
        )
        let suite = "thuis.hostedTest.import.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = InventoryImportOfferModel(feature: InventoryFeature.make(dependencies), dependencies: dependencies, file: database, defaults: defaults)

        func unreadable() async throws -> Bool {
            for _ in 0..<250 {
                if case .unreadable = model.phase { return true }
                try await Task.sleep(for: .milliseconds(20))
            }
            return false
        }
        model.prepare()
        #expect(try await unreadable())
        model.retryRead()
        #expect(try await unreadable())
        // A viewer everywhere: no space in the picker, so the sheet says why Add is off.
        #expect(model.pickerChoices.isEmpty)
        #expect(model.target == nil)
    }

    /// A viewer of a space sees it and none of the controls that would change it (inventory.md,
    /// "Rights"; UI-1): the screens ask the container, which asks `/me`.
    @Test("the screens' rights follow /me: an editor may change a space, a viewer may not")
    func rightsFollowTheRole() throws {
        let house = "01a2763b-239f-783e-9c1e-7cb948e57582"
        var me = try ThuisJSON.decoder.decode(Components.Schemas.Me.self, from: Data(contentsOf: Self.fixture("me_get.inventory.json")))
        let config = ThuisConfig(origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        let account = ImportHostedAccount(me: me)
        let dependencies = ThuisDependencies(
            config: config,
            client: ThuisClientFactory.make(config: config, session: ImportFixedToken(), appVersion: "test", transport: ImportReplayTransport([:])),
            cache: try ThuisCache.inMemory(schemas: [InventoryCacheSchema.self]),
            problemTexts: ProblemTexts.thuis(language: "en"),
            account: account,
            localDataDirectory: nil
        )
        let app = AppContainer.thuis(feature: InventoryFeature.make(dependencies), platform: .silent(), preferences: InMemoryPreferences())
        #expect(app.mayWrite(inSpace: Self.personal))
        #expect(app.mayWrite(inSpace: house), "an editor of House")
        #expect(app.mayWriteAnywhere)
        #expect(!app.mayWrite(inSpace: nil))

        me.spaces = me.spaces.map { entry in
            var entry = entry
            entry.role = .viewer
            return entry
        }
        account.me = me
        #expect(!app.mayWrite(inSpace: Self.personal))
        #expect(!app.mayWrite(inSpace: house))
        #expect(!app.mayWriteAnywhere)
        // Build 18's screens without the feature (demos, package tests) keep every control.
        #expect(AppContainer.test(resolver: PhotoPathResolver(documents: FileManager.default.temporaryDirectory)).mayWrite(inSpace: nil))
    }

    @Test("a location's icon from Thuis draws a symbol name as the symbol and an emoji as text")
    func locationIcons() {
        #expect(SpaceTile.symbolName("fork.knife") == "fork.knife")
        #expect(SpaceTile.symbolName("cube") == "cube", "the server's default")
        #expect(SpaceTile.symbolName("🧰") == nil)
        #expect(SpaceTile.symbolName("no.such.symbol.here") == nil)
    }

    // MARK: Helpers

    /// What the server answers to the bundle (the shape of `InventoryImportReport`).
    private static let report = #"""
    {"space_id":"01a2763c-3638-7cc4-811e-79a71e1ec3dc",
     "counts":{
      "places":{"created":0,"updated":0,"unchanged":1,"restored":0,"skipped":0},
      "containers":{"created":3,"updated":0,"unchanged":0,"restored":0,"skipped":0},
      "items":{"created":5,"updated":0,"unchanged":0,"restored":0,"skipped":0},
      "tags":{"created":0,"updated":0,"unchanged":0,"restored":0,"skipped":0},
      "item_tags":{"created":0,"updated":0,"unchanged":0,"restored":0,"skipped":0},
      "qr_bindings":{"created":0,"updated":0,"unchanged":0,"restored":0,"skipped":0},
      "photos":{"created":0,"updated":0,"unchanged":0,"restored":0,"skipped":0}},
     "skipped":[],"short_codes_changed":[],"photos_awaiting_content":[]}
    """#

    /// FeatureInventoryTests' recorded fixtures, read from the source tree (the simulator reads the
    /// Mac's files).
    private static func fixture(_ name: String, file: String = #filePath) -> URL {
        URL(fileURLWithPath: file)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appending(path: "Packages/InventoryKit/Tests/FeatureInventoryTests/Fixtures/\(name)")
    }

    /// InventoryStrings' resource bundle inside the app (its compiled catalog, one `.lproj` per
    /// language).
    private static func stringsBundle() -> URL? {
        let contents = (try? FileManager.default.contentsOfDirectory(at: Bundle.main.bundleURL, includingPropertiesForKeys: nil)) ?? []
        return contents.first { $0.pathExtension == "bundle" && $0.lastPathComponent.contains("InventoryStrings") }
    }

    /// Waits for the snapshot read in the background.
    private static func ready(_ model: InventoryImportOfferModel) async throws -> LegacyInventorySnapshot {
        for _ in 0..<250 {
            if case .ready(let snapshot) = model.phase { return snapshot }
            if case .nothing = model.phase { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        Issue.record("the snapshot was not read: \(model.phase)")
        throw CancellationError()
    }
}

/// Answers each operation with its JSON and records what was sent; anything else is offline.
private final class ImportReplayTransport: ClientTransport {
    struct Sent: Sendable {
        let operationID: String
        let body: Data
    }

    private let answers: [String: String]
    private let log = Mutex<[Sent]>([])

    init(_ answers: [String: String]) {
        self.answers = answers
    }

    func sent(_ operationID: String) -> [Sent] {
        log.withLock { $0.filter { $0.operationID == operationID } }
    }

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        let data = if let body { try await Data(collecting: body, upTo: 50 * 1024 * 1024) } else { Data() }
        log.withLock { $0.append(Sent(operationID: operationID, body: data)) }
        guard let json = answers[operationID] else { throw URLError(.notConnectedToInternet) }
        var response = HTTPResponse(status: .ok)
        response.headerFields[.contentType] = "application/json"
        return (response, HTTPBody(json))
    }
}

private struct ImportFixedToken: SessionTokenProvider {
    func currentToken() async -> String? { "tok" }
    func sessionRejected(token: String) async {}
}

@MainActor
private final class ImportHostedAccount: ThuisAccount {
    var userID: String { me?.user.id ?? "user" }
    var me: Components.Schemas.Me?
    var selection: SpaceSelection = .mySpaces
    var isOnline = true

    init(me: Components.Schemas.Me) {
        self.me = me
    }

    func refreshMe() async {}
}
