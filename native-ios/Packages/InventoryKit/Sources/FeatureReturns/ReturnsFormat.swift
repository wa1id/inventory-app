import Foundation
import InventoryStrings
import ThuisAPI

/// A calendar day as the server sends it (`YYYY-MM-DD`, `format: date`): the household's day in
/// Brussels, never a moment in time.
public struct ReturnsDay: Sendable, Hashable, Comparable, CustomStringConvertible {
    public let year: Int
    public let month: Int
    public let day: Int

    public init(year: Int, month: Int, day: Int) {
        self.year = year
        self.month = month
        self.day = day
    }

    /// Parses `2026-12-15`; nil for anything else.
    public init?(_ text: String?) {
        guard let text else { return nil }
        let parts = text.split(separator: "-")
        guard parts.count == 3, let y = Int(parts[0]), let m = Int(parts[1]), let d = Int(parts[2]),
              (1...12).contains(m), (1...31).contains(d) else { return nil }
        self.init(year: y, month: m, day: d)
    }

    /// The household's time zone: the server counts days in Brussels.
    public static let timeZone = TimeZone(identifier: "Europe/Brussels") ?? .current

    static let calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = ReturnsDay.timeZone
        return calendar
    }()

    /// The day `date` falls on in Brussels.
    public init(_ date: Date) {
        let parts = Self.calendar.dateComponents([.year, .month, .day], from: date)
        self.init(year: parts.year ?? 1970, month: parts.month ?? 1, day: parts.day ?? 1)
    }

    public static func today(_ now: Date = Date()) -> ReturnsDay { ReturnsDay(now) }

    /// Noon of the day in Brussels (safe from daylight-saving edges), for pickers and formatting.
    public var date: Date {
        Self.calendar.date(from: DateComponents(year: year, month: month, day: day, hour: 12)) ?? Date(timeIntervalSince1970: 0)
    }

    /// `2026-12-15`, as the server takes it.
    public var description: String {
        String(format: "%04d-%02d-%02d", year, month, day)
    }

    public func adding(days: Int) -> ReturnsDay {
        ReturnsDay(Self.calendar.date(byAdding: .day, value: days, to: date) ?? date)
    }

    /// Whole days from `self` to `other` (positive when `other` is later).
    public func days(to other: ReturnsDay) -> Int {
        Self.calendar.dateComponents([.day], from: date, to: other.date).day ?? 0
    }

    public static func < (lhs: ReturnsDay, rhs: ReturnsDay) -> Bool {
        (lhs.year, lhs.month, lhs.day) < (rhs.year, rhs.month, rhs.day)
    }
}

/// The returns screens' words for names, days and money (the console's rules,
/// backend/modules/returns/src/console). Money is `Decimal` cents, never `Double`.
public struct ReturnsFormat: Sendable {
    /// The person's locale for money ("€84.50", "€ 84,50").
    public var moneyLocale: Locale
    /// The copy's locale for day and month names (`returns.dateLocale`).
    public var dateLocale: Locale
    /// Today in Brussels.
    public var today: ReturnsDay
    public var now: Date

    public init(moneyLocale: Locale = .current, dateLocale: Locale? = nil, now: Date = Date()) {
        self.moneyLocale = moneyLocale
        self.dateLocale = dateLocale ?? Locale(identifier: L10n.Returns.dateLocale)
        self.now = now
        self.today = ReturnsDay(now)
    }

    // MARK: Names

    /// The name of a return in the lists and on its screen (backend returns.md, "The note and the
    /// refund"): the first line of its note that is not blank, trimmed; else its `title`, the
    /// name the import gave.
    public static func name(of c: ReturnsCase) -> String {
        noteName(c.notes) ?? c.title
    }

    /// Whether the note names the return (``name(of:)``): the `title` is then shown under it.
    public static func noteIsName(_ c: ReturnsCase) -> Bool {
        noteName(c.notes) != nil
    }

