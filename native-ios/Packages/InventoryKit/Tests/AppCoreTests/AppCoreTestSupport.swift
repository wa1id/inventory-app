import AppCore
import Foundation
import HTTPTypes
import OpenAPIRuntime
import Synchronization
import ThuisAPI

/// One answer of ``AppCoreScriptedTransport``.
enum AppCoreAnswer: Sendable {
    case json(HTTPResponse.Status, String)
    case problem(HTTPResponse.Status, String)
    case empty(HTTPResponse.Status)
    case stream(AsyncStream<String>)
    case failure

    static func ok(_ json: String) -> AppCoreAnswer { .json(.ok, json) }
}

/// A transport that answers each operation from a queue (the last answer repeats) and records
/// every request.
final class AppCoreScriptedTransport: ClientTransport {
    struct Sent: Sendable {
        let operationID: String
        let request: HTTPRequest
        let body: Data
    }

    private let state: Mutex<(answers: [String: [AppCoreAnswer]], sent: [Sent])>

    init(_ answers: [String: [AppCoreAnswer]] = [:]) {
        state = Mutex((answers, []))
    }

    var sent: [Sent] { state.withLock { $0.sent } }

    func sent(_ operationID: String) -> [HTTPRequest] {
        sent.filter { $0.operationID == operationID }.map(\.request)
    }

    func sentBodies(_ operationID: String) -> [Data] {
        sent.filter { $0.operationID == operationID }.map(\.body)
    }

    func answer(_ operationID: String, with answers: [AppCoreAnswer]) {
        state.withLock { $0.answers[operationID] = answers }
    }

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        let bytes = if let body { try await Data(collecting: body, upTo: 1 << 20) } else { Data() }
        let answer: AppCoreAnswer? = state.withLock { state in
            state.sent.append(Sent(operationID: operationID, request: request, body: bytes))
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
        case .stream(let lines):
            var response = HTTPResponse(status: .ok)
            response.headerFields[.contentType] = "text/event-stream"
            let bytes = lines.map { ArraySlice($0.utf8) }
            return (response, HTTPBody(bytes, length: .unknown, iterationBehavior: .single))
        case .failure, nil:
            throw URLError(.notConnectedToInternet)
        }
    }
}

/// A token provider with a fixed token that records 401 reports.
final class AppCoreFixedToken: SessionTokenProvider {
    let token: String?
    let rejected = Mutex<[String]>([])

    init(_ token: String?) {
        self.token = token
    }

    func currentToken() async -> String? { token }
    func sessionRejected(token: String) async { rejected.withLock { $0.append(token) } }
}

enum AppCoreFixtures {
    static let config = ThuisConfig(
        origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin,
        deviceName: "Test phone",
        language: "en"
    )

    /// A recorded fixture (`Fixtures/<name>.json`).
    static func text(_ name: String) throws -> String {
        let url = try require(Bundle.module.url(forResource: name, withExtension: "json", subdirectory: "Fixtures"))
        return try String(contentsOf: url, encoding: .utf8)
    }

    static func me(_ name: String) throws -> Components.Schemas.Me {
        try ThuisJSON.decoder.decode(Components.Schemas.Me.self, from: Data(text(name).utf8))
    }

    static func problem(status: Int, code: String, reason: String? = nil) -> String {
        let reasonPart = reason.map { #","reason":"\#($0)""# } ?? ""
        return #"{"type":"about:blank","title":"x","detail":"Detail for people.","status":\#(status),"code":"\#(code)"\#(reasonPart)}"#
    }

    static func client(_ transport: AppCoreScriptedTransport, token: any SessionTokenProvider = AppCoreFixedToken("tok"), connectivity: Connectivity? = nil) -> Client {
        ThuisClientFactory.make(config: config, session: token, appVersion: "0.3.0 (19)", connectivity: connectivity, transport: transport)
    }
}

/// Polls `condition` until it holds or `limit` of real time has passed (docs/CONVENTIONS.md, "Time
/// in tests": bounded by real time, never by a count). The caller checks the outcome.
func appCoreEventually(limit: Duration = .seconds(60), _ condition: () async -> Bool) async throws {
    let deadline = ContinuousClock.now.advanced(by: limit)
    while await !condition(), ContinuousClock.now < deadline {
        try await Task.sleep(for: .milliseconds(5))
    }
}

private func require<T>(_ value: T?) throws -> T {
    guard let value else { throw AppCoreMissing() }
    return value
}

struct AppCoreMissing: Error {}
