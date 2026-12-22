#if DEBUG
// DEBUG only (dev-loop.md, "Demo mode"): kept out of Release builds; check-release.sh asserts the
// names `DemoTransport` and `DemoResponder` are absent from the Release binaries, and project.yml
// keeps every `*/Demo/Fixtures/*` out of the Preview and Release bundles.
import AppCore
import Foundation
import HTTPTypes
import OpenAPIRuntime

/// An area's answers in demo mode (`-demo YES`). Each area writes one in its own `Demo/` folder,
/// with its recorded JSON in `Demo/Fixtures/` beside it, and hands it over through its
/// ``ThuisFeatureEntry/demoResponder``.
protocol DemoResponder: Sendable {
    /// The answer to `operationID` (the server's operation id, `me_get`), or nil to let the next
    /// responder answer.
    func respond(to request: HTTPRequest, body: HTTPBody?, operationID: String) async throws -> (HTTPResponse, HTTPBody?)?
}

/// The transport of demo mode: core's own answers (`/me`, notifications, sessions, the event
/// stream), then each area's responder in turn; anything nobody answers is a 404 problem.
struct DemoTransport: ClientTransport {
    let responders: [any DemoResponder]

    @MainActor
    static func make() -> DemoTransport {
        DemoTransport(responders: [CoreDemoResponder()] + ThuisFeatureCatalog.entries.compactMap(\.demoResponder))
    }

    /// The demo person's session (never stored in the Keychain: demo mode uses memory only).
    static func session(origin: URL) -> ThuisSession {
        ThuisSession(
            token: "thuis_s_demo",
            sessionID: "5d1c2b3a-7e6f-4a8b-9c0d-1e2f3a4b5c6d",
            userID: "0f5b6a52-3c1e-4c8e-9a51-6b2f1d0c7a11",
            expiresAt: nil,
            origin: origin
        )
    }

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        for responder in responders {
            if let answer = try await responder.respond(to: request, body: body, operationID: operationID) { return answer }
        }
        return Self.problem(status: .notFound, code: "not_found")
    }

    // MARK: Helpers for responders

    /// A recorded JSON file of the app bundle (`Demo/Fixtures/<name>.json`).
    static func fixture(_ name: String) -> Data? {
        Bundle.main.url(forResource: name, withExtension: "json").flatMap { try? Data(contentsOf: $0) }
    }

    static func json(_ data: Data, status: HTTPResponse.Status = .ok) -> (HTTPResponse, HTTPBody?) {
        var response = HTTPResponse(status: status)
        response.headerFields[.contentType] = "application/json"
        return (response, HTTPBody(data))
    }

    static func empty(status: HTTPResponse.Status = .noContent) -> (HTTPResponse, HTTPBody?) {
        (HTTPResponse(status: status), nil)
    }

    static func problem(status: HTTPResponse.Status, code: String, reason: String? = nil) -> (HTTPResponse, HTTPBody?) {
        var object: [String: Any] = ["type": "about:blank", "title": status.reasonPhrase, "status": status.code, "code": code]
        if let reason { object["reason"] = reason }
        var response = HTTPResponse(status: status)
        response.headerFields[.contentType] = "application/problem+json"
        return (response, HTTPBody((try? JSONSerialization.data(withJSONObject: object)) ?? Data()))
    }
}

