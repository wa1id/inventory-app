import AppCore
import Foundation
@testable import FeatureReturns
import Testing
import ThuisAPI

@MainActor
@Suite("Returns store: lists, paging, summary, cases")
struct FeatureReturnsStoreTests {
    @Test("the list loads sort=due pages with next_after, in the server's order")
    func paging() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_list", with: try .fixture("returns_case_list.due_open_page1"), try .fixture("returns_case_list.due_open_page2"))
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)

        await store.load()
        #expect(store.rows.map(\.title) == ["Winter coat", "Phone case"])
        #expect(store.nextAfter != nil)
        let first = try #require(transport.sent("returns_case_list").first)
        #expect(first.query.contains("sort=due"))
        #expect(first.query.contains("status=open"))
        #expect(!first.query.contains("after="))

        await store.loadMore()
        #expect(store.rows.map(\.title) == ["Winter coat", "Phone case", "Headphones", "Zalando"])
        #expect(store.nextAfter == nil)
        let second = try #require(transport.sent("returns_case_list").last)
        #expect(second.query.contains("after=due.1.9845.01a2763b-29a0-7bf1-9a38-88bca0d94772"))
    }

    @Test("returns.list_restart loads the first page again")
    func listRestart() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer(
            "returns_case_list",
            with: try .fixture("returns_case_list.due_open_page1"),
            try .fixture("returns_case_list.list_restart", status: .unprocessableContent),
            try .fixture("returns_case_list.due_open_page1")
        )
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)

        await store.load()
        await store.loadMore()
        let lists = transport.sent("returns_case_list")
        #expect(lists.count == 3)
        #expect(!lists[2].query.contains("after="))
        #expect(store.rows.map(\.title) == ["Winter coat", "Phone case"])
        #expect(store.loadMoreFailure == nil)
    }

    @Test("a case seen twice keeps its newest copy, at the newer page's place")
    func newestCopyWins() throws {
        let page1 = try FeatureReturnsFixtures.decode(Components.Schemas.ReturnsCasePage.self, "returns_case_list.due_open_page1").items
        let page2 = try FeatureReturnsFixtures.decode(Components.Schemas.ReturnsCasePage.self, "returns_case_list.due_open_page2").items
        var newer = page1[0]
        newer.version += 1
        newer.title = "Winter coat (changed)"
        var older = page1[1]
        older.version -= 1
        older.title = "stale"

        let merged = ReturnsStore.merge(page1, page2 + [newer, older])
        #expect(merged.map(\.id) == [page1[1].id] + page2.map(\.id) + [newer.id])
        #expect(merged.last?.title == "Winter coat (changed)")
        #expect(merged.first?.title == "Phone case")
    }

    @Test("an older copy from a list never replaces a newer one an action brought")
    func olderListCopyIgnored() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_list", with: try .fixture("returns_case_list.due_open_page1"))
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)
        var detail = try FeatureReturnsFixtures.detail("returns_case_get.seed_winter_coat")
        detail._case.version = 99
        detail._case.title = "Newest"
        store.apply(detail)
        #expect(store.value(FeatureReturnsFixtures.winterCoat)?.version == 99)
        await store.load()
        #expect(store.rows.count == 2)
        #expect(store.value(FeatureReturnsFixtures.winterCoat)?.version == 99)
        #expect(store.value(FeatureReturnsFixtures.winterCoat)?.title == "Newest")
    }

    @Test("the summary decodes and reads as the console's money card")
    func summaryWords() async throws {
        let summary = try FeatureReturnsFixtures.decode(ReturnsSummary.self, "returns_summary_get.ok")
        #expect(summary.totals.first?.currency == "EUR")
        #expect(summary.totals.first?.waitingCents == 16895)
        let format = ReturnsFormat(moneyLocale: Locale(identifier: "en_IE"), dateLocale: Locale(identifier: "en_GB"), now: try #require(ReturnsDay("2026-12-14")).date)
        let words = format.summary(summary)
        #expect(words.amount == "€168.95")
        #expect(words.from == "from 2 returns · 2 more have no amount yet")
        #expect(words.late == "€89.95 of it is late, on 1 return.")
        #expect(words.dropOff == "2 parcels to drop off. 1 of them must go within two days. The first by tomorrow.")
        #expect(words.headline == "€168.95 waiting in 2 returns")
    }

    @Test("the list and the summary come from the cache first, marked as the phone's copy")
    func cacheFirst() async throws {
        let cache = try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let online = FeatureReturnsReplayTransport()
        online.answer("returns_case_list", with: try .fixture("returns_case_list.due_open_page1"))
        online.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (first, _, _) = try FeatureReturnsFixtures.store(online, cache: cache)
        await first.load()
        #expect(!first.listIsCached)

        let offline = FeatureReturnsReplayTransport()
        offline.answer("returns_case_list", with: .offline)
        offline.answer("returns_summary_get", with: .offline)
        let (second, _, _) = try FeatureReturnsFixtures.store(offline, cache: cache)
        await second.load()
        #expect(second.rows.map(\.title) == ["Winter coat", "Phone case"])
        #expect(second.summary?.openCases == 4)
        #expect(second.listIsCached)
        #expect(second.listUpdatedAt != nil)
        #expect(second.listState == .failed(.offline))
    }

    @Test("an opened case loads with its timeline and is kept for offline")
    func caseDetail() async throws {
        let cache = try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_get", with: try .fixture("returns_case_dispute.ok"))
        transport.answer("returns_case_timeline", with: try .fixture("returns_case_timeline.own"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport, cache: cache)
        await store.loadCase(FeatureReturnsFixtures.ownCase)
        await store.flush()
        let view = try #require(store.details[FeatureReturnsFixtures.ownCase])
        #expect(view.value.status == .disputed)
        #expect(view.timeline.count == 8)

        let offline = FeatureReturnsReplayTransport()
        offline.answer("returns_case_get", with: .offline)
        offline.answer("returns_case_timeline", with: .offline)
        let (later, _, _) = try FeatureReturnsFixtures.store(offline, cache: cache)
        await later.loadCase(FeatureReturnsFixtures.ownCase)
        #expect(later.details[FeatureReturnsFixtures.ownCase]?.timeline.count == 8)
        #expect(later.detailStates[FeatureReturnsFixtures.ownCase] == .failed(.offline))
    }

    @Test("a case the server no longer has is forgotten")
    func gone() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_get", with: try .fixture("returns_case_get.deleted", status: .notFound))
        transport.answer("returns_case_timeline", with: try .fixture("returns_case_get.deleted", status: .notFound))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)
        store.apply(try FeatureReturnsFixtures.detail("returns_case_create.second"))
        let id = try FeatureReturnsFixtures.detail("returns_case_create.second")._case.id
        await store.loadCase(id)
        #expect(store.gone.contains(id))
        #expect(store.value(id) == nil)
    }

    @Test("an event refreshes the list, the summary and the case on screen, once")
    func eventRefresh() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_list", with: try .fixture("returns_case_list.due_open_page1"))
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        transport.answer("returns_case_get", with: try .fixture("returns_case_get.seed_winter_coat"))
        transport.answer("returns_case_timeline", with: try .fixture("returns_case_timeline.seed_winter_coat"))
        let (store, _, account) = try FeatureReturnsFixtures.store(transport)
        let dependencies = ThuisDependencies(
            config: FeatureReturnsFixtures.config,
            client: FeatureReturnsFixtures.client(transport),
            cache: try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self]),
            problemTexts: FeatureReturnsFixtures.texts(),
            account: account,
            localDataDirectory: FileManager.default.temporaryDirectory
        )
        let feature = ReturnsFeature.make(dependencies, store: store, printer: ReturnsPrinter(client: FeatureReturnsFixtures.client(transport), texts: dependencies.problemTexts))
        await store.load()
        await store.loadCase(FeatureReturnsFixtures.winterCoat)
        store.caseScreen(FeatureReturnsFixtures.winterCoat, visible: true)
        let before = (transport.sent("returns_case_list").count, transport.sent("returns_case_get").count)

        let event = ThuisEvent(id: "1", type: "returns.case.updated", at: Date(), spaceID: FeatureReturnsFixtures.house, entity: "returns.case", entityID: FeatureReturnsFixtures.winterCoat)
        feature.receive(.event(event))
        feature.receive(.event(event))
        feature.receive(.event(ThuisEvent(id: "2", type: "printing.job_updated", at: Date())))
        feature.receive(.event(ThuisEvent(id: "3", type: "inventory.item.updated", at: Date())))
        await store.settle()

        #expect(transport.sent("returns_case_list").count == before.0 + 1)
        #expect(transport.sent("returns_case_get").count == before.1 + 1)
    }

    @Test("with only Home's card read, an event refreshes the summary and not a list")
    func eventRefreshesHomeSummary() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)
        await store.loadSummary()
        #expect(store.summary != nil)
        #expect(transport.sent("returns_summary_get").count == 1)

        store.changed()
        await store.settle()
        #expect(transport.sent("returns_summary_get").count == 2)
        #expect(transport.sent("returns_case_list").isEmpty)
    }
}
