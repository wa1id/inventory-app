import Foundation
import InventoryStrings
import Observation
import OpenAPIRuntime
import Synchronization
import ThuisAPI

/// What the sign-in screen says went wrong (docs/thuis/sign-in.md, "Joining").
public enum SignInProblem: Sendable, Hashable, CaseIterable {
    /// The code is unknown, used or older than 15 minutes.
    case codeInvalid
    /// A 429.
    case tooManyTries
    /// Any other answer of the server.
    case failed
    /// A transport error: the server could not be reached.
    case unreachable

    public var text: String {
        switch self {
        case .codeInvalid: L10n.Thuis.SignIn.Failed.codeInvalid
        case .tooManyTries: L10n.Thuis.SignIn.tooManyTries
        case .failed: L10n.Thuis.SignIn.Failed.other
        case .unreachable: L10n.Thuis.SignIn.unreachable
        }
    }
}

/// What the session model asks of the composition root when a session begins and ends. The root
/// builds and tears down everything that belongs to one signed-in person (the cache owner, `/me`,
/// the features, the event stream).
@MainActor
public protocol SessionLifecycle: AnyObject {
    /// A session is in place: at launch from the Keychain (`signedInNow` false), after a sign-in
    /// (true). The root makes the person the cache's owner first (erasing another person's cache),
    /// then shows the shell and starts the features.
    func sessionStarted(_ session: ThuisSession, signedInNow: Bool) async
    /// The session ended. `eraseCache` is false after a 401 (the same person signing in again sees
    /// their data at once) and true after "Sign out". Never touches the person's local data folder
    /// (unsent drafts).
    func sessionEnded(_ reason: SignedOutReason, eraseCache: Bool) async
    /// How many things the features hold that have not reached the server (the drafts question).
    func unsentCount() -> Int
}

/// The session's whole life (docs/thuis/sign-in.md): the Keychain at launch, joining with a
/// scanned code, the 401 path, sign-out. It is the client's ``SessionTokenProvider``.
///
/// Rules it keeps:
/// - A stored session of another origin counts as none and is left in place.
/// - A 401 reported for a token it no longer holds is ignored (two requests failing at once report
///   the same token once in effect).
/// - A 401 keeps the cache; sign-out erases it; nothing erases the drafts.
@MainActor
@Observable
public final class SessionModel: SessionTokenProvider {
    public private(set) var state: SessionState = .loading
    /// The last sign-in failure, shown on the sign-in screen until the next attempt.
    public private(set) var signInProblem: SignInProblem?
    /// True while a scanned code is exchanged for a session.
    public private(set) var isSigningIn = false

    public let config: ThuisConfig
    @ObservationIgnored public weak var lifecycle: (any SessionLifecycle)?

    @ObservationIgnored private let store: any SessionStore
    @ObservationIgnored private let token = Mutex<String?>(nil)
    @ObservationIgnored private var client: Client?
    @ObservationIgnored private let clock: any Clock<Duration>
    @ObservationIgnored private var signingOut = false

    public init(
        config: ThuisConfig,
        store: any SessionStore,
        clock: any Clock<Duration> = ContinuousClock()
    ) {
        self.config = config
        self.store = store
        self.clock = clock
    }

    /// The client built with this model as its token provider (the composition root makes both).
    public func attach(client: Client) {
        self.client = client
    }

    /// The signed-in session, nil otherwise.
    public var session: ThuisSession? {
        if case .signedIn(let session) = state { session } else { nil }
    }

    // MARK: SessionTokenProvider

    public nonisolated func currentToken() async -> String? {
        token.withLock { $0 }
    }

    public nonisolated func sessionRejected(token rejected: String) async {
        await rejected401(rejected)
    }

    // MARK: Launch

