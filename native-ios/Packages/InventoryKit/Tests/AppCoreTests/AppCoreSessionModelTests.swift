import AppCore
import Foundation
import Testing
import ThuisAPI

/// What the session model asked of the composition root.
@MainActor
private final class AppCoreLifecycleRecorder: SessionLifecycle {
    var started: [(String, Bool)] = []
    var ended: [(SignedOutReason, Bool)] = []
    var unsent = 0
    /// Runs inside `sessionStarted` (a `/me` that answers 401 while starting).
    var onStart: (() async -> Void)?

    func sessionStarted(_ session: ThuisSession, signedInNow: Bool) async {
        started.append((session.userID, signedInNow))
        await onStart?()
    }

    func sessionEnded(_ reason: SignedOutReason, eraseCache: Bool) async {
        ended.append((reason, eraseCache))
    }

    func unsentCount() -> Int { unsent }
}

@MainActor
@Suite struct AppCoreSessionModelTests {
    let config = AppCoreFixtures.config

    private func session(token: String = "tok-1", user: String = "u1", origin: URL? = nil) -> ThuisSession {
        ThuisSession(token: token, sessionID: "s-\(token)", userID: user, expiresAt: nil, origin: origin ?? config.origin)
    }

    private func make(
        stored: ThuisSession? = nil,
        transport: AppCoreScriptedTransport = AppCoreScriptedTransport()
    ) -> (SessionModel, InMemorySessionStore, AppCoreLifecycleRecorder, AppCoreScriptedTransport) {
        let store = InMemorySessionStore(stored)
        let model = SessionModel(config: config, store: store)
        let client = ThuisClientFactory.make(config: config, session: model, appVersion: "0.3.0 (19)", transport: transport)
        model.attach(client: client)
        let lifecycle = AppCoreLifecycleRecorder()
        model.lifecycle = lifecycle
        return (model, store, lifecycle, transport)
    }

    @Test("a stored session of this origin signs in at launch without the network")
    func restoresAStoredSession() async throws {
        let (model, _, lifecycle, transport) = make(stored: session())
        await model.restore()
        #expect(model.state == .signedIn(session()))
        #expect(await model.currentToken() == "tok-1")
        #expect(lifecycle.started.map(\.1) == [false])
        #expect(transport.sent.isEmpty)
    }

    @Test("a session of another origin counts as none and stays in the Keychain")
    func otherOriginIsLeftInPlace() async throws {
        let other = session(origin: ThuisConfig.productionOrigin)
        let (model, store, lifecycle, _) = make(stored: other)
        await model.restore()
        #expect(model.state == .signedOut(.none))
        #expect(try store.load() == other)
        #expect(lifecycle.started.isEmpty)
        await #expect(throws: SessionModelError.otherOrigin) { try await model.use(other) }
    }

    @Test("a 401 signs out, keeps the cache and forgets the session; a second 401 for it does nothing")
    func unauthorizedSignsOutOnce() async throws {
        let transport = AppCoreScriptedTransport(["me_get": [.problem(.unauthorized, AppCoreFixtures.problem(status: 401, code: "unauthenticated"))]])
        let (model, store, lifecycle, _) = make(stored: session(), transport: transport)
        await model.restore()
        let client = ThuisClientFactory.make(config: config, session: model, appVersion: "x", transport: transport)
        _ = try? await client.meGet()
        _ = try? await client.meGet()
        #expect(model.state == .signedOut(.sessionEnded))
        #expect(try store.load() == nil)
        #expect(await model.currentToken() == nil)
        #expect(lifecycle.ended.count == 1)
        #expect(lifecycle.ended.first?.0 == .sessionEnded)
        #expect(lifecycle.ended.first?.1 == false)
    }

    @Test("a 401 reported for a token no longer in use is ignored")
    func staleTokenIsIgnored() async throws {
        let (model, _, lifecycle, _) = make(stored: session(token: "tok-2"))
        await model.restore()
        await model.sessionRejected(token: "tok-1")
        #expect(model.state == .signedIn(session(token: "tok-2")))
        #expect(lifecycle.ended.isEmpty)
    }

