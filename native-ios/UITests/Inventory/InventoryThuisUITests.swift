import XCTest

/// The inventory against the shared dev server (docs/thuis/inventory.md, "Tests"): add an item
/// with a photo, find it by search, move it. Signs in with `THUIS_DEV_TOKEN` (forwarded by
/// `mac.sh uitest`, minted for "Dev Inventory"); the simulator's camera is the stand-in
/// (`-inventoryStandInCamera YES`). Each run adds one uniquely named item to the person's own
/// space and deletes it again at the end.
@MainActor
final class InventoryThuisUITests: XCTestCase {
    private var app: XCUIApplication!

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

    private func launchSignedIn() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let token = environment["THUIS_DEV_TOKEN"], !token.isEmpty else {
            throw XCTSkip("THUIS_DEV_TOKEN is not set (docs/thuis/dev-loop.md)")
        }
        let origin = environment["THUIS_DEV_ORIGIN"] ?? "http://localhost:18180"
        app.launchArguments = [
            "-thuisOrigin", origin, "-thuisDevSession", token, "-thuisTab", "inventory",
            "-inventoryStandInCamera", "YES", "-AppleLanguages", "(en)",
        ]
        app.launch()
    }

    /// Home's card against the demo transport: a recent item opens in the Inventory tab, and the
    /// sections are in the tab's accessory.
    func testHomeCardOpensAnItemInTheInventoryTab() throws {
        app.launchArguments = ["-demo", "YES", "-AppleLanguages", "(en)"]
        app.launch()

        let row = element("inventory-home-card-item")
        XCTAssertTrue(row.waitForExistence(timeout: 30), "Home has no inventory card")
        XCTAssertFalse(app.staticTexts["Waiting for internet"].exists, "an unnamed item is not a draft")
        row.tap()
        XCTAssertTrue(element("screen-item").waitForExistence(timeout: 15), "the item did not open")
        XCTAssertTrue(app.buttons["tab-spaces"].exists, "the sections are missing")
        attachScreenshot("item from Home")
        app.buttons["tab-spaces"].tap()
        XCTAssertTrue(app.staticTexts["Locations"].firstMatch.waitForExistence(timeout: 10))
    }

    func testAddAnItemWithAPhotoFindItAndMoveIt() throws {
        try launchSignedIn()
        let name = "UI torch \(Int(Date().timeIntervalSince1970) % 100_000)"

        // Add, with a photo from the camera. First "How it works" on a phone that has not seen it
        // yet: Thuis's welcome, then Start (the sections show once it is done).
        let add = app.buttons["tab-add"].firstMatch
        let start = app.buttons["onboarding-start"]
        let deadline = Date().addingTimeInterval(30)
        while !start.exists, !add.exists, Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        }
        XCTAssertTrue(start.exists || add.exists, "the Inventory tab showed neither onboarding nor its sections")
        if start.exists {
            XCTAssertFalse(app.buttons["onboarding-join"].exists, "Thuis has no household to join")
            XCTAssertFalse(add.exists, "the sections wait for onboarding")
            attachScreenshot("how it works")
            start.tap()
        }
        XCTAssertTrue(add.waitForExistence(timeout: 30), "the Inventory tab did not show its sections")
        XCTAssertTrue(element("screen-home").waitForExistence(timeout: 30))
        add.tap()
        XCTAssertTrue(element("screen-add").waitForExistence(timeout: 10))
        app.buttons["item-photo-take"].tap()
        XCTAssertTrue(element("screen-capture").waitForExistence(timeout: 10))
        app.buttons["capture-shutter"].tap()
        XCTAssertTrue(element("screen-capture").waitForNonExistence(timeout: 10))
        XCTAssertTrue(app.buttons["item-photo-options"].waitForExistence(timeout: 10), "the photo is on the item")
        let field = app.textFields["item-name"]
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        field.tap()
        field.typeText(name)
        attachScreenshot("adding")
        app.buttons["item-save"].tap()
        XCTAssertTrue(element("screen-add").waitForNonExistence(timeout: 15), "the item was not saved")

        // Found by search.
        let search = app.searchFields.firstMatch
        XCTAssertTrue(search.waitForExistence(timeout: 10))
        search.tap()
        search.typeText(name.lowercased())
        let hit = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", name)).firstMatch
        XCTAssertTrue(hit.waitForExistence(timeout: 15), "search did not find the new item")
        attachScreenshot("found")
        hit.tap()

        // Moved into a container.
        XCTAssertTrue(element("screen-item").waitForExistence(timeout: 10))
        // Saved from the Add section, it is in the drop zone: "File it…" (else "Move…").
        let file = app.buttons["item-file"]
        let move = file.waitForExistence(timeout: 5) ? file : app.buttons["item-move"]
        XCTAssertTrue(move.waitForExistence(timeout: 5))
        move.tap()
        XCTAssertTrue(element("screen-move").waitForExistence(timeout: 10))
        let target = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'move-to-'")).firstMatch
        XCTAssertTrue(target.waitForExistence(timeout: 10), "the move offers no container")
        let containerName = target.label
        target.tap()
        XCTAssertTrue(element("screen-move").waitForNonExistence(timeout: 15))
        let whereNow = element("where-container")
        XCTAssertTrue(whereNow.waitForExistence(timeout: 10))
        XCTAssertTrue(containerName.hasPrefix(whereNow.label) || containerName.contains(whereNow.label), "moved to \(whereNow.label), picked \(containerName)")
        attachScreenshot("moved")

        // Leave the server as it was.
        app.buttons["item-delete"].firstMatch.tap()
        let confirm = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Delete'")).element(boundBy: 0)
        if confirm.waitForExistence(timeout: 5) { confirm.tap() }
    }
}
