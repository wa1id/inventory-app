import Foundation
import Observation
import OpenAPIRuntime
import ThuisAPI

/// Account > Sessions (sign-in.md, "The session's life"): the person's app and browser sessions,
/// this phone's first; signing out another one. Agent sessions (print computers) stay in the
/// console.
@MainActor
@Observable
public final class SessionsModel {
    public typealias Session = Components.Schemas.PageSessionInfo.ItemsPayloadPayload

    public private(set) var sessions: [Session] = []
    public private(set) var isLoading = false
    public private(set) var loadFailed = false
    /// The last sign-out of another session was refused (shown with ``ProblemTexts``).
    public private(set) var revokeProblem: ThuisProblem?

    @ObservationIgnored private let client: Client
    @ObservationIgnored private let userID: String

    public init(client: Client, userID: String) {
        self.client = client
        self.userID = userID
    }

    public func load() async {
        isLoading = true
        defer { isLoading = false }
        do {
            var all: [Session] = []
            var after: String?
            repeat {
                let page = try await client.identitySessionsList(query: .init(userId: userID, limit: 100, after: after)).value { try $0.ok.body.json }
                all += page.items
                after = page.nextAfter
            } while after != nil && all.count < 500
            sessions = Self.shown(all, userID: userID)
            loadFailed = false
        } catch {
            loadFailed = true
        }
    }

    /// Signs out another session, then reloads. This phone's own is never offered here.
    public func revoke(_ session: Session) async {
        guard !session.current else { return }
        revokeProblem = nil
        do {
            try await client.identitySessionsRevoke(path: .init(id: session.id)).value { _ = try $0.noContent }
        } catch let problem as ThuisProblem {
            // Already gone is what the person wanted.
            if problem.code != .notFound { revokeProblem = problem }
        } catch {
            loadFailed = true
        }
        await load()
    }

    /// The person's own app and web sessions: this phone first, then the most recently used.
    public static func shown(_ sessions: [Session], userID: String) -> [Session] {
        sessions
            .filter { $0.userId == userID && ($0.kind == .app || $0.kind == .web) }
            .sorted { a, b in
                if a.current != b.current { return a.current }
                return (a.lastSeenAt ?? a.createdAt) > (b.lastSeenAt ?? b.createdAt)
            }
    }
}
