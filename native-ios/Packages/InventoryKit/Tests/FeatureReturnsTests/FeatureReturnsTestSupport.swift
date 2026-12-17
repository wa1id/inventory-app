import AppCore
import Foundation
@testable import FeatureReturns
import HTTPTypes
import OpenAPIRuntime
import Synchronization
import ThuisAPI

/// One answer of ``FeatureReturnsReplayTransport``: a recorded fixture with its status.
struct FeatureReturnsAnswer: Sendable {
    var status: HTTPResponse.Status
    var contentType: String
    var body: Data?
    var etag: String?
    var offline = false

    /// A recorded JSON fixture (`Fixtures/<name>.json`): bodies of 4xx/5xx are problems.
    static func fixture(_ name: String, status: HTTPResponse.Status = .ok, etag: String? = nil) throws -> FeatureReturnsAnswer {
        let data = try FeatureReturnsFixtures.data(name)
        let isProblem = status.code >= 400
        return FeatureReturnsAnswer(status: status, contentType: isProblem ? "application/problem+json" : "application/json", body: data, etag: etag)
    }

    /// A JSON value made in the test (a fixture changed for one case).
    static func json(_ data: Data, status: HTTPResponse.Status = .ok) -> FeatureReturnsAnswer {
        FeatureReturnsAnswer(status: status, contentType: status.code >= 400 ? "application/problem+json" : "application/json", body: data)
    }

    /// An empty answer (204).
    static let noContent = FeatureReturnsAnswer(status: .noContent, contentType: "", body: nil)

    /// No response at all (offline).
    static let offline = FeatureReturnsAnswer(status: .ok, contentType: "", body: nil, offline: true)
}

/// A transport that answers each operation from a queue of recorded answers (the last repeats)
/// and records every request with its body.
final class FeatureReturnsReplayTransport: ClientTransport {
    struct Sent: Sendable {
        let operationID: String
        let request: HTTPRequest
        let body: Data?

        /// The body as a JSON object.
        var json: [String: Any] {
            guard let body, let object = try? JSONSerialization.jsonObject(with: body) as? [String: Any] else { return [:] }
            return object
        }

        func header(_ name: String) -> String? {
            HTTPField.Name(name).flatMap { request.headerFields[$0] }
        }

        var query: String { request.path.flatMap { URLComponents(string: $0)?.query } ?? "" }
    }

    private let state: Mutex<(answers: [String: [FeatureReturnsAnswer]], sent: [Sent])>

    init(_ answers: [String: [FeatureReturnsAnswer]] = [:]) {
        state = Mutex((answers, []))
    }

    func answer(_ operationID: String, with answers: FeatureReturnsAnswer...) {
        state.withLock { $0.answers[operationID] = answers }
    }

    var sent: [Sent] { state.withLock { $0.sent } }

    func sent(_ operationID: String) -> [Sent] {
        sent.filter { $0.operationID == operationID }
    }

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        let bytes: Data? = if let body { try await Data(collecting: body, upTo: 64 * 1024 * 1024) } else { nil }
        let answer: FeatureReturnsAnswer? = state.withLock { state in
            state.sent.append(Sent(operationID: operationID, request: request, body: bytes))
            guard var queue = state.answers[operationID], !queue.isEmpty else { return nil }
            let next = queue.count > 1 ? queue.removeFirst() : queue[0]
            state.answers[operationID] = queue
            return next
        }
        guard let answer, !answer.offline else { throw URLError(.notConnectedToInternet) }
        var response = HTTPResponse(status: answer.status)
        if !answer.contentType.isEmpty { response.headerFields[.contentType] = answer.contentType }
        if let etag = answer.etag { response.headerFields[.eTag] = etag }
        return (response, answer.body.map { HTTPBody($0) })
    }
}

private final class FeatureReturnsToken: SessionTokenProvider {
    func currentToken() async -> String? { "tok" }
    func sessionRejected(token: String) async {}
}

/// The signed-in person for the tests: Dev Returns' `/me` as the dev server sends it.
@MainActor
final class FeatureReturnsAccount: ThuisAccount {
    let userID: String
    var me: Components.Schemas.Me?
    var selection: SpaceSelection = .mySpaces
    var isOnline = true
    var refreshedMe = 0

