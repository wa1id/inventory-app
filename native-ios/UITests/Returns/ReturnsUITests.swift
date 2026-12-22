import XCTest

/// Returns driven like a person (docs/thuis/returns.md, "Tests") against the demo answers: Print,
/// the refund marked as received and undone, and a return deleted from Home's way in and brought
/// back with Undo.
@MainActor
final class ReturnsUITests: XCTestCase {
    private var app: XCUIApplication!
    private let zalando = "01a2763b-2734-7ec4-aa2e-546e8e4d48ec"
    private let headphones = "01a2763b-292b-7b78-917b-a95b5953f2e5"
    private let phoneCase = "01a2763b-29a0-7bf1-9a38-88bca0d94772"

    override func setUp() async throws {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    override func tearDown() async throws {
        app.terminate()
        app = nil
    }

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    private func text(containing words: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", words)).firstMatch
    }

    private func attachScreenshot(_ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Scrolls the screen's list until `target` is on screen, clear of the tab bar floating over
    /// its bottom, a part of a screen at a time (a full swipe flings a short phone's rows past).
    private func scrollTo(_ target: XCUIElement, in list: XCUIElement) {
        app.scrollIntoSight(target, in: list, clearOf: [app.tabBars.firstMatch])
    }

    func testDemoPrint() throws {
        app.launchArguments = ["-demo", "YES", "-thuisTab", "returns", "-returnsCase", zalando, "-AppleLanguages", "(en)"]
        app.launch()
        let print = element("returns-print")
        XCTAssertTrue(print.waitForExistence(timeout: 30), "a return with a label offers Print")
        print.tap()
        let message = element("returns-print-message")
        let again = element("returns-print-again-confirm")
        XCTAssertTrue(message.waitForExistence(timeout: 20) || again.waitForExistence(timeout: 5), "Print answered nothing")
        if again.exists { again.tap() }
        XCTAssertTrue(message.waitForExistence(timeout: 20))
        attachScreenshot("printed")
    }

    /// The printer's computer is off: said before Print, asked at the tap; Cancel sends nothing,
    /// "Print anyway" sends, and the recent print's question ("Send it again?") still follows.
    func testDemoPrintWhenThePrinterIsOff() throws {
        app.launchArguments = ["-demo", "YES", "-thuisTab", "returns", "-returnsCase", zalando, "-demoPrinter", "computer_off", "-demoPrintedRecently", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        let print = element("returns-print")
        XCTAssertTrue(print.waitForExistence(timeout: 30), "a return with a label offers Print")
        XCTAssertTrue(element("returns-printer-state").waitForExistence(timeout: 20), "the printer's state shows before Print")

        print.tap()
        let question = app.alerts["Print anyway?"]
        XCTAssertTrue(question.waitForExistence(timeout: 20), "Print asks while the printer is off")
        attachScreenshot("printer-off")
        question.buttons["Cancel"].tap()
        XCTAssertTrue(question.waitForNonExistence(timeout: 10))
        XCTAssertFalse(element("returns-print-message").exists, "Cancel sends nothing")

        print.tap()
        XCTAssertTrue(question.waitForExistence(timeout: 20))
        // By identifier: an alert lists such a button twice, one inside the other.
        element("returns-print-anyway").tap()
        let again = app.alerts["Send it again?"]
        XCTAssertTrue(again.waitForExistence(timeout: 20), "the recent print is still asked about")
        element("returns-print-again-confirm").tap()
        XCTAssertTrue(element("returns-print-message").waitForExistence(timeout: 20))
        attachScreenshot("printed-anyway")
    }

    /// The same questions at the end of an import, which shows both in one alert.
    func testDemoImportPrintWhenThePrinterIsOff() throws {
        app.launchArguments = ["-demo", "YES", "-thuisTab", "returns", "-returnsShow", "import", "-demoPrinter", "printer_off", "-demoPrintedRecently", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        let next = element("label-next")
        let space = element("label-space-1a2b3c4d-0000-4000-8000-000000000002")
        if space.waitForExistence(timeout: 30) { space.tap() }
        XCTAssertTrue(next.waitForExistence(timeout: 60), "the editor did not open")
        XCTAssertTrue(element("label-editor-frame").waitForExistence(timeout: 30))
        next.tap()

        let print = element("label-print")
        XCTAssertTrue(print.waitForExistence(timeout: 60), "no Print after Next")
        XCTAssertTrue(element("label-print-status").waitForExistence(timeout: 20), "the printer's state shows before Print")
        print.tap()
        let question = app.alerts["Print anyway?"]
        XCTAssertTrue(question.waitForExistence(timeout: 20), "Print asks while the printer is off")
        attachScreenshot("import-printer-off")
        question.buttons["Cancel"].tap()
        XCTAssertTrue(question.waitForNonExistence(timeout: 10))
        XCTAssertFalse(element("label-print-sent").exists, "Cancel sends nothing")

        print.tap()
        XCTAssertTrue(question.waitForExistence(timeout: 20))
        element("label-print-anyway").tap()
        XCTAssertTrue(app.alerts["Send it again?"].waitForExistence(timeout: 20), "the recent print is still asked about")
        element("label-print-again").tap()
        XCTAssertTrue(element("label-print-sent").waitForExistence(timeout: 20))
        attachScreenshot("import-printed-anyway")
    }

    func testDemoRefundReceivedAndUndo() throws {
        app.launchArguments = ["-demo", "YES", "-thuisTab", "returns", "-returnsCase", headphones, "-AppleLanguages", "(en)"]
        app.launch()
        let list = element("screen-returns-case")
        XCTAssertTrue(list.waitForExistence(timeout: 30))
        let mark = element("returns-refund-mark")
        _ = mark.waitForExistence(timeout: 20)
        scrollTo(mark, in: list)
        XCTAssertTrue(mark.exists, "a waiting return offers “Mark refund as received”")
        mark.tap()

        XCTAssertTrue(text(containing: "The refund is marked as received.").waitForExistence(timeout: 20), "no words after the mark")
        let received = element("returns-refund-received")
        scrollTo(received, in: list)
        XCTAssertTrue(received.waitForExistence(timeout: 10), "the day the refund came is shown")
        XCTAssertTrue(received.label.hasPrefix("Refund received on "), received.label)
        attachScreenshot("refund received")

        let undo = element("returns-refund-undo")
        scrollTo(undo, in: list)
        XCTAssertTrue(undo.exists)
        undo.tap()
        XCTAssertTrue(text(containing: "The refund is waiting again.").waitForExistence(timeout: 20), "no words after Undo")
        scrollTo(mark, in: list)
        XCTAssertTrue(mark.waitForExistence(timeout: 10), "the mark is offered again")
        XCTAssertFalse(element("returns-refund-received").exists)
    }

    func testDemoHomeCardThenDeleteAndUndo() throws {
        app.launchArguments = ["-demo", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        let home = element("thuis-home")
        XCTAssertTrue(home.waitForExistence(timeout: 30))
        // Home's cards sit in a lazy list: the returns card can start below the fold.
        let card = element("returns-home-card")
        for _ in 0..<3 where !card.waitForExistence(timeout: 5) { home.swipeUp() }
        XCTAssertTrue(card.exists, "Home shows the returns card")
        XCTAssertTrue(card.label.contains("waiting in 3 returns"), card.label)
        card.tap()

        let screen = element("screen-returns")
        XCTAssertTrue(screen.waitForExistence(timeout: 20), "the card opens the Returns tab")
        XCTAssertTrue(element("returns-summary").waitForExistence(timeout: 20), "the money waiting is on top")
        let row = element("returns-row-\(phoneCase)")
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        attachScreenshot("list")
        row.tap()

        XCTAssertTrue(element("screen-returns-case").waitForExistence(timeout: 20))
        let more = element("returns-case-more")
        XCTAssertTrue(more.waitForExistence(timeout: 10), "someone who may edit gets More")
        more.tap()
        let delete = element("returns-delete")
        XCTAssertTrue(delete.waitForExistence(timeout: 10))
        delete.tap()
        let confirm = element("returns-case-delete-confirm")
        if confirm.waitForExistence(timeout: 5) {
            confirm.tap()
        } else {
            app.sheets.buttons["Delete return"].firstMatch.tap()
        }

        let banner = element("returns-deleted")
        XCTAssertTrue(banner.waitForExistence(timeout: 20), "the list offers Undo")
        XCTAssertFalse(element("returns-row-\(phoneCase)").exists, "the deleted return left the list")
        attachScreenshot("deleted")
        element("returns-undo").tap()
        XCTAssertTrue(element("screen-returns-case").waitForExistence(timeout: 20), "Undo brings the return back and opens it")
    }
}
