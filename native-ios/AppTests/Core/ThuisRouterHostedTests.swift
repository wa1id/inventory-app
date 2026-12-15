import AppCore
import Foundation
@testable import Inventory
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
