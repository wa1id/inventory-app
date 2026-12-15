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

/// The list, the summary, the six recorded returns with their timelines, the shops and the
/// saved positions; the actions change the returns in memory as the server would.
struct ReturnsDemoResponder: DemoResponder {
    static let cases = ["winter-coat", "phone-case", "headphones", "zalando", "desk-lamp", "running-shoes"]
    private let state = ReturnsDemoState()

    func respond(to request: HTTPRequest, body: HTTPBody?, operationID: String) async throws -> (HTTPResponse, HTTPBody?)? {
        let path = request.path ?? ""
        let query = Self.query(path)
        let id = Self.caseID(in: path)
        switch operationID {
        case "returns_summary_get":
            return DemoTransport.fixture("returns-summary").map { DemoTransport.json(Self.summary($0, spaceID: query["space_id"])) }
        case "returns_case_list":
            return await state.list(filter: query["status"] ?? "open", after: query["after"]).map { DemoTransport.json($0) }
        case "returns_case_get":
            guard let id, let detail = await state.detail(id) else { return nil }
            return DemoTransport.json(detail)
        case "returns_case_timeline":
            let name = id.flatMap { id in Self.cases.first { Self.object("returns-case-\($0)")?.caseID == id } }
            if let name, let data = DemoTransport.fixture("returns-timeline-\(name)") { return DemoTransport.json(data) }
            return Self.json(["items": [], "next_after": NSNull()])
        case "returns_shop_list":
            return DemoTransport.fixture("returns-shops").map { DemoTransport.json($0) }
        case "returns_template_list":
            return DemoTransport.fixture("returns-templates").map { DemoTransport.json($0) }
        case "platform_files_upload":
            return DemoTransport.fixture("returns-file-upload").map { DemoTransport.json($0, status: .created) }
        case "returns_case_drop_off", "returns_case_refund", "returns_case_dispute", "returns_case_cancel",
             "returns_case_reopen", "returns_case_update", "returns_case_receipt_set", "returns_case_receipt_delete",
             "returns_case_restore":
            guard let id else { return nil }
            let sent = try await Self.bytes(body)
            guard let detail = await state.change(id, operation: operationID, body: sent) else { return nil }
            return DemoTransport.json(detail)
        case "returns_case_delete":
            guard let id else { return nil }
            await state.delete(id)
            return DemoTransport.empty()
        case "returns_case_create":
            let sent = try await Self.bytes(body)
            return DemoTransport.json(await state.create(sent), status: .created)
        default:
            return nil
        }
    }