    /// Reads the Keychain (no network). A session of this origin signs in at once; anything else
    /// shows sign-in, leaving another origin's session in place.
    public func restore() async {
        guard state == .loading else { return }
        let stored = (try? store.load()) ?? nil
        if let stored, stored.belongs(to: config) {
            await begin(stored, signedInNow: false)
        } else {
            state = .signedOut(.none)
        }
    }

    /// Stores `session` and signs in with it, as a sign-in would (the Debug dev launch, demo mode).
    /// Refused unless it belongs to this origin.
    public func use(_ session: ThuisSession) async throws {
        guard session.belongs(to: config) else { throw SessionModelError.otherOrigin }
        try store.save(session)
        await begin(session, signedInNow: true)
    }

    // MARK: Joining

    /// Signs this phone in with an invite's code (sign-in.md, "Joining"): someone new, or someone
    /// who is in already on another phone. One request; no browser, account or password.
    public func join(code: String) async {
        guard let client, session == nil, !isSigningIn else { return }
        isSigningIn = true
        defer { isSigningIn = false }
        signInProblem = nil
        let body = Components.Schemas.JoinWithInvite(code: code, deviceName: config.deviceName, platform: config.platform)
        let response: Components.Schemas.TokenResponse
        do {
            response = try await client.identityAuthInvite(body: .json(body)).value { try $0.ok.body.json }
        } catch let problem as ThuisProblem {
            signInProblem = switch problem.code {
            case .notFound: .codeInvalid
            case .tooManyRequests: .tooManyTries
            default: .failed
            }
            return
        } catch {
            signInProblem = .unreachable
            return
        }
        let session = ThuisSession(
            token: response.token,
            sessionID: response.sessionId,
            userID: response.user.id,
            expiresAt: response.expiresAt,
            origin: config.origin
        )
        // Keep it for the next launch. A Keychain that refuses keeps the session for this run
        // only: the person is signed in now, and needs a new code at the next launch.
        try? store.save(session)
        await begin(session, signedInNow: true)
    }

    /// The sign-in screen starts a new attempt: forget the last failure.
    public func clearSignInProblem() {
        signInProblem = nil
    }

    // MARK: Ending

    /// Account > Sign out, after the drafts question (the screen asks ``SessionLifecycle/unsentCount()``
    /// first). Tells the server (best effort, 2 s; offline still signs out here and the server's
    /// session ends on its own), forgets the session, erases the cache, shows sign-in.
    public func signOut() async {
        guard session != nil, !signingOut else { return }
        signingOut = true
        defer { signingOut = false }
        if let client {
            await Self.bounded(.seconds(2), clock: clock) {
                _ = try? await client.identityAuthLogout()
            }
        }
        token.withLock { $0 = nil }
        store.clear()
        state = .signedOut(.none)
        await lifecycle?.sessionEnded(.none, eraseCache: true)
    }

    /// The 401 path: only for the token still in use.
    private func rejected401(_ rejected: String) async {
        guard !signingOut, token.withLock({ $0 }) == rejected else { return }
        token.withLock { $0 = nil }
        store.clear()
        state = .signedOut(.sessionEnded)
        await lifecycle?.sessionEnded(.sessionEnded, eraseCache: false)
    }

    private func begin(_ session: ThuisSession, signedInNow: Bool) async {
        token.withLock { $0 = session.token }
        signInProblem = nil
        await lifecycle?.sessionStarted(session, signedInNow: signedInNow)
        // A 401 while starting (an expired session's first `/me`) has already signed out.
        guard token.withLock({ $0 }) == session.token else { return }
        state = .signedIn(session)
    }

    /// Runs `work`, giving up waiting after `limit` (the work is cancelled).
    static func bounded(_ limit: Duration, clock: any Clock<Duration>, _ work: @escaping @Sendable () async -> Void) async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await work() }
            group.addTask { try? await clock.sleep(for: limit) }
            await group.next()
            group.cancelAll()
        }
    }
}

public enum SessionModelError: Error, Sendable {
    /// The session was issued by another server than the one this build talks to.
    case otherOrigin
}
