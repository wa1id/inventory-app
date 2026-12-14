import Foundation
import Synchronization

/// An app session from `POST /api/v1/auth/token` (docs/thuis/sign-in.md).
///
/// The token is the only secret the app holds for Thuis. It lives in the Keychain
/// (``SessionStore``), never in UserDefaults, the cache, logs or telemetry.
public struct ThuisSession: Sendable, Hashable, Codable {
    /// The bearer token (`Authorization: Bearer <token>`).
    public var token: String
    /// The session's id, for "Sign out this phone" and the session list.
    public var sessionID: String
    /// Who signed in.
    public var userID: String
    /// When it ends unless used again (the server slides it to 90 days after last use). Advisory:
    /// the server's 401 is what ends a session, never this date.
    public var expiresAt: Date?
    /// The server that issued it (`https://thuis.wystudio.be`, or a Debug build's local server). A
    /// token is only ever sent to this origin: the app ignores a stored session whose origin is not
    /// its current ``ThuisConfig/origin``, and the share extension talks to this origin
    /// (docs/thuis/sign-in.md, "Session sharing").
    public var origin: URL

    public init(token: String, sessionID: String, userID: String, expiresAt: Date?, origin: URL) {
        self.token = token
        self.sessionID = sessionID
        self.userID = userID
        self.expiresAt = expiresAt
        self.origin = origin
    }

    /// Whether this session belongs to the server `config` talks to (scheme, host and port).
    public func belongs(to config: ThuisConfig) -> Bool {
        ThuisConfig.sameOrigin(origin, config.origin)
    }
}

/// Where the session is kept. The live store writes one Keychain item that the share extension
/// can read too (docs/thuis/label-editor.md, "Share extension"); tests use ``InMemorySessionStore``.
public protocol SessionStore: Sendable {
    /// The stored session, or nil when signed out.
    func load() throws -> ThuisSession?
    /// Replaces the stored session.
    func save(_ session: ThuisSession) throws
    /// Forgets the session (sign-out, revoked, disabled). Never throws: a failure to delete is
    /// logged and the in-memory state is signed out anyway.
    func clear()
}

/// A session store in memory, for tests and previews.
public final class InMemorySessionStore: SessionStore {
    private let state: Mutex<ThuisSession?>

    public init(_ session: ThuisSession? = nil) {
        state = Mutex(session)
    }

    public func load() throws -> ThuisSession? { state.withLock { $0 } }
    public func save(_ session: ThuisSession) throws { state.withLock { $0 = session } }
    public func clear() { state.withLock { $0 = nil } }
}

/// Why the app is signed out, for the sign-in screen's message (docs/thuis/sign-in.md, "Lifecycle").
public enum SignedOutReason: Sendable, Hashable {
    /// First run, or the person signed out themselves.
    case none
    /// The server answered 401 (expired after 90 days unused, or revoked from another device or
    /// the console). The cache is kept until a different person signs in.
    case sessionEnded
    /// The sign-in callback said `account_disabled`. (A deactivation shows up as a plain 401
    /// first, `sessionEnded`: the server sends the person no event that tells the two apart.)
    case accountDisabled
}

/// The session as the app shell sees it.
public enum SessionState: Sendable, Hashable {
    /// Reading the Keychain at launch.
    case loading
    case signedOut(SignedOutReason)
    case signedIn(ThuisSession)
}
