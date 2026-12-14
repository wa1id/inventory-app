@testable import AppCore
import Foundation
import HTTPTypes
import Testing
import ThuisAPI

@Suite struct AppCoreRouteTests {
    let config = AppCoreFixtures.config

    private func route(_ text: String) -> ThuisRoute {
        ThuisRoute(url: URL(string: text)!, config: config)
    }

    @Test("every URL goes where core.md's routing table says")
    func table() {
        #expect(route("thuis://auth/callback?code=c&state=s") == .signInCallback(URL(string: "thuis://auth/callback?code=c&state=s")!))
        #expect(route("thuis://invite/AbC-12_x") == .invite(code: "AbC-12_x"))
        #expect(route("http://localhost:18180/invite/AbC-12_x") == .invite(code: "AbC-12_x"))
        #expect(route("https://thuis.wystudio.be/invite/AbC") == .ignored)
        #expect(route("http://localhost:18180/invite/a%20b") == .ignored)
        #expect(route("thuis://invite/") == .ignored)
        #expect(route("inventory://c/Tok3n") == .feature(URL(string: "inventory://c/Tok3n")!))
        #expect(route("thuis://returns/case/9") == .feature(URL(string: "thuis://returns/case/9")!))
        #expect(route("thuis://elsewhere") == .ignored)
        #expect(route("mailto:x@y.z") == .ignored)
        let pdf = URL(fileURLWithPath: "/tmp/Inbox/label.PDF")
        #expect(ThuisRoute(url: pdf, config: config) == .labelFile(pdf))
        #expect(ThuisRoute(url: URL(fileURLWithPath: "/tmp/Inbox/notes.txt"), config: config) == .ignored)
        for ext in ["png", "jpg", "jpeg", "heic"] {
            let file = URL(fileURLWithPath: "/tmp/a.\(ext)")
            #expect(ThuisRoute(url: file, config: config) == .labelFile(file))
        }
    }

    @Test("a scanned invite must be on this app's origin")
    func scanned() {
        #expect(ThuisRoute.inviteCode(scanned: " http://localhost:18180/invite/xyz \n", config: config) == "xyz")
        #expect(ThuisRoute.inviteCode(scanned: "thuis://invite/xyz", config: config) == "xyz")
        #expect(ThuisRoute.inviteCode(scanned: "https://evil.example/invite/xyz", config: config) == nil)
        #expect(ThuisRoute.inviteCode(scanned: "inventory://c/abc", config: config) == nil)
        #expect(ThuisRoute.inviteCode(scanned: "hello", config: config) == nil)
    }
}

@Suite struct AppCoreNotificationTextTests {
    private func text(_ kind: String, _ args: [String], language: String = "en") -> NotificationText {
        NotificationText(kind: kind, locArgs: args, title: "Server title", body: "Server body", language: language)
    }

    @Test("every kind of the contracts table and the kernel has the app's own words")
    func kinds() {
        #expect(text("printing.job_printed", []).title == "Label printed")
        #expect(text("printing.job_expired", []).body == "The printer was off. Print again when it’s on.")
        #expect(text("printing.job_failed", []).title == "The label didn’t print")
        #expect(text("returns.drop_off_due", ["Zalando · €20"]).body == "Zalando · €20")
        #expect(text("returns.refund_due", ["Bol"]).title == "Refund due tomorrow")
        #expect(text("returns.refund_due_yesterday", ["Bol"]).body == "Bol · due yesterday")
        #expect(text("returns.refund_overdue", ["Bol", "4"]).body == "Bol · 4 days late")
        #expect(text("identity.person_joined", ["Robin"]).title == "Robin joined Thuis")
        #expect(text("system.backup_failed", ["dump"]).body == "The database backup did not finish.")
        #expect(text("system.backup_failed", ["check"]).body == "The backup check found a problem.")
        #expect(text("system.backup_failed", ["restore_test"]).body == "The weekly restore test did not pass.")
        #expect(text("system.backup_overdue", ["offsite", "30"]).body == "No off-site backup has finished in the last 30 hours.")
        #expect(text("system.backup_recovered", ["predump"]).body == "The backup before the update worked again.")
        #expect(text("system.storage_low", ["7.9"]).title == "Storage almost full")
        #expect(text("system.storage_recovered", ["30.0"]).body == "There is enough free space for files again.")
    }

    @Test("a kind this build does not know: the server's English, or a plain Dutch line")
    func unknownKind() {
        #expect(text("garden.watered", []) == NotificationText(kind: "x", locArgs: [], title: "Server title", body: "Server body", language: "en"))
        #expect(text("garden.watered", [], language: "nl").body == "")
        #expect(text("returns.refund_overdue", []).body == " ·  days late")
    }

    @Test("notifications from the recorded list read as the app's text, unread first")
    func recordedList() throws {
        let page = try ThuisJSON.decoder.decode(Components.Schemas.PageNotification.self, from: Data(AppCoreFixtures.text("events_notifications_list.admin").utf8))
        let items = page.items.map { ThuisNotification($0, language: "en") }
        #expect(!items.isEmpty)
        #expect(items.allSatisfy { !$0.title.isEmpty })
        #expect(items.first?.ref.kind == page.items.first?.kind)
    }
}