    static func noteName(_ notes: String?) -> String? {
        guard let notes else { return nil }
        for line in notes.split(omittingEmptySubsequences: true, whereSeparator: \.isNewline) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if !trimmed.isEmpty { return trimmed }
        }
        return nil
    }

    /// A row's second line: the `title` when the note is the name, then "Not printed yet" or
    /// "Printed today" / "Printed Fri 12 Dec", joined by " · ".
    public func rowDetail(of c: ReturnsCase) -> String {
        var parts: [String] = []
        if Self.noteIsName(c) { parts.append(c.title) }
        if let printedAt = c.printedAt {
            parts.append(L10n.Returns.List.printedOn(day: day(of: printedAt)))
        } else {
            parts.append(L10n.Returns.List.notPrinted)
        }
        return parts.joined(separator: " · ")
    }

    // MARK: Money

    /// `cents` in `currency`: "€59.95" in the person's locale.
    public func money(_ cents: Int64, currency: String) -> String {
        let amount = Decimal(cents) / 100
        let code = currency.uppercased()
        return amount.formatted(.currency(code: code).locale(moneyLocale).precision(.fractionLength(2)))
    }

    /// Several currencies' amounts on one line ("€12.00 + $5.00"): household totals are per currency.
    public func amounts(_ totals: [(cents: Int64, currency: String)]) -> String {
        totals.map { money($0.cents, currency: $0.currency) }.joined(separator: " + ")
    }

    /// The amount as a form field shows it ("59,95" or "59.95", by the person's locale).
    public func amountInput(_ cents: Int64) -> String {
        let amount = Decimal(cents) / 100
        return amount.formatted(.number.locale(moneyLocale).precision(.fractionLength(2)).grouping(.never))
    }

    // MARK: Days

    /// "today", "tomorrow", "yesterday", else "Fri 12 Dec" (with the year when it is not this year).
    public func day(_ day: ReturnsDay) -> String {
        switch today.days(to: day) {
        case 0: return L10n.Returns.Days.today
        case 1: return L10n.Returns.Days.tomorrow
        case -1: return L10n.Returns.Days.yesterday
        default: return longDay(day)
        }
    }

    /// "Fri 12 Dec", or "Fri 12 Dec 2025" in another year; never relative.
    public func longDay(_ day: ReturnsDay) -> String {
        let style = Date.FormatStyle(date: .omitted, time: .omitted, locale: dateLocale, calendar: ReturnsDay.calendar, timeZone: ReturnsDay.timeZone)
            .weekday(.abbreviated).day().month(.abbreviated)
        let text = day.date.formatted(style)
        return day.year == today.year ? text : "\(text) \(day.year)"
    }

    /// "Friday 12 December" ("vrijdag 12 december"), or with the year in another year; never
    /// relative: the day the refund was marked as received.
    public func fullDay(_ day: ReturnsDay) -> String {
        let style = Date.FormatStyle(date: .omitted, time: .omitted, locale: dateLocale, calendar: ReturnsDay.calendar, timeZone: ReturnsDay.timeZone)
            .weekday(.wide).day().month(.wide)
        let text = day.date.formatted(style)
        return day.year == today.year ? text : "\(text) \(day.year)"
    }

    /// A moment as the day it fell on ("yesterday", "Fri 12 Dec").
    public func day(of date: Date) -> String {
        day(ReturnsDay(date))
    }

    /// How long ago, in the copy's words ("5 minutes ago").
    public func ago(_ date: Date) -> String {
        Format.ago(date, now: now)
    }

    // MARK: Prints

    public func printState(_ status: Components.Schemas.ReturnsPrintStatus) -> String {
        typealias T = L10n.Returns.Print.States
        switch status {
        case .submitting: return T.submitting
        case .queued: return T.queued
        case .sent: return T.sent
        case .printed: return T.printed
        case .failed: return T.failed
        case .expired: return T.expired
        case .cancelled: return T.cancelled
        }
    }

    // MARK: Summary

    /// The summary in words (the console's money card), from its top-level figures: the
    /// selection's, since the store asks for one space's summary when one space is chosen.
    public func summary(_ summary: ReturnsSummary) -> ReturnsSummaryWords {
        typealias T = L10n.Returns.Summary
        let waiting = Int(summary.waitingCases)
        let without = Int(summary.casesWithoutAmount)
        let withAmount = max(waiting - without, 0)
        guard waiting > 0 else {
            return ReturnsSummaryWords(amount: nil, from: nil, headline: T.nothingWaiting, isEmpty: true)
        }
        let totals = summary.totals
        let amount = totals.isEmpty
            ? L10n.Returns.List.amountUnknown
            : amounts(totals.map { ($0.waitingCents, $0.currency) })
        let from: String = switch (withAmount, without) {
        case (_, 0): T.fromReturns(count: withAmount)
        case (0, _): T.noAmountYet(count: without)
        default: T.fromReturnsAndNoAmount(count: withAmount, without: without)
        }
        let headline = totals.isEmpty ? T.waitingReturns(count: waiting) : T.waitingIn(amount: amount, count: withAmount)
        return ReturnsSummaryWords(amount: amount, from: from, headline: headline, isEmpty: false)
    }

    // MARK: Amount input

    /// An amount as typed ("59.95", "59,95", "€ 1.234,50", "60"): cents. `nil` when empty;
    /// throws when it is not an amount (the console's `parse_amount`).
    public static func parseAmount(_ raw: String) throws(ReturnsInputError) -> Int64? {
        var cleaned = String(raw.unicodeScalars.filter { !CharacterSet.whitespacesAndNewlines.contains($0) && $0 != "€" && $0 != "\u{00A0}" && $0 != "\u{202F}" })
        if cleaned.uppercased().hasSuffix("EUR") { cleaned = String(cleaned.dropLast(3)) } else if cleaned.uppercased().hasPrefix("EUR") { cleaned = String(cleaned.dropFirst(3)) }
        if cleaned.isEmpty { return nil }
        guard cleaned.allSatisfy({ $0.isASCII && ($0.isNumber || $0 == "." || $0 == ",") }) else { throw .amountInvalid }
        var whole = cleaned
        var fraction = ""
        if let index = cleaned.lastIndex(where: { $0 == "." || $0 == "," }) {
            let after = cleaned[cleaned.index(after: index)...]
            if after.count <= 2 {
                whole = String(cleaned[..<index])
                fraction = String(after)
            }
        }
        let digits = whole.filter(\.isNumber)
        if digits.isEmpty && fraction.isEmpty { throw .amountInvalid }
        guard digits.count <= 15 else { throw .amountInvalid }
        let wholeValue = digits.isEmpty ? 0 : (Int64(digits) ?? -1)
        guard wholeValue >= 0 else { throw .amountInvalid }
        let fractionValue: Int64 = switch fraction.count {
        case 0: 0
        case 1: (Int64(fraction) ?? 0) * 10
        default: Int64(fraction) ?? 0
        }
        return wholeValue * 100 + fractionValue
    }
}

/// A check on the phone before anything is sent.
public enum ReturnsInputError: Error, Sendable, Hashable {
    case amountInvalid

    public var text: String {
        switch self {
        case .amountInvalid: L10n.Returns.Input.amountInvalid
        }
    }
}

/// The money summary in words.
public struct ReturnsSummaryWords: Sendable, Hashable {
    /// The big amount ("€168.95", or "Amount not known"), nil when nothing is waiting.
    public var amount: String?
    /// "from 2 returns · 1 more has no amount yet".
    public var from: String?
    /// The Home card's line: "€84.50 waiting in 3 returns", or "Nothing is waiting."
    public var headline: String
    public var isEmpty: Bool
}