    /// The recorded summary; with `space_id`, that space's (the server's `?space_id=`). Every
    /// recorded open return is in the one space the recording lists, so its figures are the
    /// recorded ones; any other space counts nothing, as the server answers for it.
    static func summary(_ recorded: Data, spaceID: String?) -> Data {
        guard let spaceID else { return recorded }
        let spaces = dictionary(recorded)["spaces"] as? [[String: Any]] ?? []
        if spaces.count == 1, spaces[0]["space_id"] as? String == spaceID { return recorded }
        return data([
            "totals": [Any](), "open_cases": 0, "overdue_cases": 0, "to_drop_off": 0, "drop_off_soon": 0,
            "next_drop_off_by": NSNull(), "cases_without_amount": 0, "spaces": [Any](),
        ])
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

    static func json(_ object: [String: Any], status: HTTPResponse.Status = .ok) -> (HTTPResponse, HTTPBody?) {
        let data = (try? JSONSerialization.data(withJSONObject: object)) ?? Data("{}".utf8)
        return DemoTransport.json(data, status: status)
    }
}

private extension Dictionary where Key == String, Value == Any {
    var caseID: String? { (self["case"] as? [String: Any])?["id"] as? String }
}

/// The demo's returns, changed in memory.
private actor ReturnsDemoState {
    private var details: [String: [String: Any]] = [:]
    private var order: [String] = []
    private var deleted: Set<String> = []

    init() {
        for name in ReturnsDemoResponder.cases {
            guard let detail = ReturnsDemoResponder.object("returns-case-\(name)"), let id = detail.caseID else { continue }
            details[id] = detail
            order.append(id)
        }
    }

    func detail(_ id: String) -> Data? {
        deleted.contains(id) ? nil : details[id].map(ReturnsDemoResponder.data)
    }

    /// A page as the server sends it: open in `due` order over two pages, late, done, all.
    func list(filter: String, after: String?) -> Data? {
        page(filter: filter, after: after).map(ReturnsDemoResponder.data)
    }

    private func page(filter: String, after: String?) -> [String: Any]? {
        let open: Set<String> = ["imported", "printed", "dropped_off", "partly_refunded", "disputed"]
        let cases = order.filter { !deleted.contains($0) }.compactMap { details[$0]?["case"] as? [String: Any] }
        let items: [[String: Any]]
        switch filter {
        case "overdue": items = cases.filter { $0["overdue"] as? Bool == true }
        case "done": items = cases.filter { !open.contains($0["status"] as? String ?? "") }
        case "all": items = cases
        default: items = cases.filter { open.contains($0["status"] as? String ?? "") }
        }
        if filter == "open" || filter.isEmpty {
            // Two pages, so the list pages as it does against the server.
            let first = Array(items.prefix(2))
            if after == nil {
                let next: Any = items.count > 2 ? "demo.2" : NSNull()
                return ["items": first, "next_after": next]
            }
            return ["items": Array(items.dropFirst(2)), "next_after": NSNull()]
        }
        return ["items": items, "next_after": NSNull()]
    }

    func change(_ id: String, operation: String, body sent: Data) -> Data? {
        let body = ReturnsDemoResponder.dictionary(sent)
        guard var detail = details[id], var c = detail["case"] as? [String: Any] else { return nil }
        let today = Self.today()
        switch operation {
        case "returns_case_drop_off":
            c["status"] = "dropped_off"
            c["dropped_off_on"] = body["day"] as? String ?? today
            c["needs_drop_off"] = false
            if body["receipt_file_id"] != nil { c["receipt_file_id"] = body["receipt_file_id"] }
            c["actions"] = ["refund", "dispute", "cancel"]
        case "returns_case_refund":
            let paid = ((c["refunded_amount_cents"] as? Int) ?? 0) + ((body["amount_cents"] as? Int) ?? 0)
            c["refunded_amount_cents"] = paid
            c["refunded_on"] = body["day"] as? String ?? today
            let expected = c["expected_amount_cents"] as? Int
            if let expected, paid < expected {
                c["status"] = "partly_refunded"
                c["waiting_amount_cents"] = expected - paid
                c["actions"] = ["refund", "dispute", "cancel"]
            } else {
                c["status"] = "refunded"
                c["waiting_amount_cents"] = 0
                c["overdue"] = false
                c["actions"] = ["reopen"]
            }
        case "returns_case_dispute":
            c["status"] = "disputed"
            c["disputed_on"] = today
            c["actions"] = ["refund", "cancel"]
        case "returns_case_cancel":
            c["status"] = "cancelled"
            c["overdue"] = false
            c["actions"] = ["reopen"]
        case "returns_case_reopen":
            let dropped = c["dropped_off_on"] is String
            c["status"] = dropped ? "dropped_off" : "imported"
            c["actions"] = dropped ? ["refund", "dispute", "cancel"] : ["drop_off", "refund", "cancel"] + (c["label_id"] is String ? ["print"] : [])
        case "returns_case_update":
            for key in ["title", "order_ref", "tracking_number", "carrier", "notes", "expected_amount_cents", "requested_on", "drop_off_by", "refund_days"] {
                if let value = body[key] { c[key] = value }
            }
            if let name = body["shop_name"] as? String { c["shop"] = ["id": (c["shop"] as? [String: Any])?["id"] ?? UUID().uuidString.lowercased(), "name": name] }
            for key in body["clear"] as? [String] ?? [] { c[key == "shop" ? "shop" : key] = NSNull() }
        case "returns_case_receipt_set":
            c["receipt_file_id"] = body["file_id"]
        case "returns_case_receipt_delete":
            c["receipt_file_id"] = NSNull()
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

    /// A new return typed in: the phone case's shape with the form's fields.
    func create(_ sent: Data) -> Data {
        let body = ReturnsDemoResponder.dictionary(sent)
        var detail = ReturnsDemoResponder.object("returns-case-phone-case") ?? [:]
        var c = detail["case"] as? [String: Any] ?? [:]
        let id = UUID().uuidString.lowercased()
        c["id"] = id
        c["space_id"] = body["space_id"] ?? c["space_id"]
        c["title"] = body["title"] ?? ""
        c["shop"] = (body["shop_name"] as? String).map { ["id": UUID().uuidString.lowercased(), "name": $0] as [String: Any] } ?? NSNull()
        c["order_ref"] = body["order_ref"] ?? NSNull()
        c["expected_amount_cents"] = body["expected_amount_cents"] ?? NSNull()
        c["waiting_amount_cents"] = body["expected_amount_cents"] ?? NSNull()
        c["notes"] = body["notes"] ?? NSNull()
        c["tracking_number"] = NSNull()
        c["carrier"] = NSNull()
        c["label_id"] = NSNull()
        c["requested_on"] = Self.today()
        c["actions"] = ["drop_off", "refund", "cancel"]
        c["version"] = 1
        detail["case"] = c
        detail["label"] = NSNull()
        details[id] = detail
        order.insert(id, at: 0)
        return ReturnsDemoResponder.data(detail)
    }

    static func today() -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "Europe/Brussels") ?? .current
        let parts = calendar.dateComponents([.year, .month, .day], from: Date())
        return String(format: "%04d-%02d-%02d", parts.year ?? 2026, parts.month ?? 1, parts.day ?? 1)
    }
}
#endif
