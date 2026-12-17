import AppCore
import Foundation
@testable import FeatureReturns
import LabelEditor
import Testing
import ThuisAPI

@MainActor
@Suite("Returns feature: links, notifications, texts")
struct FeatureReturnsFeatureTests {
    func feature(_ transport: FeatureReturnsReplayTransport) throws -> ReturnsFeature {
        let (store, _, account) = try FeatureReturnsFixtures.store(transport)
        let texts = ProblemTexts.thuis(language: "en")
        let dependencies = ThuisDependencies(
            config: FeatureReturnsFixtures.config,
            client: FeatureReturnsFixtures.client(transport),
            cache: try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self]),
            problemTexts: texts,
            account: account,
            localDataDirectory: FileManager.default.temporaryDirectory
        )
        return ReturnsFeature.make(dependencies, store: store, printer: ReturnsPrinter(client: dependencies.client, texts: texts, sleep: { _ in }))
    }

    @Test("a printing notification finds its case through returns_print_find and opens it")
    func printNotification() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_print_find", with: try .fixture("returns_print_find.ok"))
        let feature = try feature(transport)
        let job = try FeatureReturnsFixtures.decode(Components.Schemas.ReturnsPrint.self, "returns_print_find.ok")
        let data = try JSONSerialization.data(withJSONObject: ["job_id": try #require(job.printJobId), "space_id": FeatureReturnsFixtures.personalSpace])
        #expect(feature.open(notification: ThuisNotificationRef(id: "n1", kind: "printing.job_printed", data: data)))
        await feature.openTask?.value
        #expect(feature.navigation.caseToOpen == job.caseId)
        let find = try #require(transport.sent("returns_print_find").first)
        #expect(find.query.contains("print_job_id=\(try #require(job.printJobId))"))
    }

    @Test("a print the server cannot find opens nothing")
    func printNotFound() async throws {
        let transport = FeatureReturnsReplayTransport()
        transport.answer("returns_print_find", with: try .fixture("returns_print_find.not_found", status: .notFound))
        let feature = try feature(transport)
        let data = try JSONSerialization.data(withJSONObject: ["job_id": "01a276fd-0000-7000-8000-000000000000"])
        #expect(feature.open(notification: ThuisNotificationRef(id: "n2", kind: "printing.job_expired", data: data)))
        await feature.openTask?.value
        #expect(feature.navigation.caseToOpen == nil)
    }

    @Test("the old reminder kinds open nothing any more; other kinds are not returns'")
    func noReminders() throws {
        let transport = FeatureReturnsReplayTransport()
        let feature = try feature(transport)
        let data = try JSONSerialization.data(withJSONObject: ["case_id": FeatureReturnsFixtures.winterCoat, "space_id": FeatureReturnsFixtures.house])
        for kind in ["returns.drop_off_due", "returns.refund_due", "returns.refund_due_yesterday", "returns.refund_overdue"] {
            #expect(!feature.open(notification: ThuisNotificationRef(id: kind, kind: kind, data: data)), "\(kind)")
            #expect(feature.navigation.caseToOpen == nil)
        }
        #expect(!feature.open(notification: ThuisNotificationRef(id: "x", kind: "system.backup_failed")))
        #expect(transport.sent.isEmpty)
    }

    @Test("thuis://returns/case/<id> opens the case; other links are not returns'")
    func links() throws {
        let feature = try feature(FeatureReturnsReplayTransport())
        #expect(feature.open(try #require(URL(string: "thuis://returns/case/\(FeatureReturnsFixtures.ownCase)"))))
        #expect(feature.navigation.caseToOpen == FeatureReturnsFixtures.ownCase)
        #expect(!feature.open(try #require(URL(string: "thuis://returns/shops"))))
        #expect(!feature.open(try #require(URL(string: "inventory://c/abc"))))
    }

    @Test("make registers returns' and the label editor's texts, once")
    func registersTexts() throws {
        let transport = FeatureReturnsReplayTransport()
        let feature = try feature(transport)
        let texts = feature.dependencies.problemTexts
        #expect(texts.claimedReasons.isSuperset(of: ReturnsReasons.all))
        #expect(texts.claimedReasons.isSuperset(of: LabelEditorReasons.all))
        ReturnsProblemTextProvider.register(in: texts)
        LabelEditorProblems.register(in: texts)
        #expect(texts.overlappingReasons.isEmpty)
    }

    @Test("every reason returns claims has its own text, in English and with its params")
    func everyReasonHasText() {
        let provider = ReturnsProblemTextProvider()
        for reason in ReturnsReasons.all {
            let problem = ThuisProblem(status: 422, code: .invalid, reason: reason, params: ["field": "title", "max": "200", "min": "1", "minutes": "2", "status": "sent", "currency": "EUR"])
            let text = provider.text(for: problem)
            #expect(text?.isEmpty == false, "\(reason)")
        }
        let notCancellable = ThuisProblem(status: 409, code: .conflict, reason: "printing.not_cancellable", params: ["status": "expired"])
        #expect(provider.text(for: notCancellable) == "This label was not printed in time and will not print.")
        let tooLong = ThuisProblem(status: 422, code: .invalid, reason: "returns.too_long", params: ["field": "notes", "max": "2000"])
        #expect(provider.text(for: tooLong) == "That’s too long: at most 2000 characters.")
    }

    @Test("the cache schema creates its tables and erases them")
    func cacheSchema() async throws {
        let cache = try ThuisCache.inMemory(schemas: [ReturnsCacheSchema.self])
        let store = ReturnsCacheStore(writer: cache.writer)
        let c = try FeatureReturnsFixtures.detail("returns_case_get.seed_winter_coat")
        await store.storeDetail(c._case, label: c.label, at: Date())
        #expect(await store.caseRow(id: c._case.id)?.label?.id == c.label?.id)
        var older = c._case
        older.version -= 1
        older.title = "older"
        await store.storeCases([older], at: Date())
        #expect(await store.caseRow(id: c._case.id)?.value.title == "Zalando")
        try await cache.eraseAll()
        #expect(await store.caseRow(id: c._case.id) == nil)
    }
}