    init(me: Components.Schemas.Me?) {
        self.me = me
        self.userID = me?.user.id ?? "user"
    }

    func refreshMe() async { refreshedMe += 1 }
}

enum FeatureReturnsFixtures {
    static let config = ThuisConfig(
        origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin,
        deviceName: "Test phone",
        language: "en"
    )

    /// Dev Returns' personal space and the shared House.
    static let personalSpace = "01a2763c-3a5b-7b2f-b6e5-a637ba97a517"
    static let house = "01a2763b-239f-783e-9c1e-7cb948e57582"
    /// Cases recorded on the dev server.
    static let ownCase = "01a276fd-6a18-7648-839d-29c2b61c1bba"
    static let labelCase = "01a276fd-e490-7946-82eb-9ceba73714c9"
    /// The seed's three returns: placed and remembered in House, two pages not placed yet, and
    /// the refund received.
    static let winterCoat = "019b2c4e-7a10-7c3e-9a51-6b2f1d0c7a12"
    static let twoPages = "019b2c4f-2a00-7b10-8c20-1d2e3f405162"
    static let runningShoes = "019b2c50-3b00-7c20-9d30-4e5f60718293"

    static func data(_ name: String, ext: String = "json") throws -> Data {
        guard let url = Bundle.module.url(forResource: name, withExtension: ext, subdirectory: "Fixtures") else {
            throw FeatureReturnsMissing(name: "\(name).\(ext)")
        }
        return try Data(contentsOf: url)
    }

    static func decode<T: Decodable>(_ type: T.Type, _ name: String) throws -> T {
        try ThuisJSON.decoder.decode(T.self, from: data(name))
    }

    static func detail(_ name: String) throws -> ReturnsCaseDetail {
        try decode(ReturnsCaseDetail.self, name)
    }

    static func me() throws -> Components.Schemas.Me {
        try decode(Components.Schemas.Me.self, "me_get.dev_returns")
    }

    static func client(_ transport: FeatureReturnsReplayTransport) -> Client {
        ThuisClientFactory.make(config: config, session: FeatureReturnsToken(), appVersion: "0.3.0 (19)", transport: transport)
    }

    static func texts() -> ProblemTexts {
        let texts = ProblemTexts.thuis(language: "en")
        ReturnsProblemTextProvider.register(in: texts)
        return texts
    }

    /// A store, its actions and its account against `transport`, with an in-memory cache and no
    /// waiting.
    @MainActor
    static func store(_ transport: FeatureReturnsReplayTransport, cache: ThuisCache? = nil) throws -> (ReturnsStore, ReturnsActions, FeatureReturnsAccount) {
        let account = FeatureReturnsAccount(me: try me())
        let cache = try cache ?? ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let store = ReturnsStore(client: client(transport), cache: cache, account: account, sleep: { _ in })
        let actions = ReturnsActions(store: store, texts: texts(), account: account)
        return (store, actions, account)
    }

    /// A JSON fixture changed by `edit` (a case's field, a list's items).
    static func edited(_ name: String, _ edit: (inout [String: Any]) -> Void) throws -> Data {
        var object = try JSONSerialization.jsonObject(with: data(name)) as? [String: Any] ?? [:]
        edit(&object)
        return try JSONSerialization.data(withJSONObject: object)
    }
}

struct FeatureReturnsMissing: Error {
    let name: String
}

/// Keys handed out in order, so a test knows which key each tap used.
final class FeatureReturnsKeys: Sendable {
    private let count = Mutex(0)

    func next() -> IdempotencyKey {
        let n = count.withLock { value in
            value += 1
            return value
        }
        return IdempotencyKey("key-\(n)")
    }
}

/// The waits a printer or store asked for, without waiting.
final class FeatureReturnsSleeps: Sendable {
    private let log = Mutex<[Duration]>([])

    func record(_ duration: Duration) {
        log.withLock { $0.append(duration) }
    }

    var durations: [Duration] { log.withLock { $0 } }
}