@Suite struct AppCoreOutputTests {
    @Test("value maps a documented problem with its reason and Retry-After, and an undocumented status")
    func problems() async throws {
        let transport = AppCoreScriptedTransport(["identity_sessions_revoke": [
            .problem(.notFound, AppCoreFixtures.problem(status: 404, code: "not_found", reason: "identity.session_gone")),
            .empty(.badGateway),
            .empty(.noContent),
        ]])
        let client = AppCoreFixtures.client(transport)
        do {
            try await client.identitySessionsRevoke(path: .init(id: "s1")).value { _ = try $0.noContent }
            Issue.record("expected a problem")
        } catch let problem as ThuisProblem {
            #expect(problem.code == .notFound)
            #expect(problem.reason == "identity.session_gone")
            #expect(problem.status == 404)
        }
        do {
            try await client.identitySessionsRevoke(path: .init(id: "s1")).value { _ = try $0.noContent }
            Issue.record("expected a problem")
        } catch let problem as ThuisProblem {
            #expect(problem.status == 502)
            #expect(problem.reason == nil)
        }
        try await client.identitySessionsRevoke(path: .init(id: "s1")).value { _ = try $0.noContent }
    }

    @Test("every problem code has core's text; every sign-in failure too")
    func texts() {
        for code in ProblemCode.allCases { #expect(!CoreProblemTexts.text(for: code).isEmpty) }
        #expect(CoreProblemTexts.text(for: .notFound) == "This was removed.")
        for failure in SignInFailure.allCases { #expect(!failure.text.isEmpty) }
        #expect(SignInFailure.notInvited.text == "This account isn’t part of the household yet. Ask the person who runs Thuis for an invite.")
        #expect(SignInProblem.tooManyTries.text == "Too many tries. Try again in a minute.")
        let texts = ProblemTexts.thuis(language: "en")
        let problem = ThuisProblem(status: 409, code: .conflict, retryAfter: nil)
        #expect(texts.text(for: problem) == "This can’t be done right now.")
    }
}

@MainActor
@Suite struct AppCoreConnectivityTests {
    @Test("a transport error means offline, any response online again; the path resets it")
    func follows() async throws {
        let connectivity = Connectivity()
        let transport = AppCoreScriptedTransport(["me_get": [.failure, .problem(.unauthorized, AppCoreFixtures.problem(status: 401, code: "unauthenticated"))]])
        let client = AppCoreFixtures.client(transport, connectivity: connectivity)
        #expect(connectivity.isOnline)
        _ = try? await client.meGet()
        #expect(!connectivity.isOnline)
        _ = try? await client.meGet()
        #expect(connectivity.isOnline)
        connectivity.pathChanged(false)
        #expect(!connectivity.isOnline)
        connectivity.pathChanged(true)
        #expect(connectivity.isOnline)
        #expect(ConnectivityMiddleware.isCancellation(CancellationError()))
        #expect(ConnectivityMiddleware.isCancellation(URLError(.cancelled)))
        #expect(!ConnectivityMiddleware.isCancellation(URLError(.timedOut)))
    }
}

@MainActor
@Suite struct AppCoreSessionsModelTests {
    @Test("the recorded list shows only the person's app and web sessions, this phone first")
    func shown() throws {
        let page = try ThuisJSON.decoder.decode(Components.Schemas.PageSessionInfo.self, from: Data(AppCoreFixtures.text("identity_sessions_list.admin").utf8))
        let userID = try #require(page.items.first?.userId)
        var items = page.items
        if let index = items.firstIndex(where: { $0.kind == .app }) { items[index].current = true }
        let shown = SessionsModel.shown(items, userID: userID)
        #expect(shown.allSatisfy { $0.kind == .app || $0.kind == .web })
        #expect(shown.first?.current == true)
        #expect(!shown.contains { $0.kind == .agent })
    }

    @Test("signing out another session revokes it and reloads; this phone is never revoked")
    func revoke() async throws {
        let list = try AppCoreFixtures.text("identity_sessions_list.admin")
        let page = try ThuisJSON.decoder.decode(Components.Schemas.PageSessionInfo.self, from: Data(list.utf8))
        let userID = try #require(page.items.first?.userId)
        let transport = AppCoreScriptedTransport([
            "identity_sessions_list": [.ok(list)],
            "identity_sessions_revoke": [.empty(.noContent)],
        ])
        let model = SessionsModel(client: AppCoreFixtures.client(transport), userID: userID)
        await model.load()
        let other = try #require(model.sessions.first { !$0.current })
        await model.revoke(other)
        #expect(transport.sent("identity_sessions_revoke").count == 1)
        #expect(transport.sent("identity_sessions_list").count == 2)
        #expect(transport.sent("identity_sessions_list").first?.path?.contains("user_id=") == true)
        var current = other
        current.current = true
        await model.revoke(current)
        #expect(transport.sent("identity_sessions_revoke").count == 1)
    }
}
