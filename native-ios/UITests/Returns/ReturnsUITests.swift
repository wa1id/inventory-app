import XCTest

/// Returns driven like a person (docs/thuis/returns.md, "Tests"): the list, Print, "Dropped off",
/// and a label imported, printed and dropped off. Against the demo answers, and against the
/// shared dev server when `THUIS_DEV_TOKEN` is set (`mac.sh uitest` forwards it): there the print
/// lands as ZPL in ~/thuis-dev/prints/ and the new return stays in the person's own space.
@MainActor
final class ReturnsUITests: XCTestCase {
    private var app: XCUIApplication!
    private let zalando = "01a2763b-2734-7ec4-aa2e-546e8e4d48ec"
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

    private func attachScreenshot(_ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Scrolls the screen's list until `target` is on screen.
    private func scrollTo(_ target: XCUIElement, in list: XCUIElement, tries: Int = 8) {
        var left = tries
        while !(target.exists && target.isHittable) && left > 0 {
            if target.exists, !target.isHittable, target.frame.minY < list.frame.midY {
                list.swipeDown()
                left -= 1
                continue
            }
            list.swipeUp()
            left -= 1
        }
    }

    func testDemoListOpensACase() throws {
        app.launchArguments = ["-demo", "YES", "-thuisTab", "returns", "-AppleLanguages", "(en)"]
        app.launch()
        XCTAssertTrue(element("screen-returns").waitForExistence(timeout: 30))
        XCTAssertTrue(element("returns-summary").waitForExistence(timeout: 20), "the money summary is on top")
        let row = element("returns-row-\(phoneCase)")
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        attachScreenshot("list")
        row.tap()
        XCTAssertTrue(element("screen-returns-case").waitForExistence(timeout: 20))
        XCTAssertTrue(element("returns-action-drop-off").waitForExistence(timeout: 10), "the case's actions are its buttons")
    }

    func testDemoAccountOpensShops() throws {
        app.launchArguments = ["-demo", "YES", "-AppleLanguages", "(en)"]
        app.launch()
        let home = element("thuis-home")
        XCTAssertTrue(home.waitForExistence(timeout: 30))
        // Home's cards sit in a lazy list: the returns card can start below the fold.
        let card = element("returns-home-card")
        for _ in 0..<3 where !card.waitForExistence(timeout: 5) { home.swipeUp() }
        XCTAssertTrue(card.exists, "Home shows the returns card")
        app.buttons.matching(identifier: "account-button").firstMatch.tap()
        let account = element("account")
        XCTAssertTrue(account.waitForExistence(timeout: 10))
        let shops = element("account-returns-shops")
        for _ in 0..<5 where !(shops.exists && shops.isHittable) { account.swipeUp() }
        XCTAssertTrue(shops.waitForExistence(timeout: 5), "Account lists returns' Shops")
        shops.tap()
        XCTAssertTrue(element("screen-returns-shops").waitForExistence(timeout: 20))
        attachScreenshot("shops from Account")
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

    func testDemoMarkDroppedOff() throws {
        app.launchArguments = ["-demo", "YES", "-thuisTab", "returns", "-returnsCase", phoneCase, "-AppleLanguages", "(en)"]
        app.launch()
        try markDroppedOff()
    }

    /// The whole journey on the dev server: a label imported (as if dropped on the list), placed,
    /// printed, then the new return dropped off.
    func testDevServerImportPrintAndDropOff() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let token = environment["THUIS_DEV_TOKEN"], !token.isEmpty else {
            throw XCTSkip("THUIS_DEV_TOKEN is not set (docs/thuis/dev-loop.md)")
        }
        let origin = environment["THUIS_DEV_ORIGIN"] ?? "http://localhost:18180"
        app.launchArguments = ["-thuisOrigin", origin, "-thuisDevSession", token, "-thuisTab", "returns", "-returnsShow", "import", "-AppleLanguages", "(en)"]
        app.launch()

        let next = element("label-next")
        let spaces = app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH 'label-space-' AND identifier != 'label-space-picker'"))
        let deadline = Date().addingTimeInterval(60)
        while !next.exists && Date() < deadline {
            if spaces.firstMatch.exists, spaces.firstMatch.isHittable { spaces.firstMatch.tap() }
            _ = next.waitForExistence(timeout: 2)
        }
        XCTAssertTrue(next.exists, "the editor did not open")
        attachScreenshot("editor")
        next.tap()
        let print = element("label-print")
        XCTAssertTrue(print.waitForExistence(timeout: 60), "no Print after Next")
        print.tap()
        // The same label imported again finds its return; printed minutes ago, the server asks.
        let sent = element("label-print-sent")
        let again = element("label-print-again")
        XCTAssertTrue(sent.waitForExistence(timeout: 30) || again.exists, "Print answered nothing")
        if again.exists {
            attachScreenshot("print again?")
            again.tap()
        }
        XCTAssertTrue(sent.waitForExistence(timeout: 30), "the print was not sent")
        attachScreenshot("printed")
        element("label-done").tap()

        XCTAssertTrue(element("screen-returns-case").waitForExistence(timeout: 30), "the imported return did not open")
        XCTAssertTrue(element("returns-label-preview").waitForExistence(timeout: 20), "the return shows its label")
        attachScreenshot("imported return")

        // The same file imports to the same return each run, which may be dropped off by now: a
        // new return typed in is dropped off instead.
        app.navigationBars.buttons.firstMatch.tap()
        let add = element("returns-add")
        XCTAssertTrue(add.waitForExistence(timeout: 20))
        add.tap()
        element("returns-add-without-label").tap()
        let title = element("returns-new-title")
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        title.tap()
        title.typeText("UI test parcel")
        element("returns-new-create").tap()
        try markDroppedOff()
    }

    private func markDroppedOff() throws {
        let list = element("screen-returns-case")
        XCTAssertTrue(list.waitForExistence(timeout: 30))
        let dropOff = element("returns-action-drop-off")
        // A list draws only the rows on screen: under a label's preview the actions are further down.
        _ = element("returns-case-header").waitForExistence(timeout: 20)
        scrollTo(dropOff, in: list)
        XCTAssertTrue(dropOff.waitForExistence(timeout: 10), "an open return offers Dropped off")
        dropOff.tap()
        let save = element("returns-drop-off-save")
        XCTAssertTrue(save.waitForExistence(timeout: 10))
        XCTAssertTrue(element("returns-receipt-files").exists, "a receipt can be added")
        attachScreenshot("drop off")
        save.tap()
        let done = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "Marked as dropped off.")).firstMatch
        XCTAssertTrue(done.waitForExistence(timeout: 20), "no “Marked as dropped off.” after Save")
        XCTAssertFalse(element("returns-action-drop-off").exists, "Dropped off is offered once")
        scrollTo(element("returns-action-refund"), in: list)
        XCTAssertTrue(element("returns-action-refund").exists)
        attachScreenshot("dropped off")
    }
}
