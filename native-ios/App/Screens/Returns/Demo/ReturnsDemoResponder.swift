#if DEBUG
// DEBUG only (dev-loop.md, "Demo mode"): the Returns tab's answers in demo mode, from the server
// answers recorded beside it (Demo/Fixtures, kept out of Release by project.yml), with the demo
// person's spaces. A change made in demo mode lives in memory until the app quits.
import AppCore
import Foundation
import HTTPTypes
import OpenAPIRuntime

/// Returns' answers first, then the label import's (it owns labels, the import and Print).
struct ReturnsDemoChain: DemoResponder {
    private let returns = ReturnsDemoResponder()
    private let labels = LabelImportDemoResponder()

    func respond(to request: HTTPRequest, body: HTTPBody?, operationID: String) async throws -> (HTTPResponse, HTTPBody?)? {
        if let answer = try await returns.respond(to: request, body: body, operationID: operationID) { return answer }
        return try await labels.respond(to: request, body: body, operationID: operationID)
    }
}

/// The summary, the list (waiting or all, newest first), the six returns and their changes, as
/// the server would make them, in memory.
struct ReturnsDemoResponder: DemoResponder {
    static let cases = ["winter-coat", "phone-case", "headphones", "zalando", "desk-lamp", "running-shoes"]
    /// The demo person's shared space, where every demo return is.
    static let demoSpace = "1a2b3c4d-0000-4000-8000-000000000002"
    private let state = ReturnsDemoState()

    func respond(to request: HTTPRequest, body: HTTPBody?, operationID: String) async throws -> (HTTPResponse, HTTPBody?)? {
        let path = request.path ?? ""
        let query = Self.query(path)
        let id = Self.caseID(in: path)
        switch operationID {
        case "returns_summary_get":
            return DemoTransport.fixture("returns-summary").map { DemoTransport.json(Self.summary($0, spaceID: query["space_id"])) }
        case "returns_case_list":
            let limit = query["limit"].flatMap(Int.init) ?? 50
            return await state.list(filter: query["filter"] ?? "waiting", limit: limit, after: query["after"]).map { DemoTransport.json($0) }
        case "returns_case_get":
            guard let id, let detail = await state.detail(id) else { return nil }
            return DemoTransport.json(detail)
        case "returns_case_update", "returns_case_restore":
            guard let id else { return nil }
            let sent = try await Self.bytes(body)
            guard let detail = await state.change(id, operation: operationID, body: sent) else { return nil }
            return DemoTransport.json(detail)
        case "returns_case_delete":
            guard let id else { return nil }
            await state.delete(id)
            return DemoTransport.empty()
        default:
            return nil
        }
    }

    /// The recorded summary; with `space_id`, that space's (the server's `?space_id=`). Every
    /// demo return is in the demo space, so its figures are the recorded ones; any other space
    /// counts nothing, as the server answers for it.
    static func summary(_ recorded: Data, spaceID: String?) -> Data {
        guard let spaceID, spaceID != demoSpace else { return recorded }
        return data(["totals": [Any](), "waiting_cases": 0, "cases_without_amount": 0])
    }

    static func query(_ path: String) -> [String: String] {
        guard let items = URLComponents(string: path)?.queryItems else { return [:] }
        return Dictionary(items.compactMap { item in item.value.map { (item.name, $0) } }, uniquingKeysWith: { $1 })
    }

    /// The id after `/cases/`.
    static func caseID(in path: String) -> String? {
        let parts = (path.split(separator: "?").first ?? "").split(separator: "/")
        guard let index = parts.firstIndex(of: "cases"), index + 1 < parts.count else { return nil }
        return String(parts[index + 1])
    }

    static func object(_ fixture: String) -> [String: Any]? {
        DemoTransport.fixture(fixture).flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
    }

    static func bytes(_ body: HTTPBody?) async throws -> Data {
        guard let body else { return Data() }
        return try await Data(collecting: body, upTo: 1 << 20)
    }

    static func dictionary(_ data: Data) -> [String: Any] {
        (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
    }

    static func data(_ object: [String: Any]) -> Data {
        (try? JSONSerialization.data(withJSONObject: object)) ?? Data("{}".utf8)
    }
}

private extension Dictionary where Key == String, Value == Any {
    var caseID: String? { (self["case"] as? [String: Any])?["id"] as? String }
}

/// The demo's returns, changed in memory.
private actor ReturnsDemoState {
    private var details: [String: [String: Any]] = [:]
    private var deleted: Set<String> = []

    init() {
        for name in ReturnsDemoResponder.cases {
            guard let detail = ReturnsDemoResponder.object("returns-case-\(name)"), let id = detail.caseID else { continue }
            details[id] = detail
        }
    }

    func detail(_ id: String) -> Data? {
        deleted.contains(id) ? nil : details[id].map(ReturnsDemoResponder.data)
    }

    /// A page as the server sends it: newest first (by id), waiting ones only unless `all`,
    /// `limit` at a time after the id `after`.
    func list(filter: String, limit: Int, after: String?) -> Data? {
        let cases = details.keys.filter { !deleted.contains($0) }.sorted(by: >)
            .filter { id in after.map { id < $0 } ?? true }
            .compactMap { details[$0]?["case"] as? [String: Any] }
            .filter { filter == "all" || $0["refund_received_on"] is NSNull || $0["refund_received_on"] == nil }
        let page = Array(cases.prefix(max(limit, 1)))
        let next: Any = cases.count > page.count ? (page.last?["id"] ?? NSNull()) : NSNull()
        return ReturnsDemoResponder.data(["items": page, "next_after": next])
    }

    func change(_ id: String, operation: String, body sent: Data) -> Data? {
        let body = ReturnsDemoResponder.dictionary(sent)
        guard var detail = details[id], var c = detail["case"] as? [String: Any] else { return nil }
        switch operation {
        case "returns_case_update":
            for key in ["notes", "expected_amount_cents"] {
                if let value = body[key] { c[key] = value }
            }
            for key in body["clear"] as? [String] ?? [] { c[key] = NSNull() }
            if let received = body["refund_received"] as? Bool {
                c["refund_received_on"] = received ? Self.today() : NSNull()
            }
        case "returns_case_restore":
            deleted.remove(id)
        default:
            break
        }
        c["version"] = ((c["version"] as? Int) ?? 1) + 1
        detail["case"] = c
        details[id] = detail
        return ReturnsDemoResponder.data(detail)
    }

    func delete(_ id: String) {
        deleted.insert(id)
        if var detail = details[id], var c = detail["case"] as? [String: Any] {
            c["version"] = ((c["version"] as? Int) ?? 1) + 1
            detail["case"] = c
            details[id] = detail
        }
    }

    static func today() -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Europe/Brussels") ?? .current
        let parts = calendar.dateComponents([.year, .month, .day], from: Date())
        return String(format: "%04d-%02d-%02d", parts.year ?? 2026, parts.month ?? 1, parts.day ?? 1)
    }
}
#endif
