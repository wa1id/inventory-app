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

    @Test("the store reads the list in pages, the summary and a case with its timeline")
    func storeReadsTheRecordedAnswers() async throws {
        let (store, _, cache, account) = try await Self.store()
        await store.load()
        #expect(store.listState == .loaded)
        #expect(store.rows.map(\.title) == ["Winter coat", "Phone case"])
        #expect(store.nextAfter != nil)
        await store.loadMore()
        #expect(store.rows.map(\.title) == ["Winter coat", "Phone case", "Headphones", "Zalando"])
        #expect(store.nextAfter == nil)
        let words = ReturnsFormat(moneyLocale: Locale(identifier: "en_GB")).summary(try #require(store.summary))
        #expect(words.amount == "€168.95")

        let coat = "01a2763b-290e-7266-9051-f71dac8fd5bd"
        await store.loadCase(coat)
        let view = try #require(store.details[coat])
        #expect(view.value.status == .droppedOff)
        #expect(view.value.actions == [.refund, .dispute, .cancel])
        #expect(!view.timeline.isEmpty)

        // The phone's copy: the same list again, read from the cache alone.
        await store.flush()
        let offline = ReturnsStore(client: Self.offlineClient(), cache: cache, account: account, sleep: { _ in })
        await offline.load()
        #expect(offline.rows.map(\.title) == ["Winter coat", "Phone case", "Headphones", "Zalando"])
        #expect(offline.listIsCached)
    }

    @Test("an action's answer replaces the case everywhere: the newest version wins")
    func actionsUpdateTheStore() async throws {
        let (store, actions, _, _) = try await Self.store()
        await store.load()
        let phone = "01a2763b-29a0-7bf1-9a38-88bca0d94772"
        await store.loadCase(phone)
        let before = try #require(store.value(phone))
        #expect(before.actions.contains(.dropOff))
        let outcome = await actions.dropOff(before, day: ReturnsDay.today(), receipt: nil)
        #expect(outcome.succeeded)
        let after = try #require(store.value(phone))
        #expect(after.status == .droppedOff)
        #expect(after.version > before.version)
        #expect(store.rows.first { $0.id == phone }?.version == after.version)
        #expect(!after.actions.contains(.dropOff))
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
