import AppCore
@testable import FeatureInventory
import Foundation
import GRDB
import HTTPTypes
import InventoryCore
import Observation
import OpenAPIRuntime
import Synchronization
import Testing
import ThuisAPI

/// One answer of ``FeatureInventoryTransport``.
enum FeatureInventoryAnswer: Sendable {
    case json(HTTPResponse.Status, String)
    case problem(HTTPResponse.Status, String)
    case empty(HTTPResponse.Status)
    case failure

    static func ok(_ json: String) -> FeatureInventoryAnswer { .json(.ok, json) }
    static func fixture(_ name: String, _ status: HTTPResponse.Status = .ok) -> FeatureInventoryAnswer {
        // swiftlint:disable:next force_try
        .json(status, try! FeatureInventoryFixtures.text(name))
    }
}

/// Answers each operation from a queue (the last answer repeats) and records every request with
/// its body.
final class FeatureInventoryTransport: ClientTransport {
    struct Sent: Sendable {
        let operationID: String
        let request: HTTPRequest
        let body: Data
    }

    private let state: Mutex<(answers: [String: [FeatureInventoryAnswer]], sent: [Sent])>
    /// Waits before answering (to overlap calls).
    let delay: Duration?

    init(_ answers: [String: [FeatureInventoryAnswer]] = [:], delay: Duration? = nil) {
        state = Mutex((answers, []))
        self.delay = delay
    }

    var sent: [Sent] { state.withLock { $0.sent } }

    func sent(_ operationID: String) -> [Sent] {
        sent.filter { $0.operationID == operationID }
    }

    func answer(_ operationID: String, with answers: [FeatureInventoryAnswer]) {
        state.withLock { $0.answers[operationID] = answers }
    }

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        let data = if let body { try await Data(collecting: body, upTo: 50 * 1024 * 1024) } else { Data() }
        if let delay { try await Task.sleep(for: delay) }
        let answer: FeatureInventoryAnswer? = state.withLock { state in
            state.sent.append(Sent(operationID: operationID, request: request, body: data))
            guard var queue = state.answers[operationID], !queue.isEmpty else { return nil }
            let next = queue.count > 1 ? queue.removeFirst() : queue[0]
            state.answers[operationID] = queue
            return next
        }
        switch answer {
        case .json(let status, let json):
            var response = HTTPResponse(status: status)
            response.headerFields[.contentType] = "application/json"
            return (response, HTTPBody(json))
        case .problem(let status, let json):
            var response = HTTPResponse(status: status)
            response.headerFields[.contentType] = "application/problem+json"
            return (response, HTTPBody(json))
        case .empty(let status):
            return (HTTPResponse(status: status), nil)
        case .failure, nil:
            throw URLError(.notConnectedToInternet)
        }
    }
}

final class FeatureInventoryFixedToken: SessionTokenProvider {
    func currentToken() async -> String? { "tok" }
    func sessionRejected(token: String) async {}
}

/// The signed-in person for tests: `/me` from the recorded fixture, a switcher selection.
/// Observable like core's account, so the feature follows its changes.
@MainActor
@Observable
final class FeatureInventoryAccount: ThuisAccount {
    var userID: String { me?.user.id ?? "user" }
    var me: Components.Schemas.Me?
    var selection: SpaceSelection = .mySpaces
    var isOnline = true
    private(set) var refreshes = 0

    init(me: Components.Schemas.Me?) {
        self.me = me
    }

    func refreshMe() async { refreshes += 1 }
}

enum FeatureInventoryFixtures {
    static let config = ThuisConfig(
        origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin,
        deviceName: "Test phone",
        language: "en"
    )

    /// The recorded ids (Fixtures/README.md).
    static let personal = "01a2763c-3638-7cc4-811e-79a71e1ec3dc"
    static let house = "01a2763b-239f-783e-9c1e-7cb948e57582"
    static let garage = "01a276c1-a350-7d6a-8de6-7a29c6fffe50"
    static let chest = "01a276c1-a356-7a8b-b75a-400c6e64d7af"
    static let drill = "01a276c1-a360-71d1-8231-1c25c03e77b9"
    static let screws = "01a276c1-a36e-7488-a59e-5d26bebd0459"
    static let kitchen = "01a276c1-a3b4-7ea3-aacf-cc133448fb46"
    static let drawer = "01a276c1-a3b9-71ce-bfbe-8fe1f675b6f7"
    static let scissors = "01a276c1-a3bf-750c-b44b-1df641be8d88"
    static let snap = "01a276c1-a3c5-7aca-b94a-216eb8cc7d5b"
    static let token = "92989511829b33b656b42eaa40789f7d"

