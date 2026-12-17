import AppCore
import Foundation
@testable import FeatureReturns
import Testing
import ThuisAPI

@Suite("Returns words: names, rows, money, days, the summary")
struct FeatureReturnsFormatTests {
    func format(today: String = "2026-12-17", money: String = "en_IE", dates: String = "en_GB") throws -> ReturnsFormat {
        ReturnsFormat(moneyLocale: Locale(identifier: money), dateLocale: Locale(identifier: dates), now: try #require(ReturnsDay(today)).date)
    }

    func seed(_ name: String) throws -> ReturnsCase {
        try FeatureReturnsFixtures.detail("returns_case_get.\(name)")._case
    }

    @Test("the name is the note's first line that is not blank, else the title")
    func names() throws {
        var c = try seed("seed_two_pages")
        #expect(c.notes == nil)
        #expect(ReturnsFormat.name(of: c) == "return-label-2-pages")
        #expect(!ReturnsFormat.noteIsName(c))

        c.notes = "\n  \n  Winter coat, size M  \nThe blue one"
        #expect(ReturnsFormat.name(of: c) == "Winter coat, size M")
        #expect(ReturnsFormat.noteIsName(c))

        c.notes = " \n\t\n "
        #expect(ReturnsFormat.name(of: c) == "return-label-2-pages")
        #expect(!ReturnsFormat.noteIsName(c))

        c.notes = ""
        #expect(ReturnsFormat.name(of: c) == "return-label-2-pages")

        #expect(ReturnsFormat.name(of: try seed("seed_winter_coat")) == "Winter coat, size M")
    }

    @Test("a row's second line: the title when the note is the name, then the print")
    func rowDetail() throws {
        let f = try format()
        var c = try seed("seed_two_pages")
        #expect(f.rowDetail(of: c) == "Not printed yet")

        c.printedAt = try #require(ReturnsDay("2026-12-17")).date
        #expect(f.rowDetail(of: c) == "Printed today")
        c.printedAt = try #require(ReturnsDay("2026-12-16")).date
        #expect(f.rowDetail(of: c) == "Printed yesterday")
        c.printedAt = try #require(ReturnsDay("2026-12-12")).date
        #expect(f.rowDetail(of: c) == "Printed Sat 12 Dec")

        c.notes = "Desk lamp"
        #expect(f.rowDetail(of: c) == "return-label-2-pages · Printed Sat 12 Dec")
        c.printedAt = nil
        #expect(f.rowDetail(of: c) == "return-label-2-pages · Not printed yet")
        #expect(f.rowDetail(of: try seed("seed_winter_coat")) == "Zalando · Not printed yet")
    }

    @Test("amounts as people type them (the console's parse_amount)")
    func parseAmount() throws {
        #expect(try ReturnsFormat.parseAmount("59.95") == 5995)
        #expect(try ReturnsFormat.parseAmount("59,95") == 5995)
        #expect(try ReturnsFormat.parseAmount("€ 59,9") == 5990)
        #expect(try ReturnsFormat.parseAmount("60") == 6000)
        #expect(try ReturnsFormat.parseAmount("0") == 0)
        #expect(try ReturnsFormat.parseAmount("1.234,50") == 123_450)
        #expect(try ReturnsFormat.parseAmount("1,234.50") == 123_450)
        #expect(try ReturnsFormat.parseAmount("1.234") == 123_400)
        #expect(try ReturnsFormat.parseAmount(" ") == nil)
        #expect(try ReturnsFormat.parseAmount("") == nil)
        #expect(try ReturnsFormat.parseAmount("12 EUR") == 1200)
        #expect(throws: ReturnsInputError.amountInvalid) { try ReturnsFormat.parseAmount("abc") }
        #expect(throws: ReturnsInputError.amountInvalid) { try ReturnsFormat.parseAmount("-5") }
        #expect(throws: ReturnsInputError.amountInvalid) { try ReturnsFormat.parseAmount(",") }
    }

    @Test("money is Decimal cents in the person's locale")
    func money() throws {
        #expect(try format().money(5995, currency: "EUR") == "€59.95")
        #expect(try format(money: "nl_BE").money(123_450, currency: "EUR").replacingOccurrences(of: "\u{00A0}", with: " ") == "€ 1.234,50")
        #expect(try format().money(1200, currency: "usd").contains("12.00"))
        #expect(try format().amountInput(5995) == "59.95")
        #expect(try format(money: "nl_BE").amountInput(5995) == "59,95")
    }

    @Test("days near today are words; others are short dates; the refund's day is written out")
    func days() throws {
        let f = try format()
        #expect(f.day(try #require(ReturnsDay("2026-12-17"))) == "today")
        #expect(f.day(try #require(ReturnsDay("2026-12-18"))) == "tomorrow")
        #expect(f.day(try #require(ReturnsDay("2026-12-16"))) == "yesterday")
        #expect(f.day(try #require(ReturnsDay("2026-12-12"))) == "Sat 12 Dec")
        #expect(f.day(try #require(ReturnsDay("2027-01-05"))) == "Tue 5 Jan 2027")
        #expect(f.fullDay(try #require(ReturnsDay("2026-12-12"))) == "Saturday 12 December")
        #expect(f.fullDay(try #require(ReturnsDay("2026-12-17"))) == "Thursday 17 December")
        #expect(f.fullDay(try #require(ReturnsDay("2025-12-12"))) == "Friday 12 December 2025")
        #expect(try format(dates: "nl_BE").fullDay(try #require(ReturnsDay("2026-12-12"))) == "zaterdag 12 december")
        #expect(ReturnsDay("bad") == nil)
    }

    @Test("the summary: nothing waiting; all with an amount; none with an amount; mixed")
    func summaryWords() throws {
        let f = try format()
        func words(_ cents: [Int64], waiting: Int64, without: Int64) -> ReturnsSummaryWords {
            f.summary(ReturnsSummary(casesWithoutAmount: without, totals: cents.map { .init(currency: "EUR", waitingCents: $0) }, waitingCases: waiting))
        }

        let nothing = words([], waiting: 0, without: 0)
        #expect(nothing.isEmpty)
        #expect(nothing.amount == nil)
        #expect(nothing.from == nil)
        #expect(nothing.headline == "Nothing is waiting.")

        let all = words([8450], waiting: 3, without: 0)
        #expect(!all.isEmpty)
        #expect(all.amount == "€84.50")
        #expect(all.from == "from 3 returns")
        #expect(all.headline == "€84.50 waiting in 3 returns")

        let one = words([8995], waiting: 1, without: 0)
        #expect(one.from == "from 1 return")
        #expect(one.headline == "€89.95 waiting in 1 return")

        let none = words([], waiting: 2, without: 2)
        #expect(none.amount == "Amount not known")
        #expect(none.from == "2 returns have no amount yet")
        #expect(none.headline == "2 returns waiting for a refund")
        #expect(words([], waiting: 1, without: 1).from == "1 return has no amount yet")
        #expect(words([], waiting: 1, without: 1).headline == "1 return waiting for a refund")

        let mixed = words([16895], waiting: 4, without: 2)
        #expect(mixed.amount == "€168.95")
        #expect(mixed.from == "from 2 returns · 2 more have no amount yet")
        #expect(mixed.headline == "€168.95 waiting in 2 returns")
        #expect(words([1999], waiting: 2, without: 1).from == "from 1 return · 1 more has no amount yet")

        let currencies = f.summary(ReturnsSummary(casesWithoutAmount: 0, totals: [.init(currency: "EUR", waitingCents: 1200), .init(currency: "USD", waitingCents: 500)], waitingCases: 2))
        #expect(currencies.amount?.contains(" + ") == true)
    }

    @Test("a print's state in words")
    func printStates() throws {
        let f = try format()
        #expect(f.printState(.printed) == "Printed")
        #expect(f.printState(.expired) == "Didn’t print: the printer was off.")
    }
}
