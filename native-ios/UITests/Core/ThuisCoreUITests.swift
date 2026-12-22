import XCTest

/// Core's flows a person would notice broken (docs/thuis/README.md, "Tests"): signing in with the
/// dev session and switching space and back against the shared dev server, and the shell itself
/// (Home, Account, Sessions) against the demo transport.
@MainActor
final class ThuisCoreUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    override func tearDown() async throws {
        app.terminate()
        app = nil
    }

    /// The first element with `identifier` (a toolbar item and its button both carry it).
    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    private func attachScreenshot(_ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Signs in with `THUIS_DEV_TOKEN` (`~/thuis-dev/mint.sh`, forwarded by `mac.sh uitest`), picks
    /// a space in the switcher, then My spaces again.
    func testDevSessionSignsInAndSwitchesSpaceAndBack() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let token = environment["THUIS_DEV_TOKEN"], !token.isEmpty else {
            throw XCTSkip("THUIS_DEV_TOKEN is not set (docs/thuis/dev-loop.md)")
        }
        let origin = environment["THUIS_DEV_ORIGIN"] ?? "http://localhost:18180"
        app.launchArguments = ["-thuisOrigin", origin, "-thuisDevSession", token, "-AppleLanguages", "(en)"]
        app.launch()

        let switcher = app.buttons.matching(identifier: "space-switcher").firstMatch
        XCTAssertTrue(switcher.waitForExistence(timeout: 30), "the shell did not appear after the dev sign-in")
        XCTAssertTrue(app.thuisTab("Home").exists)
        let before = switcher.value as? String ?? ""

        switcher.tap()
        let options = app.descendants(matching: .any).matching(NSPredicate(
            format: "identifier BEGINSWITH 'space-option-' AND NOT identifier IN {'space-option-mine', 'space-option-all'}"
        ))
        XCTAssertTrue(options.firstMatch.waitForExistence(timeout: 10), "the switcher lists no spaces")
        let space = options.element(boundBy: options.count - 1)
        space.tap()
        let changed = NSPredicate(format: "value != %@", before)
        expectation(for: changed, evaluatedWith: switcher)
        waitForExpectations(timeout: 10)
        attachScreenshot("space chosen")

        switcher.tap()
        let mine = element("space-option-mine")
        XCTAssertTrue(mine.waitForExistence(timeout: 10))
        mine.tap()
        expectation(for: NSPredicate(format: "value == %@", before), evaluatedWith: switcher)
        waitForExpectations(timeout: 10)
    }

    /// The whole way in against a real server (docs/thuis/dev-loop.md, "The real flow"): an admin's
    /// invite signs this phone in, the phone signs a computer in to the admin site, then shows
    /// someone new a QR code. `THUIS_DEV_INVITE` is an invite's code for an admin,
    /// `THUIS_DEV_SIGN_IN` (optional) the code of the admin site's QR code.
    func testInviteSignsInThenApprovesAComputerAndInvites() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let invite = environment["THUIS_DEV_INVITE"], !invite.isEmpty else {
            throw XCTSkip("THUIS_DEV_INVITE is not set (docs/thuis/dev-loop.md)")
        }
        app.launchArguments = ["-thuisOrigin", environment["THUIS_DEV_ORIGIN"] ?? "http://localhost:18180", "-AppleLanguages", "(en)"]
        app.launch()
        XCTAssertTrue(element("sign-in").waitForExistence(timeout: 30), "not on the sign-in screen")
        app.open(try XCTUnwrap(URL(string: "thuis://invite/\(invite)")))
        XCTAssertTrue(element("thuis-home").waitForExistence(timeout: 30), "the invite did not sign this phone in")
        attachScreenshot("joined")

        if let code = environment["THUIS_DEV_SIGN_IN"], !code.isEmpty {
            app.open(try XCTUnwrap(URL(string: "thuis://sign-in/\(code)")))
            let question = app.alerts["Open the admin site there?"]
            XCTAssertTrue(question.waitForExistence(timeout: 15))
            attachScreenshot("computer asks")
            question.buttons["Sign in"].tap()
            let done = app.alerts.matching(NSPredicate(format: "label ENDSWITH 'is signed in.'")).firstMatch
            XCTAssertTrue(done.waitForExistence(timeout: 15))
            done.buttons["OK"].tap()
        }

        app.buttons.matching(identifier: "account-button").firstMatch.tap()
        XCTAssertTrue(element("account-invite").waitForExistence(timeout: 10))
        element("account-invite").tap()
        let name = element("invite-name")
        XCTAssertTrue(name.waitForExistence(timeout: 10))
        name.tap()
        name.typeText("Kim")
        let create = element("invite-create")
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: create)
        waitForExpectations(timeout: 15)
        create.tap()
        XCTAssertTrue(element("invite-qr").waitForExistence(timeout: 15))
        attachScreenshot("invite code")
    }

    /// The shell against the demo transport: Home's notifications, Account, Sessions, back.
    func testDemoShellOpensAccountAndSessions() throws {
        app.launchArguments = ["-demo", "YES", "-AppleLanguages", "(en)"]
        app.launch()

        XCTAssertTrue(element("thuis-home").waitForExistence(timeout: 30))
        XCTAssertTrue(app.thuisTab("Inventory").exists, "the Inventory tab from /me is missing")
        app.buttons.matching(identifier: "account-button").firstMatch.tap()
        XCTAssertTrue(element("account").waitForExistence(timeout: 10))
        element("account-sessions").tap()
        XCTAssertTrue(element("sessions").waitForExistence(timeout: 10))
        attachScreenshot("sessions")
        app.navigationBars.buttons.element(boundBy: 0).tap()
        // The areas' sections (inventory's settings) can put Sign out below the fold of a lazy list.
        let signOut = element("account-sign-out")
        XCTAssertTrue(element("account").waitForExistence(timeout: 10))
        for _ in 0..<4 where !signOut.exists { element("account").swipeUp() }
        XCTAssertTrue(signOut.waitForExistence(timeout: 10))
        element("account-close").tap()
        XCTAssertTrue(element("thuis-home").waitForExistence(timeout: 10))
    }

    /// Inviting against the demo transport: a name, then the QR code; and what the page offers for
    /// someone who is in already.
    func testDemoInviteShowsAQRCode() throws {
        app.launchArguments = ["-demo", "YES", "-thuisShow", "invite", "-AppleLanguages", "(en)"]
        app.launch()

        let name = element("invite-name")
        XCTAssertTrue(name.waitForExistence(timeout: 30))
        XCTAssertFalse(element("invite-create").isEnabled, "a code without a name")
        attachScreenshot("invite form")
        name.tap()
        name.typeText("Robin")
        let create = element("invite-create")
        expectation(for: NSPredicate(format: "enabled == true"), evaluatedWith: create)
        waitForExpectations(timeout: 10)
        create.tap()
        XCTAssertTrue(element("invite-qr").waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["Let Robin scan this"].exists)
        attachScreenshot("invite code")
    }
}