    static func url(_ name: String, _ ext: String = "json") throws -> URL {
        try #require(Bundle.module.url(forResource: name, withExtension: ext, subdirectory: "Fixtures"))
    }

    static func text(_ name: String) throws -> String {
        try String(contentsOf: url(name), encoding: .utf8)
    }

    static func me() throws -> Components.Schemas.Me {
        try ThuisJSON.decoder.decode(Components.Schemas.Me.self, from: Data(text("me_get.inventory").utf8))
    }

    /// `/me` with the person's role in `space` changed (a viewer, say).
    static func me(role: Components.Schemas.SpaceRole, in space: String) throws -> Components.Schemas.Me {
        var me = try me()
        me.spaces = me.spaces.map { entry in
            var entry = entry
            if entry.id == space { entry.role = role }
            return entry
        }
        return me
    }

    /// A recorded sync page, edited.
    static func page(_ name: String, _ edit: (inout [String: Any]) -> Void = { _ in }) throws -> String {
        var object = try #require(try JSONSerialization.jsonObject(with: Data(text(name).utf8)) as? [String: Any])
        edit(&object)
        return String(decoding: try JSONSerialization.data(withJSONObject: object), as: UTF8.self)
    }

    static func problem(status: Int, code: String, reason: String? = nil) -> String {
        let reasonPart = reason.map { #","reason":"\#($0)""# } ?? ""
        return #"{"type":"about:blank","title":"x","detail":"Detail for people.","status":\#(status),"code":"\#(code)"\#(reasonPart)}"#
    }

    /// Every page of the recorded full sync (limit 5), in order.
    static let fullPages: [FeatureInventoryAnswer] = ["p1", "p2", "p3", "p4"].map { .fixture("inventory_sync_pull.full.\($0)") }
}

/// The feature's parts over an in-memory cache and a scripted transport.
@MainActor
final class FeatureInventoryHarness {
    let transport: FeatureInventoryTransport
    let account: FeatureInventoryAccount
    let cache: ThuisCache
    let client: Client
    let drafts: InventoryDraftStore
    let directory: URL
    let feature: InventoryFeature
    private(set) var revisions = 0

    init(transport: FeatureInventoryTransport = FeatureInventoryTransport(), me: Components.Schemas.Me? = nil) throws {
        self.transport = transport
        account = FeatureInventoryAccount(me: try me ?? FeatureInventoryFixtures.me())
        cache = try ThuisCache.inMemory(schemas: [InventoryCacheSchema.self])
        client = ThuisClientFactory.make(
            config: FeatureInventoryFixtures.config, session: FeatureInventoryFixedToken(), appVersion: "0.3.0 (19)", transport: transport
        )
        directory = FileManager.default.temporaryDirectory.appending(path: "feature-inventory-\(UUID().uuidString)", directoryHint: .isDirectory)
        drafts = try InventoryDraftStore(directory: directory.appending(path: "local"))
        let texts = ProblemTexts.thuis(language: "en")
        let dependencies = ThuisDependencies(
            config: FeatureInventoryFixtures.config, client: client, cache: cache, problemTexts: texts,
            account: account, localDataDirectory: directory.appending(path: "local")
        )
        feature = InventoryFeature(dependencies: dependencies, photoDirectory: directory.appending(path: "photos"), drafts: drafts)
        feature.onChange = { [weak self] in self?.revisions += 1 }
    }

    deinit {
        try? FileManager.default.removeItem(at: directory)
    }

    var repositories: ServerInventoryRepositories { feature.repositories }

    /// Syncs the recorded full inventory.
    func syncFull() async throws {
        transport.answer("inventory_sync_pull", with: FeatureInventoryFixtures.fullPages)
        try await feature.engine.sync(.launch)
    }

    func count(_ table: String, live: Bool = false) async throws -> Int {
        try await cache.writer.read { db in
            try Int.fetchOne(db, sql: "SELECT COUNT(*) FROM \(table)\(live ? " WHERE deleted_at IS NULL" : "")") ?? 0
        }
    }

    func cursor() async throws -> String? {
        try await cache.writer.read { db in try InventoryCacheSchema.cursor(db) }
    }

    func headers(_ sent: FeatureInventoryTransport.Sent, _ name: String) -> String? {
        HTTPField.Name(name).flatMap { sent.request.headerFields[$0] }
    }

    func json(_ sent: FeatureInventoryTransport.Sent) throws -> [String: Any] {
        try #require(try JSONSerialization.jsonObject(with: sent.body) as? [String: Any])
    }

    func query(_ sent: FeatureInventoryTransport.Sent) -> [String: String] {
        let items = URLComponents(string: sent.request.path ?? "")?.queryItems ?? []
        return Dictionary(items.map { ($0.name, $0.value ?? "") }, uniquingKeysWith: { first, _ in first })
    }
}
