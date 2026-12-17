import AppCore
import FeatureReturns
import Foundation
import HTTPTypes
@testable import Inventory
import LabelEditor
import OpenAPIRuntime
import Testing
import ThuisAPI

/// Returns in the app (docs/thuis/returns.md, "Tests"): the store against a replaying transport
/// (the recorded demo answers in the app bundle) and the entry the composition root lists.
@Suite("Returns (hosted)", .serialized)
@MainActor
struct ReturnsHostedTests {
    @Test("the entry is returns', with its cache tables and its demo answers")
    func entry() throws {
        let entry = try #require(ReturnsFeatureEntry.entry)
        #expect(entry.key == .returns)
        #expect(entry.schemas.contains { $0 == ReturnsCacheSchema.self })
        #expect(entry.demoResponder != nil)
        #expect(ThuisFeatureCatalog.entries.contains { $0.key == .returns })
    }

    @Test("the store reads the waiting list newest first, the summary, All, and a case with its label")
    func storeReadsTheRecordedAnswers() async throws {
        let (store, _, cache, account) = try await Self.store()
        await store.load()
        #expect(store.listState == .loaded)
        #expect(store.filter == .waiting)
        #expect(store.rows.map(ReturnsFormat.name(of:)) == ["Phone case", "Headphones", "Winter coat, size M", "Zalando"])
        #expect(store.nextAfter == nil)
        let words = ReturnsFormat(moneyLocale: Locale(identifier: "en_GB")).summary(try #require(store.summary))
        #expect(words.amount == "€268.90")
        #expect(words.from == "from 3 returns · 1 more has no amount yet")
        #expect(words.headline == "€268.90 waiting in 3 returns")

        await store.show(filter: .all)
        #expect(store.rows.map(ReturnsFormat.name(of:)) == ["Phone case", "Desk lamp", "Running shoes", "Headphones", "Winter coat, size M", "Zalando"])
        #expect(store.rows.filter { $0.refundReceivedOn != nil }.map(\.title) == ["IKEA", "Zalando"])

        let zalando = "01a2763b-2734-7ec4-aa2e-546e8e4d48ec"
        await store.loadCase(zalando)
        let view = try #require(store.details[zalando])
        #expect(view.value.actions == [.edit, .print])
        #expect(view.label?.atSavedPosition == true)
        #expect(view.label?.hasSavedPosition == true)

        // The phone's copy: the same list again, read from the cache alone.
        await store.flush()
        let offline = ReturnsStore(client: Self.offlineClient(), cache: cache, account: account, sleep: { _ in })
        await offline.load()
        #expect(offline.rows.map(\.title) == ["Amazon", "Coolblue", "Bol.com", "Zalando"])
        #expect(offline.listIsCached)
    }

    @Test("the refund mark and its undo replace the case everywhere: the newest version wins")
    func refundMarkUpdatesTheStore() async throws {
        let (store, actions, _, _) = try await Self.store()
        await store.load()
        let headphones = "01a2763b-292b-7b78-917b-a95b5953f2e5"
        await store.loadCase(headphones)
        let before = try #require(store.value(headphones))
        #expect(before.refundReceivedOn == nil)
        #expect(await actions.setRefundReceived(before, true) == .done(message: "The refund is marked as received."))
        let received = try #require(store.value(headphones))
        #expect(received.refundReceivedOn == ReturnsDay.today().description)
        #expect(received.version > before.version)

        #expect(await actions.setRefundReceived(received, false) == .done(message: "The refund is waiting again."))
        let waiting = try #require(store.value(headphones))
        #expect(waiting.refundReceivedOn == nil)
        #expect(waiting.version > received.version)
        #expect(store.rows.first { $0.id == headphones }?.version == waiting.version)
    }

    @Test("the edit sheet's form saves the note and the amount, and clears what was emptied")
    func editSavesTheNoteAndTheAmount() async throws {
        let (store, actions, _, _) = try await Self.store()
        let phone = "01a2763b-29a0-7bf1-9a38-88bca0d94772"
        await store.loadCase(phone)
        let before = try #require(store.value(phone))
        var form = ReturnsCaseForm(before, format: ReturnsFormat(moneyLocale: Locale(identifier: "nl_BE")))
        form.notes = ""
        form.refundAmount = "12,50"
        #expect(await actions.update(form) == .done(message: "Saved."))
        let after = try #require(store.value(phone))
        #expect(after.notes == nil)
        #expect(after.expectedAmountCents == 1250)
        #expect(ReturnsFormat.name(of: after) == "Amazon")
    }

    @Test("delete, then undo brings the return back")
    func deleteAndUndo() async throws {
        let (store, actions, _, _) = try await Self.store()
        await store.load()
        let coat = "01a2763b-290e-7266-9051-f71dac8fd5bd"
        let c = try #require(store.value(coat))
        #expect(await actions.delete(c) == .done(message: "The return is deleted."))
        #expect(!store.rows.contains { $0.id == coat })
        #expect(await actions.restore(c).succeeded)
        #expect(store.value(coat) != nil)
    }

    // MARK: Support

    static func client(_ responders: [any DemoResponder]) -> Client {
        let config = ThuisConfig(origin: ThuisConfig.productionOrigin, deviceName: "Test", language: "en")
        return ThuisClientFactory.make(config: config, session: ReturnsHostedToken(), appVersion: "test", transport: DemoTransport(responders: responders))
    }

    static func offlineClient() -> Client {
        client([ReturnsOfflineResponder()])
    }

    static func store() async throws -> (ReturnsStore, ReturnsActions, ThuisCache, LabelImportAccount) {
        let client = client([CoreDemoResponder(), ReturnsDemoChain()])
        let me = try await client.meGet().value { try $0.ok.body.json }
        let account = LabelImportAccount(me: me, client: client)
        let cache = try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let store = ReturnsStore(client: client, cache: cache, account: account, sleep: { _ in })
        let actions = ReturnsActions(store: store, texts: ProblemTexts.thuis(language: "en"), account: account)
        return (store, actions, cache, account)
    }
}

private struct ReturnsHostedToken: SessionTokenProvider {
    func currentToken() async -> String? { "thuis_s_demo" }
    func sessionRejected(token: String) async {}
}

/// No server: every request fails as offline does.
private struct ReturnsOfflineResponder: DemoResponder {
    func respond(to request: HTTPRequest, body: HTTPBody?, operationID: String) async throws -> (HTTPResponse, HTTPBody?)? {
        throw URLError(.notConnectedToInternet)
    }
}
