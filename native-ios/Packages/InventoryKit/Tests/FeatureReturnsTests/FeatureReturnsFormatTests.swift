import AppCore
import Foundation
@testable import FeatureReturns
import Testing
import ThuisAPI

@Suite("Returns words: money, days, statuses, due dates, timeline, pages")
struct FeatureReturnsFormatTests {
    func format(today: String = "2026-12-14", money: String = "en_IE") throws -> ReturnsFormat {
        ReturnsFormat(moneyLocale: Locale(identifier: money), dateLocale: Locale(identifier: "en_GB"), now: try #require(ReturnsDay(today)).date)
    }

    @Test("amounts as people type them (the console's parse_amount)")
    func parseAmount() throws {
        #expect(try ReturnsFormat.parseAmount("59.95") == 5995)
        #expect(try ReturnsFormat.parseAmount("59,95") == 5995)
        #expect(try ReturnsFormat.parseAmount("€ 59,9") == 5990)
        #expect(try ReturnsFormat.parseAmount("60") == 6000)
        #expect(try ReturnsFormat.parseAmount("1.234,50") == 123_450)
        #expect(try ReturnsFormat.parseAmount("1,234.50") == 123_450)
        #expect(try ReturnsFormat.parseAmount("1.234") == 123_400)
        #expect(try ReturnsFormat.parseAmount(" ") == nil)
        #expect(try ReturnsFormat.parseAmount("12 EUR") == 1200)
        #expect(throws: ReturnsInputError.amountInvalid) { try ReturnsFormat.parseAmount("abc") }
        #expect(throws: ReturnsInputError.amountInvalid) { try ReturnsFormat.parseAmount("-5") }
        #expect(throws: ReturnsInputError.amountInvalid) { try ReturnsFormat.parseAmount(",") }
    }

    @Test("days 1-365, empty for the usual")
    func parseDays() throws {
        #expect(try ReturnsFormat.parseDays("14") == 14)
        #expect(try ReturnsFormat.parseDays("") == nil)
        #expect(throws: ReturnsInputError.daysInvalid) { try ReturnsFormat.parseDays("0") }
        #expect(throws: ReturnsInputError.daysInvalid) { try ReturnsFormat.parseDays("366") }
        #expect(throws: ReturnsInputError.daysInvalid) { try ReturnsFormat.parseDays("x") }
    }

    @Test("money is Decimal cents in the person's locale")
    func money() throws {
        #expect(try format().money(5995, currency: "EUR") == "€59.95")
        #expect(try format(money: "nl_BE").money(123_450, currency: "EUR").replacingOccurrences(of: "\u{00A0}", with: " ") == "€ 1.234,50")
        #expect(try format().money(1200, currency: "usd").contains("12.00"))
        #expect(try format().amountInput(5995) == "59.95")
        #expect(try format(money: "nl_BE").amountInput(5995) == "59,95")
    }

    @Test("days near today are words; others are short dates, with the year when not this year")
    func days() throws {
        let f = try format()
        #expect(f.day(try #require(ReturnsDay("2026-12-14"))) == "today")
        #expect(f.day(try #require(ReturnsDay("2026-12-15"))) == "tomorrow")
        #expect(f.day(try #require(ReturnsDay("2026-12-13"))) == "yesterday")
        #expect(f.day(try #require(ReturnsDay("2026-12-18"))) == "Fri 18 Dec")
        #expect(f.day(try #require(ReturnsDay("2027-01-05"))) == "Tue 5 Jan 2027")
        #expect(ReturnsDay("2026-12-31")?.adding(days: 1).description == "2027-01-01")
        #expect(ReturnsDay("bad") == nil)
    }

    @Test("each seeded case's next date reads as the console's")
    func dueWords() throws {
        let f = try format()
        func due(_ fixture: String) throws -> ReturnsDueWords? {
            try f.due(FeatureReturnsFixtures.detail(fixture)._case)
        }
        #expect(try due("returns_case_get.seed_winter_coat")?.text == "Refund 27 days late")
        #expect(try due("returns_case_get.seed_winter_coat")?.tone == .late)
        #expect(try due("returns_case_get.seed_phone_case") == ReturnsDueWords(text: "Drop off by tomorrow", tone: .warning))
        #expect(try due("returns_case_get.seed_headphones")?.text == "Refund due Sun 3 Jan 2027")
        #expect(try due("returns_case_get.seed_running_shoes")?.tone == .good)
        #expect(try due("returns_case_get.seed_desk_lamp")?.text.hasPrefix("Cancelled") == true)
        #expect(try f.status(FeatureReturnsFixtures.detail("returns_case_get.seed_zalando")._case.status) == "Not printed yet")
    }

    @Test("the timeline in words, with who did it")
    func timeline() throws {
        let f = try format(today: "2026-12-15")
        let entries = try FeatureReturnsFixtures.decode(Components.Schemas.PageReturnsTimelineEntry.self, "returns_case_timeline.own").items
        let words = entries.map { f.timeline($0) }
        #expect(words.first == "Added the return")
        #expect(words.contains("Dropped off the parcel (today)"))
        #expect(words.contains("Received €20.00"))
        #expect(words.contains("Received €29.95: all of it"))
        #expect(words.contains("Disputed the refund"))
        #expect(words.contains("Reopened the return"))
        #expect(f.actor(entries[0]) == "Dev Returns")
    }

    @Test("page sizes as the console names them")
    func pages() throws {
        let f = try format()
        #expect(f.page(width: 595, height: 842) == "A4")
        #expect(f.page(width: 842, height: 595) == "A4, sideways")
        #expect(f.page(width: 288, height: 432) == "4 × 6 in")
        #expect(f.page(width: 300, height: 500) == "10.6 × 17.6 cm")
        #expect(f.used(0) == "Not used yet")
        #expect(f.used(2) == "Used twice")
        #expect(f.used(7) == "Used 7 times")
    }

    @Test("tracking links for the carriers the console links")
    func tracking() {
        #expect(ReturnsFormat.trackingURL(carrier: .ups, number: "1Z999AA10123456784")?.absoluteString == "https://www.ups.com/track?tracknum=1Z999AA10123456784")
        #expect(ReturnsFormat.trackingURL(carrier: .other, number: "X") == nil)
        #expect(ReturnsFormat.trackingURL(carrier: .dhl, number: " ") == nil)
    }
}
