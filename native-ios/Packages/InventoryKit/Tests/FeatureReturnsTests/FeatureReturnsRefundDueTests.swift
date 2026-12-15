import Foundation
@testable import FeatureReturns
import Testing

/// The case screen's refund line: "is due" today and later, "was due" once the day has passed
/// (an overdue refund never reads "The refund is due yesterday").
@Suite("Returns: the refund-due line follows the day")
struct FeatureReturnsRefundDueTests {
    private func format() throws -> ReturnsFormat {
        ReturnsFormat(moneyLocale: Locale(identifier: "en_IE"), dateLocale: Locale(identifier: "en_GB"), now: try #require(ReturnsDay("2026-12-14")).date)
    }

    @Test("today and later: is due")
    func due() throws {
        let format = try format()
        #expect(try format.refundDueLine(#require(ReturnsDay("2026-12-14")), days: 14).hasPrefix("The refund is due today ("))
        #expect(try format.refundDueLine(#require(ReturnsDay("2026-12-15")), days: 14).hasPrefix("The refund is due tomorrow ("))
        #expect(try format.refundDueLine(#require(ReturnsDay("2026-12-19")), days: 14).hasPrefix("The refund is due Sat 19 Dec ("))
    }

    @Test("past: was due")
    func late() throws {
        let format = try format()
        #expect(try format.refundDueLine(#require(ReturnsDay("2026-12-13")), days: 14).hasPrefix("The refund was due yesterday ("))
        #expect(try format.refundDueLine(#require(ReturnsDay("2026-12-01")), days: 30).hasPrefix("The refund was due Tue 1 Dec (30 days"))
    }
}