    @Test("a 401 while starting (an expired session's first /me) leaves the app signed out")
    func unauthorizedWhileStarting() async throws {
        let (model, _, lifecycle, _) = make(stored: session())
        lifecycle.onStart = { await model.sessionRejected(token: "tok-1") }
        await model.restore()
        #expect(model.state == .signedOut(.sessionEnded))
    }

    @Test("sign-out tells the server, clears the Keychain and erases the cache")
    func signOut() async throws {
        let transport = AppCoreScriptedTransport(["identity_auth_logout": [.empty(.noContent)]])
        let (model, store, lifecycle, _) = make(stored: session(), transport: transport)
        await model.restore()
        await model.signOut()
        #expect(transport.sent("identity_auth_logout").count == 1)
        #expect(transport.sent("identity_auth_logout").first?.headerFields[.authorization] == "Bearer tok-1")
        #expect(model.state == .signedOut(.none))
        #expect(try store.load() == nil)
        #expect(lifecycle.ended.first?.1 == true)
    }

    @Test("sign-out offline still signs out here")
    func signOutOffline() async throws {
        let transport = AppCoreScriptedTransport(["identity_auth_logout": [.failure]])
        let (model, store, lifecycle, _) = make(stored: session(), transport: transport)
        await model.restore()
        await model.signOut()
        #expect(model.state == .signedOut(.none))
        #expect(try store.load() == nil)
        #expect(lifecycle.ended.count == 1)
    }

    private static let joined = """
    {"token":"thuis_s_new","token_type":"Bearer","session_id":"s9","expires_at":"2027-03-14T10:00:00Z",
     "user":{"id":"01a2763b-2312-7906-9a56-ada759d7a19f","display_name":"Robin","is_admin":false}}
    """

    @Test("a scanned code signs this phone in: one request, the session stored with this origin")
    func join() async throws {
        let transport = AppCoreScriptedTransport(["identity_auth_invite": [.ok(Self.joined)]])
        let (model, store, lifecycle, _) = make(transport: transport)
        await model.restore()
        await model.join(code: "c0de")
        let stored = try #require(try store.load())
        #expect(stored.token == "thuis_s_new")
        #expect(stored.sessionID == "s9")
        #expect(stored.origin == config.origin)
        #expect(model.state == .signedIn(stored))
        #expect(lifecycle.started.map(\.1) == [true])
        #expect(transport.sent.count == 1)
        let sent = try #require(transport.sent("identity_auth_invite").first)
        #expect(sent.headerFields[.authorization] == nil)
        // Someone is in: another code does nothing until they are signed out.
        await model.join(code: "other")
        #expect(transport.sent.count == 1)
    }

    @Test("a code that does not work, a 429, no answer: each says what to do, and none is a 401")
    func joinFailures() async throws {
        let transport = AppCoreScriptedTransport(["identity_auth_invite": [
            .problem(.notFound, AppCoreFixtures.problem(status: 404, code: "not_found", reason: "identity.invite_invalid")),
            .problem(.tooManyRequests, AppCoreFixtures.problem(status: 429, code: "too_many_requests")),
            .failure,
            .problem(.serviceUnavailable, AppCoreFixtures.problem(status: 503, code: "unavailable")),
        ]])
        let (model, store, lifecycle, _) = make(transport: transport)
        await model.restore()
        for expected in [SignInProblem.codeInvalid, .tooManyTries, .unreachable, .failed] {
            await model.join(code: "c")
            #expect(model.signInProblem == expected)
        }
        #expect(model.state == .signedOut(.none))
        #expect(try store.load() == nil)
        #expect(lifecycle.started.isEmpty)
        #expect(lifecycle.ended.isEmpty)
        model.clearSignInProblem()
        #expect(model.signInProblem == nil)
    }

    @Test("the dev session is used like a real one")
    func useStoresTheSession() async throws {
        let (model, store, _, _) = make()
        await model.restore()
        try await model.use(session(token: "dev"))
        #expect(try store.load()?.token == "dev")
        #expect(model.session?.token == "dev")
    }
}
