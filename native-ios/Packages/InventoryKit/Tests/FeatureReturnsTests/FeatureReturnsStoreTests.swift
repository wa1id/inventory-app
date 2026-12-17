import AppCore
import Foundation
@testable import FeatureReturns
import GRDB
import Testing
import ThuisAPI

@MainActor
@Suite("Returns store: lists, paging, summary, cases")
struct FeatureReturnsStoreTests {
    let winterCoat = FeatureReturnsFixtures.winterCoat
    let twoPages = FeatureReturnsFixtures.twoPages
    let runningShoes = FeatureReturnsFixtures.runningShoes

    @Test("Waiting first, paged by id with next_after; All on demand; newest first as the server sends them")
    func waitingAndAll() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_list", with: try .fixture("returns_case_list.waiting_page1"), try .fixture("returns_case_list.waiting_page2"), try .fixture("returns_case_list.all"))
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)
        #expect(store.filter == .waiting)

        await store.load()
        #expect(store.rows.map(\.id) == [twoPages])
        #expect(store.nextAfter == twoPages)
        let first = try #require(transport.sent("returns_case_list").first)
        #expect(first.query.contains("filter=waiting"))
        #expect(!first.query.contains("sort="))
        #expect(!first.query.contains("status="))
        #expect(!first.query.contains("after="))

        await store.loadMore()
        #expect(store.rows.map(\.id) == [twoPages, winterCoat])
        #expect(store.nextAfter == nil)
        let second = try #require(transport.sent("returns_case_list").last)
        #expect(second.query.contains("after=\(twoPages)"))
        #expect(second.query.contains("filter=waiting"))

        await store.show(filter: .all)
        #expect(store.filter == .all)
        #expect(store.rows.map(\.id) == [runningShoes, twoPages, winterCoat])
        #expect(store.rows.first?.refundReceivedOn == "2026-12-18")
        let all = try #require(transport.sent("returns_case_list").last)
        #expect(all.query.contains("filter=all"))
        #expect(!all.query.contains("after="))
    }

    @Test("returns.list_restart loads the first page again")
    func listRestart() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer(
            "returns_case_list",
            with: try .fixture("returns_case_list.waiting_page1"),
            try .fixture("returns_case_list.list_restart", status: .unprocessableContent),
            try .fixture("returns_case_list.waiting_page1")
        )
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)

        await store.load()
        await store.loadMore()
        let lists = transport.sent("returns_case_list")
        #expect(lists.count == 3)
        #expect(lists[1].query.contains("after=\(twoPages)"))
        #expect(!lists[2].query.contains("after="))
        #expect(store.rows.map(\.id) == [twoPages])
        #expect(store.loadMoreFailure == nil)
    }

    @Test("an event or an action refreshes every page shown, not only the first")
    func refreshKeepsThePagesShown() async throws {
        let cache = try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let transport = FeatureReturnsReplayTransport()
        let page1 = try FeatureReturnsAnswer.fixture("returns_case_list.waiting_page1")
        let page2 = try FeatureReturnsAnswer.fixture("returns_case_list.waiting_page2")
        transport.answer("returns_case_list", with: page1, page2, page1, page2)
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport, cache: cache)
        await store.load()
        await store.loadMore()
        let shown = [twoPages, winterCoat]
        #expect(store.rows.map(\.id) == shown)

        // Someone else changed a return (or this phone did): the list follows, row 2 stays.
        store.changed()
        await store.settle()
        let lists = transport.sent("returns_case_list")
        #expect(lists.count == 4)
        #expect(!lists[2].query.contains("after="))
        #expect(lists[3].query.contains("after=\(twoPages)"))
        #expect(store.rows.map(\.id) == shown)
        #expect(store.nextAfter == nil)
        #expect(store.loadMoreFailure == nil)

        // The phone's copy still holds every page shown.
        let offline = FeatureReturnsReplayTransport()
        offline.answer("returns_case_list", with: .offline)
        offline.answer("returns_summary_get", with: .offline)
        let (later, _, _) = try FeatureReturnsFixtures.store(offline, cache: cache)
        await later.load()
        #expect(later.rows.map(\.id) == shown)
    }

    @Test("a later page that fails on refresh keeps the fresh first page and offers to load on")
    func refreshWithALaterPageFailing() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer(
            "returns_case_list",
            with: try .fixture("returns_case_list.waiting_page1"),
            try .fixture("returns_case_list.waiting_page2"),
            try .fixture("returns_case_list.waiting_page1"),
            .offline
        )
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)
        await store.load()
        await store.loadMore()
        await store.refresh()
        #expect(store.rows.map(\.id) == [twoPages])
        #expect(store.listState == .loaded)
        #expect(store.nextAfter != nil)
        #expect(store.loadMoreFailure == .offline)
    }

    @Test("a case seen twice keeps its newest copy, at the newer page's place")
    func newestCopyWins() throws {
        let all = try FeatureReturnsFixtures.decode(Components.Schemas.ReturnsCasePage.self, "returns_case_list.all").items
        let page1 = Array(all.prefix(2))
        let page2 = Array(all.dropFirst(2))
        var newer = page1[0]
        newer.version += 1
        newer.notes = "Running shoes (changed)"
        var older = page1[1]
        older.version -= 1
        older.notes = "stale"

        let merged = ReturnsStore.merge(page1, page2 + [newer, older])
        #expect(merged.map(\.id) == [page1[1].id] + page2.map(\.id) + [newer.id])
        #expect(merged.last?.notes == "Running shoes (changed)")
        #expect(merged.first?.notes == nil)
    }

    @Test("an older copy from a list never replaces a newer one an action brought")
    func olderListCopyIgnored() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_list", with: try .fixture("returns_case_list.waiting_page1"))
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)
        var detail = try FeatureReturnsFixtures.detail("returns_case_get.seed_two_pages")
        detail._case.version = 99
        detail._case.notes = "Newest"
        store.apply(detail)
        #expect(store.value(twoPages)?.version == 99)
        await store.load()
        #expect(store.rows.count == 1)
        #expect(store.value(twoPages)?.version == 99)
        #expect(store.value(twoPages)?.notes == "Newest")
    }

    @Test("the summary decodes and reads as the console's money card")
    func summaryWords() async throws {
        let summary = try FeatureReturnsFixtures.decode(ReturnsSummary.self, "returns_summary_get.ok")
        #expect(summary.totals.first?.currency == "EUR")
        #expect(summary.totals.first?.waitingCents == 11494)
        #expect(summary.waitingCases == 2)
        let format = ReturnsFormat(moneyLocale: Locale(identifier: "en_IE"), dateLocale: Locale(identifier: "en_GB"), now: try #require(ReturnsDay("2026-12-17")).date)
        let words = format.summary(summary)
        #expect(words.amount == "€114.94")
        #expect(words.from == "from 2 returns")
        #expect(words.headline == "€114.94 waiting in 2 returns")
    }

    @Test("the list and the summary come from the cache first, marked as the phone's copy")
    func cacheFirst() async throws {
        let cache = try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let online = FeatureReturnsReplayTransport()
        online.answer("returns_case_list", with: try .fixture("returns_case_list.waiting_page1"))
        online.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        let (first, _, _) = try FeatureReturnsFixtures.store(online, cache: cache)
        await first.load()
        #expect(!first.listIsCached)

        let offline = FeatureReturnsReplayTransport()
        offline.answer("returns_case_list", with: .offline)
        offline.answer("returns_summary_get", with: .offline)
        let (second, _, _) = try FeatureReturnsFixtures.store(offline, cache: cache)
        await second.load()
        #expect(second.rows.map(\.id) == [twoPages])
        #expect(second.summary?.waitingCases == 2)
        #expect(second.listIsCached)
        #expect(second.listUpdatedAt != nil)
        #expect(second.listState == .failed(.offline))
    }

    @Test("an opened case loads with its label, nothing else, and is kept for offline")
    func caseDetail() async throws {
        let cache = try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_get", with: try .fixture("returns_case_get.seed_winter_coat"))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport, cache: cache)
        await store.loadCase(winterCoat)
        await store.flush()
        let view = try #require(store.details[winterCoat])
        #expect(view.value.notes == "Winter coat, size M")
        // Placed in the console's editor and remembered: a position is saved for its layout, and
        // the frame is the person's (not placed by that position).
        #expect(view.label?.hasSavedPosition == true)
        #expect(view.label?.atSavedPosition == false)
        #expect(transport.sent.map(\.operationID) == ["returns_case_get"])

        let offline = FeatureReturnsReplayTransport()
        offline.answer("returns_case_get", with: .offline)
        let (later, _, _) = try FeatureReturnsFixtures.store(offline, cache: cache)
        await later.loadCase(winterCoat)
        #expect(later.details[winterCoat]?.label?.id == view.label?.id)
        #expect(later.details[winterCoat]?.value.expectedAmountCents == 8995)
        #expect(later.detailStates[winterCoat] == .failed(.offline))
    }

    @Test("a case the server no longer has is forgotten")
    func gone() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_get", with: try .fixture("returns_case_get.deleted", status: .notFound))
        let (store, _, _) = try FeatureReturnsFixtures.store(transport)
        store.apply(try FeatureReturnsFixtures.detail("returns_case_update.empty"))
        let id = FeatureReturnsFixtures.ownCase
        #expect(store.value(id) != nil)
        await store.loadCase(id)
        #expect(store.gone.contains(id))
        #expect(store.value(id) == nil)
    }

    @Test("an event refreshes the list, the summary and the case on screen, once")
    func eventRefresh() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_list", with: try .fixture("returns_case_list.waiting_page1"))
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.ok"))
        transport.answer("returns_case_get", with: try .fixture("returns_case_get.seed_winter_coat"))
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
        await store.loadCase(winterCoat)
        store.caseScreen(winterCoat, visible: true)
        let before = (transport.sent("returns_case_list").count, transport.sent("returns_case_get").count)

        let event = ThuisEvent(id: "1", type: "returns.case.updated", at: Date(), spaceID: FeatureReturnsFixtures.house, entity: "returns.case", entityID: winterCoat)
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

    @Test("cache migration returns.3: an older build's rows go, and so does timeline_json")
    func cacheMigration() throws {
        let queue = try DatabaseQueue()
        var migrator = DatabaseMigrator()
        ReturnsCacheSchema.registerMigrations(in: &migrator)
        try migrator.migrate(queue, upTo: "returns.2-summary-of-one-space")
        let json = Data(#"{"id":"old","status":"printed"}"#.utf8)
        try queue.write { db in
            try db.execute(
                sql: "INSERT INTO returns_cases (id, space_id, version, case_json, label_json, timeline_json, fetched_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                arguments: ["old", FeatureReturnsFixtures.house, 3, json, nil, Data("[]".utf8), Date()]
            )
            try db.execute(sql: "INSERT INTO returns_summary (selection, summary_json, fetched_at) VALUES (?, ?, ?)", arguments: ["mine", json, Date()])
            try db.execute(sql: "INSERT INTO returns_lists (list_key, ids_json, next_after, fetched_at) VALUES (?, ?, ?, ?)", arguments: ["open|mine", Data(#"["old"]"#.utf8), "due.1.2.old", Date()])
        }
        try migrator.migrate(queue)
        try queue.read { db in
            #expect(try Int.fetchOne(db, sql: "SELECT count(*) FROM returns_cases") == 0)
            #expect(try Int.fetchOne(db, sql: "SELECT count(*) FROM returns_summary") == 0)
            #expect(try Int.fetchOne(db, sql: "SELECT count(*) FROM returns_lists") == 0)
            let columns = try db.columns(in: "returns_cases").map(\.name)
            #expect(columns == ["id", "space_id", "version", "case_json", "label_json", "fetched_at"])
        }
        #expect(try queue.read { db in try migrator.hasCompletedMigrations(db) })
    }

    @Test("list keys are the filter and the selection")
    func listKeys() {
        #expect(ReturnsCacheStore.listKey(.waiting, .mySpaces) == "waiting|mine")
        #expect(ReturnsCacheStore.listKey(.all, .space(id: "s1")) == "all|space:s1")
    }
}

/// One space chosen in the switcher: the summary is that space's own, asked with `space_id`
/// (returns.md, "One summary for one space"). Recorded for Dev Returns on the dev server at the
/// same moment: `returns_summary_get.my_spaces` (no `space_id`), `.space_house`,
/// `.space_personal` and `.space_outside_scope` (Garage, where Dev Returns is not a member).
@MainActor
@Suite("Returns summary for one space")
struct FeatureReturnsSummaryOfOneSpaceTests {
    private let format = ReturnsFormat(
        moneyLocale: Locale(identifier: "en_IE"),
        dateLocale: Locale(identifier: "en_GB"),
        now: ReturnsDay(year: 2026, month: 12, day: 14).date
    )

    @Test("My spaces asks without space_id; one space asks with its id and no scope")
    func asksWithSpaceID() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.my_spaces"), try .fixture("returns_summary_get.space_house"))
        let (store, _, account) = try FeatureReturnsFixtures.store(transport)

        await store.loadSummary()
        account.selection = .space(id: FeatureReturnsFixtures.house)
        await store.loadSummary()

        let sent = transport.sent("returns_summary_get")
        #expect(sent.count == 2)
        #expect(!sent[0].query.contains("space_id="))
        #expect(sent[1].query == "space_id=\(FeatureReturnsFixtures.house)")
        #expect(store.summary?.waitingCases == 1)
    }

    @Test("one space's figures, as the server counts them")
    func houseWords() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.space_house"))
        let (store, _, account) = try FeatureReturnsFixtures.store(transport)
        account.selection = .space(id: FeatureReturnsFixtures.house)
        await store.loadSummary()

        let words = format.summary(try #require(store.summary))
        #expect(words.headline == "€89.95 waiting in 1 return")
        #expect(words.from == "from 1 return")
    }

    @Test("the personal space's own money, never the other spaces' figures")
    func personalWords() throws {
        let mine = try FeatureReturnsFixtures.decode(ReturnsSummary.self, "returns_summary_get.my_spaces")
        let personal = try FeatureReturnsFixtures.decode(ReturnsSummary.self, "returns_summary_get.space_personal")
        #expect(mine.waitingCases == 2)
        #expect(personal.waitingCases == 1)

        let words = format.summary(personal)
        #expect(words.headline == "€24.99 waiting in 1 return")
        #expect(words.from == "from 1 return")
    }

    @Test("a space outside the scope counts nothing: nothing is waiting")
    func outsideScope() throws {
        let summary = try FeatureReturnsFixtures.decode(ReturnsSummary.self, "returns_summary_get.space_outside_scope")
        let words = format.summary(summary)
        #expect(words.isEmpty)
        #expect(words.headline == "Nothing is waiting.")
        #expect(words.amount == nil)
    }

    @Test("switching space shows nothing of the other selection; each selection's copy comes back from the phone")
    func switching() async throws {
        let cache = try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.my_spaces"), try .fixture("returns_summary_get.space_house"), .offline)
        let (store, _, account) = try FeatureReturnsFixtures.store(transport, cache: cache)

        await store.loadSummary()
        #expect(store.summary?.waitingCases == 2)
        account.selection = .space(id: FeatureReturnsFixtures.house)
        #expect(store.summary == nil)
        await store.loadSummary()
        #expect(store.summary?.waitingCases == 1)

        // Offline from here: each selection shows the copy kept for it.
        account.selection = .mySpaces
        #expect(store.summary == nil)
        await store.loadSummary()
        #expect(store.summary?.waitingCases == 2)
        account.selection = .space(id: FeatureReturnsFixtures.house)
        await store.loadSummary()
        #expect(store.summary?.waitingCases == 1)
        account.selection = .space(id: FeatureReturnsFixtures.personalSpace)
        await store.loadSummary()
        #expect(store.summary == nil)
    }

    @Test("the list screen loads one space's summary with its list")
    func listAndSummary() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_case_list", with: try .fixture("returns_case_list.waiting_page1"))
        transport.answer("returns_summary_get", with: try .fixture("returns_summary_get.space_house"))
        let (store, _, account) = try FeatureReturnsFixtures.store(transport)
        account.selection = .space(id: FeatureReturnsFixtures.house)

        await store.load()
        #expect(transport.sent("returns_summary_get").first?.query == "space_id=\(FeatureReturnsFixtures.house)")
        #expect(transport.sent("returns_case_list").first?.query.contains("space_id=\(FeatureReturnsFixtures.house)") == true)
        #expect(store.summary?.waitingCases == 1)
        #expect(store.summary?.totals.first?.waitingCents == 8995)
    }

    @Test("an older build's summary kept for one space is dropped; My spaces' and All's stay")
    func oldCopiesDropped() throws {
        let queue = try DatabaseQueue()
        var migrator = DatabaseMigrator()
        ReturnsCacheSchema.registerMigrations(in: &migrator)
        try migrator.migrate(queue, upTo: "returns.1-tables")
        let json = try FeatureReturnsFixtures.data("returns_summary_get.my_spaces")
        try queue.write { db in
            for key in ["mine", "all", "space:\(FeatureReturnsFixtures.house)"] {
                try db.execute(sql: "INSERT INTO returns_summary (selection, summary_json, fetched_at) VALUES (?, ?, ?)", arguments: [key, json, Date()])
            }
        }
        try migrator.migrate(queue, upTo: "returns.2-summary-of-one-space")
        let kept = try queue.read { db in try String.fetchAll(db, sql: "SELECT selection FROM returns_summary ORDER BY selection") }
        #expect(kept == ["all", "mine"])
    }
}
