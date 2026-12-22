import AppCore
import Foundation
import HTTPTypes
@testable import LabelEditor
import OpenAPIRuntime
import Synchronization
import ThuisAPI

/// One answer of ``LabelEditorReplayTransport``: a recorded fixture with its status and headers.
struct LabelEditorAnswer: Sendable {
    var status: HTTPResponse.Status
    var contentType: String
    var body: Data?
    var etag: String?

    /// A recorded JSON fixture (`Fixtures/<name>.json`): problem bodies are sent as problems.
    static func fixture(_ name: String, status: HTTPResponse.Status = .ok, etag: String? = nil) throws -> LabelEditorAnswer {
        let data = try LabelEditorFixtures.data(name, ext: "json")
        let isProblem = status.code >= 400
        return LabelEditorAnswer(status: status, contentType: isProblem ? "application/problem+json" : "application/json", body: data, etag: etag)
    }

    /// A recorded PNG (`Fixtures/<name>.png`).
    static func png(_ name: String, etag: String? = nil) throws -> LabelEditorAnswer {
        LabelEditorAnswer(status: .ok, contentType: "image/png", body: try LabelEditorFixtures.data(name, ext: "png"), etag: etag)
    }

    /// No response at all (offline).
    static let offline = LabelEditorAnswer(status: .ok, contentType: "", body: nil, etag: "offline")
}

/// A transport that answers each operation from a queue of recorded answers (the last repeats)
/// and records every request with its body.
final class LabelEditorReplayTransport: ClientTransport {
    struct Sent: Sendable {
        let operationID: String
        let request: HTTPRequest
        let body: Data?
    }

    private let state: Mutex<(answers: [String: [LabelEditorAnswer]], sent: [Sent])>

    init(_ answers: [String: [LabelEditorAnswer]] = [:]) {
        state = Mutex((answers, []))
    }

    func answer(_ operationID: String, with answers: LabelEditorAnswer...) {
        state.withLock { $0.answers[operationID] = answers }
    }

    var sent: [Sent] { state.withLock { $0.sent } }

    func sent(_ operationID: String) -> [Sent] {
        sent.filter { $0.operationID == operationID }
    }

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        let bytes: Data? = if let body { try await Data(collecting: body, upTo: 64 * 1024 * 1024) } else { nil }
        let answer: LabelEditorAnswer? = state.withLock { state in
            state.sent.append(Sent(operationID: operationID, request: request, body: bytes))
            guard var queue = state.answers[operationID], !queue.isEmpty else { return nil }
            let next = queue.count > 1 ? queue.removeFirst() : queue[0]
            state.answers[operationID] = queue
            return next
        }
        guard let answer, answer.etag != "offline" else { throw URLError(.notConnectedToInternet) }
        var response = HTTPResponse(status: answer.status)
        if !answer.contentType.isEmpty { response.headerFields[.contentType] = answer.contentType }
        if let etag = answer.etag { response.headerFields[.eTag] = etag }
        return (response, answer.body.map { HTTPBody($0) })
    }
}

private final class LabelEditorToken: SessionTokenProvider {
    func currentToken() async -> String? { "tok" }
    func sessionRejected(token: String) async {}
}

enum LabelEditorFixtures {
    static let config = ThuisConfig(
        origin: URL(string: "http://localhost:18180") ?? ThuisConfig.productionOrigin,
        deviceName: "Test phone",
        language: "en"
    )

    static func data(_ name: String, ext: String) throws -> Data {
        guard let url = Bundle.module.url(forResource: name, withExtension: ext, subdirectory: "Fixtures") else {
            throw LabelEditorMissing(name: "\(name).\(ext)")
        }
        return try Data(contentsOf: url)
    }

    static func decode<T: Decodable>(_ type: T.Type, _ name: String) throws -> T {
        try ThuisJSON.decoder.decode(T.self, from: data(name, ext: "json"))
    }

    static func label(_ name: String) throws -> Components.Schemas.ReturnsLabel {
        try decode(Components.Schemas.ReturnsLabel.self, name)
    }

    static func detail(_ name: String) throws -> Components.Schemas.ReturnsCaseDetail {
        try decode(Components.Schemas.ReturnsCaseDetail.self, name)
    }

    static func client(_ transport: LabelEditorReplayTransport) -> Client {
        ThuisClientFactory.make(config: config, session: LabelEditorToken(), appVersion: "0.3.0 (19)", transport: transport)
    }

    static func api(_ transport: LabelEditorReplayTransport) -> LabelEditorAPI {
        LabelEditorAPI(client: client(transport))
    }

    static func texts() -> ProblemTexts {
        let texts = ProblemTexts.thuis(language: "en")
        LabelEditorProblems.register(in: texts)
        return texts
    }

    /// Dev Labels' `/me` as the dev server sends it (personal space and House).
    static func me(writableSpaces: Int = 2) throws -> Components.Schemas.Me {
        var me = try decode(Components.Schemas.Me.self, "me_get.dev_labels")
        if writableSpaces == 1 { me.spaces = me.spaces.filter { $0.kind == .personal } }
        if writableSpaces == 0 { me.permissions = me.permissions.filter { $0 != "returns.write" } }
        return me
    }

    @MainActor
    static func context(_ transport: LabelEditorReplayTransport, me: Components.Schemas.Me, defaults: UserDefaults) -> LabelEditorContext {
        let client = client(transport)
        return LabelEditorContext(client: client, problemTexts: texts(), account: LabelImportAccount(me: me, client: client), defaults: defaults)
    }

    /// A fresh defaults suite.
    static func defaults(_ name: String = UUID().uuidString) -> UserDefaults {
        let suite = "labelEditor.tests.\(name)"
        UserDefaults.standard.removePersistentDomain(forName: suite)
        return UserDefaults(suiteName: suite) ?? .standard
    }
}

struct LabelEditorMissing: Error {
    let name: String
}

/// The print step's test double: answers from a script and records what was asked.
@MainActor
final class LabelEditorTestPrinter: LabelPrinting {
    var outcomes: [LabelPrintOutcome]
    var againOutcomes: [LabelPrintOutcome]
    var status: String?
    private(set) var printed: [String] = []
    private(set) var printedAnyway: [String] = []
    private(set) var printedAgain: [String] = []

    init(outcomes: [LabelPrintOutcome] = [.sent(message: "Sent.")], againOutcomes: [LabelPrintOutcome] = [.sent(message: "Sent again.")], status: String? = nil) {
        self.outcomes = outcomes
        self.againOutcomes = againOutcomes
        self.status = status
    }

    func statusLine() async -> String? { status }

    func print(caseID: String) async -> LabelPrintOutcome {
        printed.append(caseID)
        return outcomes.count > 1 ? outcomes.removeFirst() : outcomes[0]
    }

    func printAnyway(caseID: String) async -> LabelPrintOutcome {
        printedAnyway.append(caseID)
        return outcomes.count > 1 ? outcomes.removeFirst() : outcomes[0]
    }

    func printAgain(caseID: String) async -> LabelPrintOutcome {
        printedAgain.append(caseID)
        return againOutcomes.count > 1 ? againOutcomes.removeFirst() : againOutcomes[0]
    }
}
