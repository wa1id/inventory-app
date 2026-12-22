import AppCore
import Foundation
import HTTPTypes
@testable import Inventory
import InventoryStrings
import OpenAPIRuntime
import Synchronization
import Testing

/// The router's care for "Open in" copies (core.md: every copy "is deleted once its upload
/// succeeded or the person cancelled") and for what the last person had open.
@Suite("Thuis router: label copies and the end of a session (hosted)", .serialized)
@MainActor
struct ThuisRouterHostedTests {
    private func router() -> ThuisRouter {
        ThuisRouter(config: ThuisConfig(origin: ThuisConfig.productionOrigin, deviceName: "Test", language: "en"))
    }

    /// A file in this app's real `Documents/Inbox`, where "Open in" puts copies.
    private func inboxFile(_ name: String) throws -> URL {
        let inbox = try #require(ThuisRouter.inboxDirectory())
        try FileManager.default.createDirectory(at: inbox, withIntermediateDirectories: true)
        let file = inbox.appending(path: "router-test-\(UUID().uuidString)-\(name)")
        try Data("label".utf8).write(to: file)
        return file
    }

    private func exists(_ file: URL) -> Bool {
        FileManager.default.fileExists(atPath: file.path)
    }

    @Test("a swiped-away import sheet takes its copy with it; a replaced one's goes at once")
    func dismissedSheetDeletesItsCopy() throws {
        let router = router()
        let first = try inboxFile("a.pdf")
        let second = try inboxFile("b.pdf")
        router.presentLabelImport(first)
        router.presentLabelImport(second)
        #expect(!exists(first))
        #expect(exists(second))
        // A replaced sheet's onDismiss keeps the new one's copy.
        router.labelImportDismissed()
        #expect(exists(second))
        // The swipe sets the binding to nil, then onDismiss runs.
        router.labelImport = nil
        router.labelImportDismissed()
        #expect(!exists(second))
    }

    @Test("the end of a session closes the import, its copy, Account and the questions")
    func sessionEndedResetsWhatWasOpen() throws {
        let router = router()
        let file = try inboxFile("c.pdf")
        router.presentLabelImport(file)
        router.showsAccount = true
        router.accountPath = [.privacy]
        router.noticeDetail = NoticeDetail(title: "t", message: "m")
        router.sessionEnded()
        #expect(router.labelImport == nil)
        #expect(!exists(file))
        #expect(!router.showsAccount)
        #expect(router.accountPath.isEmpty)
        #expect(router.signOutQuestion == nil)
        #expect(router.noticeDetail == nil)
    }

    /// A signed-out app whose server answers `transport`.
    private func container(_ transport: ScriptedJoin) -> ThuisContainer {
        ThuisContainer(
            config: ThuisConfig(origin: ThuisConfig.productionOrigin, deviceName: "Test", language: "en"),
            store: InMemorySessionStore(),
            transport: transport,
            files: nil,
            defaults: UserDefaults(suiteName: "thuis.hostedTest.router") ?? .standard,
            isDemo: false,
            entries: []
        )
    }

    private func eventually(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(30))
        while !condition(), ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
    }

    @Test("an invite link that starts the app joins once the launch is over, not before")
    func inviteLinkStartsTheApp() async throws {
        let transport = ScriptedJoin()
        let container = container(transport)
        container.router.open(try #require(URL(string: "thuis://invite/thuis_i_code")))
        try await Task.sleep(for: .milliseconds(50))
        #expect(transport.operations.isEmpty)
        await container.launch()
        try await eventually { container.session.session != nil }
        #expect(container.session.session?.token == "thuis_s_new")
        #expect(transport.operations.first == "identity_auth_invite")

        // Someone is in now: another invite asks before it signs them out.
        container.router.scanned("https://thuis.wystudio.be/invite/thuis_i_other")
        #expect(container.router.signOutQuestion?.invite == "thuis_i_other")
        #expect(container.session.session?.token == "thuis_s_new")
    }

    @Test("a computer's code needs someone who is signed in, and anything else is not a Thuis code")
    func scannedWhileSignedOut() async throws {
        let container = container(ScriptedJoin())
        await container.launch()
        container.router.scanned("https://thuis.wystudio.be/sign-in/thuis_w_code")
        try await eventually { container.router.message != nil }
        #expect(container.router.message == L10n.Thuis.BrowserSignIn.signInFirst)
        #expect(container.router.browserQuestion == nil)
        container.router.scanned("https://elsewhere.example/invite/thuis_i_code")
        #expect(container.router.message == L10n.Thuis.Invite.notAnInvite)
        #expect(container.session.session == nil)
    }

    @Test("the sweep deletes old copies no flow holds, and nothing newer or held")
    func sweepKeepsHeldAndNewCopies() throws {
        let inbox = FileManager.default.temporaryDirectory.appending(path: "router-sweep-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: inbox, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: inbox) }
        let launch = Date()
        let old = Date(timeIntervalSinceNow: -3600)
        func file(_ name: String, date: Date) throws -> URL {
            let url = inbox.appending(path: name)
            try Data("label".utf8).write(to: url)
            try FileManager.default.setAttributes([.creationDate: date, .modificationDate: date], ofItemAtPath: url.path)
            return url
        }
        let orphan = try file("orphan.pdf", date: old)
        let held = try file("held.pdf", date: old)
        let fresh = try file("fresh.pdf", date: Date(timeIntervalSinceNow: 60))
        ThuisRouter.sweepInbox(inbox, keeping: [held], before: launch)
        #expect(!exists(orphan))
        #expect(exists(held))
        #expect(exists(fresh))
    }
}

/// Answers joining; every other request finds no server.
private final class ScriptedJoin: ClientTransport {
    private let sent = Mutex<[String]>([])
    var operations: [String] { sent.withLock { $0 } }

    func send(_ request: HTTPRequest, body: HTTPBody?, baseURL: URL, operationID: String) async throws -> (HTTPResponse, HTTPBody?) {
        sent.withLock { $0.append(operationID) }
        guard operationID == "identity_auth_invite" else { throw URLError(.notConnectedToInternet) }
        var response = HTTPResponse(status: .ok)
        response.headerFields[.contentType] = "application/json"
        return (response, HTTPBody("""
        {"token":"thuis_s_new","token_type":"Bearer","session_id":"s9","expires_at":"2027-03-14T10:00:00Z",
         "user":{"id":"01a2763b-2312-7906-9a56-ada759d7a19f","display_name":"Robin","is_admin":false}}
        """))
    }
}
