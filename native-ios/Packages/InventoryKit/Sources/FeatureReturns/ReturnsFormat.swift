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

/// The returns screens' words for days, money, statuses and dates (the console's rules,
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

    /// The case screen's line under the money: "due" today or later, "was due" once the day has
    /// passed (the refund is late).
    public func refundDueLine(_ due: ReturnsDay, days: Int) -> String {
        today.days(to: due) < 0
            ? L10n.Returns.Detail.refundWasDueLine(day: day(due), days: days)
            : L10n.Returns.Detail.refundDueLine(day: day(due), days: days)
    }

    /// "Fri 12 Dec", or "Fri 12 Dec 2025" in another year; never relative.
    public func longDay(_ day: ReturnsDay) -> String {
        let style = Date.FormatStyle(date: .omitted, time: .omitted, locale: dateLocale, calendar: ReturnsDay.calendar, timeZone: ReturnsDay.timeZone)
            .weekday(.abbreviated).day().month(.abbreviated)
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

    // MARK: Cases

    public func status(_ status: Components.Schemas.ReturnsStatus) -> String {
        typealias T = L10n.Returns.Status
        switch status {
        case .imported: return T.imported
        case .printed: return T.printed
        case .droppedOff: return T.droppedOff
        case .partlyRefunded: return T.partlyRefunded
        case .disputed: return T.disputed
        case .refunded: return T.refunded
        case .cancelled: return T.cancelled
        }
    }

    /// The next date of a case in words and how urgent it is (the console's `due_words`).
    public func due(_ c: ReturnsCase) -> ReturnsDueWords? {
        typealias T = L10n.Returns.Due
        if c.overdue {
            return ReturnsDueWords(text: T.daysLate(count: Int(c.daysOverdue ?? 1)), tone: .late)
        }
        if c.needsDropOff {
            guard let by = ReturnsDay(c.dropOffBy) else { return nil }
            if by < today { return ReturnsDueWords(text: T.dropOffPassed(day: day(by)), tone: .warning) }
            return ReturnsDueWords(text: T.dropOffBy(day: day(by)), tone: today.days(to: by) <= 2 ? .warning : .neutral)
        }
        switch c.status {
        case .imported, .printed:
            return nil
        case .droppedOff, .partlyRefunded, .disputed:
            guard let dueOn = ReturnsDay(c.refundDueOn) else { return nil }
            return ReturnsDueWords(text: T.refundDue(day: day(dueOn)), tone: .neutral)
        case .refunded:
            guard let on = ReturnsDay(c.refundedOn) else { return nil }
            return ReturnsDueWords(text: T.refunded(day: day(on)), tone: .good)
        case .cancelled:
            guard let at = c.cancelledAt else { return nil }
            return ReturnsDueWords(text: T.cancelled(day: day(of: at)), tone: .neutral)
        }
    }

    /// The amount a row shows: what is still waiting while money is due, else what was expected.
    public func rowAmount(_ c: ReturnsCase) -> String? {
        if let waiting = c.waitingAmountCents, waiting > 0 { return money(waiting, currency: c.currency) }
        if let expected = c.expectedAmountCents { return money(expected, currency: c.currency) }
        return nil
    }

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

    public func carrier(_ carrier: Components.Schemas.ReturnsCarrier?) -> String {
        typealias T = L10n.Returns.Carriers
        switch carrier {
        case nil: return T.none
        case .bpost: return T.bpost
        case .postnl: return T.postnl
        case .dhl: return T.dhl
        case .dpd: return T.dpd
        case .gls: return T.gls
        case .ups: return T.ups
        case .fedex: return T.fedex
        case .other: return T.other
        }
    }

    /// The carrier's tracking page for a number (the console's links), nil for others.
    public static func trackingURL(carrier: Components.Schemas.ReturnsCarrier?, number: String?) -> URL? {
        guard let number = number?.trimmingCharacters(in: .whitespacesAndNewlines), !number.isEmpty,
              let encoded = number.addingPercentEncoding(withAllowedCharacters: .alphanumerics) else { return nil }
        let template: String? = switch carrier {
        case .bpost: "https://track.bpost.cloud/btr/web/#/search?itemCode=\(encoded)&lang=en"
        case .postnl: "https://postnl.nl/tracktrace/?B=\(encoded)&D=BE&T=C"
        case .dhl: "https://www.dhl.com/be-en/home/tracking.html?tracking-id=\(encoded)"
        case .dpd: "https://tracking.dpd.de/status/en_BE/parcel/\(encoded)"
        case .gls: "https://gls-group.com/BE/en/parcel-tracking?match=\(encoded)"
        case .ups: "https://www.ups.com/track?tracknum=\(encoded)"
        case .fedex: "https://www.fedex.com/fedextrack/?trknbr=\(encoded)"
        case .other, nil: nil
        }
        return template.flatMap(URL.init(string:))
    }

    // MARK: Timeline

    /// What happened, in words ("Dropped off the parcel (yesterday)").
    public func timeline(_ entry: ReturnsTimelineEntry) -> String {
        typealias T = L10n.Returns.Timeline
        switch entry.kind {
        case .imported: return T.imported
        case .created: return T.created
        case .labelAdded: return T.labelAdded
        case .cropChanged: return T.cropChanged
        case .printRequested: return T.printRequested
        case .printed: return T.printed
        case .printFailed: return T.printFailed
        case .droppedOff:
            if let on = ReturnsDay(entry.date) { return T.droppedOff(day: day(on)) }
            return L10n.Returns.Status.droppedOff
        case .refunded, .partlyRefunded:
            let amount = entry.amountCents.map { money($0, currency: entry.currency ?? "EUR") }
            guard let amount else { return entry.kind == .refunded ? L10n.Returns.Status.refunded : L10n.Returns.Status.partlyRefunded }
            return entry.kind == .refunded ? T.refunded(amount: amount) : T.partlyRefunded(amount: amount)
        case .disputed: return T.disputed
        case .cancelled: return T.cancelled
        case .reopened: return T.reopened
        case .edited: return T.edited
        case .reminderSent:
            switch entry.reminderKind {
            case .dropOffDue: return T.reminderDropOff
            case .refundDue: return T.reminderRefundDue
            case .refundOverdue: return T.reminderRefundLate
            case nil: return T.reminder
            }
        }
    }

    /// Who did it: a person's name, "Thuis" for the server's own steps, "Someone" for a person it
    /// no longer knows.
    public func actor(_ entry: ReturnsTimelineEntry) -> String {
        if let name = entry.actor?.displayName, !name.isEmpty { return name }
        switch entry.kind {
        case .printed, .printFailed, .reminderSent: return L10n.Returns.Timeline.system
        default: return L10n.Returns.Timeline.someone
        }
    }

    // MARK: Shops

    /// A page size in words: "A4", "Letter", "4 × 6 in", else centimetres; "sideways" when wider.
    public func page(width: Double, height: Double) -> String {
        typealias T = L10n.Returns.Shops
        let short = min(width, height)
        let long = max(width, height)
        func near(_ a: Double, _ b: Double) -> Bool { abs(a - b) <= 3 }
        let known: [(Double, Double, String)] = [
            (595, 842, T.pageA4), (612, 792, T.pageLetter), (420, 595, T.pageA5), (298, 420, T.pageA6), (288, 432, T.pageLabel),
        ]
        let name = known.first { near(short, $0.0) && near(long, $0.1) }?.2
            ?? T.pageCm(width: centimetres(short), height: centimetres(long))
        return width > height ? T.sideways(page: name) : name
    }

    func centimetres(_ points: Double) -> String {
        let value = Decimal(points / 72 * 2.54)
        return value.formatted(.number.locale(dateLocale).precision(.fractionLength(1)))
    }

    /// "Used once", "Used twice", "Used 5 times", "Not used yet".
    public func used(_ count: Int32) -> String {
        typealias T = L10n.Returns.Shops
        switch count {
        case ...0: return T.notUsed
        case 1: return T.usedOnce
        case 2: return T.usedTwice
        default: return T.usedTimes(count: Int(count))
        }
    }

    // MARK: Summary

    /// The summary's lines (the console's money card), from its top-level figures: the
    /// selection's, since the store asks for one space's summary when one space is chosen.
    public func summary(_ summary: ReturnsSummary) -> ReturnsSummaryWords {
        typealias T = L10n.Returns.Summary
        let totals = summary.totals
        let open = Int(summary.openCases)
        let overdue = Int(summary.overdueCases)
        let without = Int(summary.casesWithoutAmount)
        let withAmount = max(open - without, 0)
        let waiting = totals.filter { $0.waitingCents > 0 }
        let late = totals.filter { $0.overdueCents > 0 }
        guard open > 0 else {
            return ReturnsSummaryWords(amount: nil, from: nil, late: nil, dropOff: nil, headline: T.nothingWaiting, isEmpty: true)
        }
        let amount: String = waiting.isEmpty
            ? (without > 0 ? L10n.Returns.List.amountUnknown : money(0, currency: "EUR"))
            : amounts(waiting.map { ($0.waitingCents, $0.currency) })
        let from: String = switch (withAmount, without) {
        case (_, 0): T.fromReturns(count: withAmount)
        case (0, _): T.noAmountYet(count: without)
        default: T.fromReturnsAndNoAmount(count: withAmount, without: without)
        }
        let lateLine: String? = overdue > 0 && !late.isEmpty
            ? T.lateMoney(amount: amounts(late.map { ($0.overdueCents, $0.currency) }), count: overdue)
            : nil
        var dropOff: String?
        if summary.toDropOff > 0 {
            var parts = [T.toDropOff(count: Int(summary.toDropOff))]
            if summary.dropOffSoon > 0 { parts.append(T.dropOffSoon(count: Int(summary.dropOffSoon))) }
            if let first = ReturnsDay(summary.nextDropOffBy) { parts.append(T.firstDropOff(day: day(first))) }
            dropOff = parts.joined(separator: " ")
        }
        let headline = waiting.isEmpty ? T.openReturns(count: open) : T.waitingIn(amount: amount, count: withAmount)
        return ReturnsSummaryWords(amount: amount, from: from, late: lateLine, dropOff: dropOff, headline: headline, isEmpty: false)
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

    /// A number of days 1-365; nil when empty.
    public static func parseDays(_ raw: String) throws(ReturnsInputError) -> Int32? {
        let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return nil }
        guard let days = Int32(text), (1...365).contains(days) else { throw .daysInvalid }
        return days
    }
}

/// A check on the phone before anything is sent.
public enum ReturnsInputError: Error, Sendable, Hashable {
    case amountInvalid, amountZero, daysInvalid, titleEmpty

    public var text: String {
        typealias T = L10n.Returns.Input
        switch self {
        case .amountInvalid: return T.amountInvalid
        case .amountZero: return T.amountZero
        case .daysInvalid: return T.daysInvalid
        case .titleEmpty: return T.titleEmpty
        }
    }
}

/// A case's next date and how it should look.
public struct ReturnsDueWords: Sendable, Hashable {
    public enum Tone: Sendable, Hashable { case neutral, warning, late, good }
    public var text: String
    public var tone: Tone
}

/// The money summary in words.
public struct ReturnsSummaryWords: Sendable, Hashable {
    /// The big amount ("€168.95"), nil when nothing is open.
    public var amount: String?
    /// "from 2 returns · 2 more have no amount yet".
    public var from: String?
    /// "€89.95 of it is late, on 1 return."
    public var late: String?
    /// "2 parcels to drop off. 1 of them must go within two days. The first by today."
    public var dropOff: String?
    /// The Home card's line: "€84.50 waiting in 3 returns", or "Nothing is waiting."
    public var headline: String
    public var isEmpty: Bool
}