/// Core's demo answers.
struct CoreDemoResponder: DemoResponder {
    func respond(to request: HTTPRequest, body: HTTPBody?, operationID: String) async throws -> (HTTPResponse, HTTPBody?)? {
        switch operationID {
        case "me_get":
            return DemoTransport.fixture("core-me").map { DemoTransport.json($0) }
        case "events_notifications_list":
            return DemoTransport.fixture("core-notifications").map { DemoTransport.json(Self.recent($0)) }
        case "events_notifications_count":
            return DemoTransport.json(Data(#"{"unread":2}"#.utf8))
        case "events_notifications_read", "identity_sessions_revoke", "identity_auth_logout":
            return DemoTransport.empty()
        case "events_notifications_read_all":
            return DemoTransport.json(Data(#"{"marked":2}"#.utf8))
        case "identity_sessions_list":
            return DemoTransport.fixture("core-sessions").map { DemoTransport.json(Self.recent($0)) }
        case "events_stream_open":
            return Self.quietStream()
        case "authz_presets_list":
            return DemoTransport.fixture("core-presets").map { DemoTransport.json($0) }
        case "authz_spaces_list":
            return DemoTransport.fixture("core-spaces").map { DemoTransport.json($0) }
        case "authz_people_list":
            return DemoTransport.fixture("core-people").map { DemoTransport.json($0) }
        case "identity_invites_create":
            return DemoTransport.json(Self.invite(body: try await Self.data(of: body)), status: .created)
        case "identity_invites_get":
            return DemoTransport.json(Self.inviteStatus())
        default:
            return nil
        }
    }

    /// The fixture's times moved so the newest is a few minutes old (screenshots read "now").
    static func recent(_ data: Data) -> Data {
        guard var object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              var items = object["items"] as? [[String: Any]] else { return data }
        let format = Date.ISO8601FormatStyle()
        let anchor = (try? format.parse("2026-12-14T09:10:00Z")) ?? Date()
        let shift = Date().timeIntervalSince(anchor)
        for index in items.indices {
            for key in ["created_at", "last_seen_at", "read_at"] {
                if let text = items[index][key] as? String, let date = try? format.parse(text) {
                    items[index][key] = format.format(date.addingTimeInterval(shift))
                }
            }
        }
        object["items"] = items
        return (try? JSONSerialization.data(withJSONObject: object)) ?? data
    }

    private static func data(of body: HTTPBody?) async throws -> Data {
        guard let body else { return Data() }
        return try await Data(collecting: body, upTo: 1 << 20)
    }

    /// A made-up invite; its code works nowhere.
    static func invite(body: Data) -> Data {
        let asked = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any]
        let person = asked?["user_id"] as? String
        let object: [String: Any] = [
            "id": "7e000000-0000-4000-8000-000000000001",
            "user_id": person ?? "7e000000-0000-4000-8000-000000000002",
            "new_person": person == nil,
            "url": "https://thuis.example/invite/thuis_i_demo-code-that-works-nowhere-0123456789abcdef",
            "qr_svg_url": "/api/v1/invites/7e000000-0000-4000-8000-000000000001/qr.svg",
            "expires_at": Date.ISO8601FormatStyle().format(Date(timeIntervalSinceNow: 15 * 60)),
        ]
        return (try? JSONSerialization.data(withJSONObject: object)) ?? Data()
    }

    /// Nobody scans the demo's code: it stays open.
    static func inviteStatus() -> Data {
        Data("""
        {"id":"7e000000-0000-4000-8000-000000000001","user_id":"7e000000-0000-4000-8000-000000000002",
         "display_name":"Robin","state":"open","expires_at":"2099-01-01T00:00:00Z"}
        """.utf8)
    }

    /// An event stream that stays open and only says it is alive.
    static func quietStream() -> (HTTPResponse, HTTPBody?) {
        let stream = AsyncStream<ArraySlice<UInt8>> { continuation in
            let task = Task {
                continuation.yield(ArraySlice(": connected\nretry: 3000\n\n".utf8))
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(20))
                    continuation.yield(ArraySlice(": keep-alive\n\n".utf8))
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
        var response = HTTPResponse(status: .ok)
        response.headerFields[.contentType] = "text/event-stream"
        return (response, HTTPBody(stream, length: .unknown, iterationBehavior: .single))
    }
}

/// A throwaway defaults suite, so demo choices never reach the real app's.
enum DemoDefaults {
    static func make() -> UserDefaults {
        let name = "thuis.demo"
        UserDefaults.standard.removePersistentDomain(forName: name)
        return UserDefaults(suiteName: name) ?? .standard
    }
}
#endif
