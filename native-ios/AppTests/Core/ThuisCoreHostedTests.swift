import AppCore
import Foundation
import HTTPTypes
@testable import Inventory
import InventoryStorage
import OpenAPIRuntime
import Testing
import ThuisAPI

/// Core's app-hosted tests (docs/thuis/core.md, "Tests"): the session in the real Keychain's
/// shared group, build 18's Keychain items untouched by it, and the composed problem-text
/// registry against every area's `reasons.txt`.
@Suite("Thuis core (hosted)", .serialized)
@MainActor
struct ThuisCoreHostedTests {
    private let session = ThuisSession(
        token: "thuis_s_hosted_test",
        sessionID: "s-hosted",
        userID: "01a2763b-2312-7906-9a56-ada759d7a19f",
        expiresAt: nil,
        origin: ThuisConfig.productionOrigin
    )

    /// Runs `body` with whatever session this simulator holds put back afterwards.
    private func keepingStoredSession(_ body: () throws -> Void) throws {
        let store = KeychainSessionStore()
        let before = try store.load()
        defer {
            store.clear()
            if let before { try? store.save(before) }
        }
        try body()
    }

    @Test("the session goes to the shared group, and the share extension's reader finds it")
    func sharedGroup() throws {
        try keepingStoredSession {
            let store = KeychainSessionStore()
            try store.save(session)
            #expect(store.lastPlacement == .shared, "the signature lacks the shared Keychain group")
            #expect(try store.load() == session)
            #expect(try KeychainSessionStore.extensionReader().load() == session)
            store.clear()
            #expect(try store.load() == nil)
        }
    }

    @Test("build 18's Keychain items stay readable through a Thuis sign-in and sign-out")
    func legacyItemsUntouched() throws {
        let legacy = ExpoCompatibleKeychain()
        let key = "thuis.hostedTest.legacyItem"
        try legacy.set("build 18", forKey: key)
        defer { legacy.delete(forKey: key) }
        try keepingStoredSession {
            let store = KeychainSessionStore()
            try store.save(session)
            store.clear()
        }
        #expect(try legacy.string(forKey: key) == "build 18")
        // The recovery code store (Account's "Old backup code") still reads through it.
        _ = RecoveryCodeStore(keychain: legacy).load()
    }

    @Test("the composed registry claims every reason of every reasons.txt exactly once")
    func registryClaimsEveryReason() throws {
        let registry = ProblemTexts.thuis(language: "en")
        let config = ThuisConfig(origin: ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        let client = ThuisClientFactory.make(config: config, session: NoSession(), appVersion: "test", transport: Unreachable())
        let entries = ThuisFeatureCatalog.entries
        let cache = try ThuisCache.inMemory(schemas: entries.flatMap(\.schemas))
        let defaults = UserDefaults(suiteName: "thuis.hostedTest.registry") ?? .standard
        let account = AccountModel(
            userID: session.userID,
            meModel: MeModel(userID: session.userID, client: client, cache: cache),
            switcher: SpaceSwitcherModel(userID: session.userID, defaults: defaults),
            connectivity: Connectivity()
        )
        let dependencies = ThuisDependencies(
            config: config,
            client: client,
            cache: cache,
            problemTexts: registry,
            account: account,
            localDataDirectory: FileManager.default.temporaryDirectory
        )
        let parts = entries.map { $0.make(dependencies) }

        #expect(registry.overlappingReasons.isEmpty, "claimed twice: \(registry.overlappingReasons.sorted())")
        let areas = try Self.reasonFiles()
        #expect(areas.count == 3, "reasons.txt files found: \(areas.keys.sorted())")
        let all = areas.values.reduce(into: Set<String>()) { $0.formUnion($1) }
        let claimed = registry.claimedReasons
        #expect(claimed.subtracting(all).isEmpty, "claimed but sent by no one: \(claimed.subtracting(all).sorted())")

        // Until every area's own feature has replaced core's stand-ins (LegacyInventoryTab,
        // ReturnsFeaturePending), an area may still register nothing; a partial claim never passes.
        let standIns = parts.contains { String(describing: type(of: $0.feature)).hasPrefix("Legacy") }
            || !parts.contains { $0.feature.key == .returns }
        for (area, reasons) in areas.sorted(by: { $0.key < $1.key }) {
            let missing = reasons.subtracting(claimed)
            if missing == reasons, standIns { continue }
            #expect(missing.isEmpty, "\(area): no text for \(missing.sorted())")
        }
    }

    /// Each area's `Tests/<Area>Tests/Fixtures/reasons.txt`, read from the source tree (the
    /// simulator reads the Mac's files).
    private static func reasonFiles(file: String = #filePath) throws -> [String: Set<String>] {
        let native = URL(fileURLWithPath: file).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let tests = native.appending(path: "Packages/InventoryKit/Tests", directoryHint: .isDirectory)
        var areas: [String: Set<String>] = [:]
        for folder in try FileManager.default.contentsOfDirectory(atPath: tests.path()) {
            let file = tests.appending(path: "\(folder)/Fixtures/reasons.txt")
            guard let text = try? String(contentsOf: file, encoding: .utf8) else { continue }
            areas[folder] = Set(text.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty && !$0.hasPrefix("#") })
        }
        return areas
    }
}

private struct NoSession: SessionTokenProvider {
    func currentToken() async -> String? { nil }
    func sessionRejected(token: String) async {}
}

private struct Unreachable: ClientTransport {
    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        throw URLError(.notConnectedToInternet)
    }
}
