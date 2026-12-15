import XCTest

/// The tab bar's Add slot, driven like a person (06 §4.3, DECISIONS U5): a tap presents the Add
/// sheet without switching tabs; a long press opens Quick Snap. The app runs in its DEBUG demo
/// mode (sample inventory in memory, nothing on the device touched).
@MainActor
final class ShellTabBarUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchArguments = ["-legacyShell", "YES", "-demo", "YES", "-thuisTab", "inventory"]
        app.launch()
        XCTAssertTrue(app.descendants(matching: .any)["screen-home"].waitForExistence(timeout: 15))
    }

    override func tearDown() async throws {
        app.terminate()
        app = nil
    }

    /// A tab item by RN's testID (the bottom bar on an iPhone, the top bar on an iPad).
    private func tab(_ identifier: String, label: String) -> XCUIElement {
        let item = app.shellTab(identifier)
        XCTAssertTrue(item.waitForExistence(timeout: 5), "no \(label) tab")
        return item
    }

    private func screen(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }

    private func attachScreenshot(_ name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testTappingAddPresentsTheAddSheetWithoutSwitchingTabs() throws {
        let spaces = tab("tab-spaces", label: "Locations")
        spaces.tap()
        XCTAssertTrue(screen("screen-spaces").waitForExistence(timeout: 5))

        tab("tab-add", label: "Add an item").tap()

        XCTAssertTrue(screen("screen-add").waitForExistence(timeout: 5))
        XCTAssertFalse(screen("screen-capture").exists)

        // Closing the sheet lands back on Spaces: Add never became the selected tab.
        app.buttons["add-cancel"].tap()
        XCTAssertTrue(screen("screen-spaces").waitForExistence(timeout: 5))
        XCTAssertFalse(screen("screen-add").exists)
        XCTAssertTrue(tab("tab-spaces", label: "Locations").isSelected)
    }

    func testLongPressOnAddOpensQuickSnap() throws {
        let add = tab("tab-add", label: "Add an item")
        add.press(forDuration: 1.0)

        XCTAssertTrue(screen("screen-capture").waitForExistence(timeout: 5))
        // Only the camera: the tab's own selection on release must not open the Add sheet too.
        XCTAssertFalse(screen("screen-add").exists)

        app.buttons["capture-close"].tap()
        XCTAssertTrue(screen("screen-home").waitForExistence(timeout: 5))
        XCTAssertTrue(tab("tab-home", label: "Overview").isSelected)
    }

    func testAHeldLongPressStillOpensOnlyQuickSnap() throws {
        tab("tab-add", label: "Add an item").press(forDuration: 2.5)
        XCTAssertTrue(screen("screen-capture").waitForExistence(timeout: 5))
        XCTAssertFalse(screen("screen-add").exists)
    }

    func testAddSheetOverTheTabsAndQuickSnapCoverLookRight() throws {
        tab("tab-add", label: "Add an item").tap()
        XCTAssertTrue(screen("screen-add").waitForExistence(timeout: 5))
        attachScreenshot("add-sheet")
        app.buttons["add-cancel"].tap()
        XCTAssertTrue(screen("screen-home").waitForExistence(timeout: 5))

        tab("tab-add", label: "Add an item").press(forDuration: 1.0)
        XCTAssertTrue(screen("screen-capture").waitForExistence(timeout: 5))
        attachScreenshot("quick-snap-cover")
    }

    func testTabItemsCarryRNsIdentifiersAndTheDropZoneBadgeLabel() throws {
        for identifier in ["tab-home", "tab-spaces", "tab-add", "tab-scan", "tab-drop-zone"] {
            XCTAssertTrue(app.shellTab(identifier).waitForExistence(timeout: 5), "missing \(identifier)")
        }
        let dropZone = app.shellTab("tab-drop-zone")
        print("tab labels: add=\(app.shellTab("tab-add").label) dropZone=\(dropZone.label)|value=\(String(describing: dropZone.value))")
        XCTAssertEqual(app.shellTab("tab-add").label, "Add an item")
        // The first section is the inventory's overview, never a second "Home" under Thuis's.
        XCTAssertEqual(app.shellTab("tab-home").label, "Overview")
        // RN's label carries the count ("Drop zone, 4 waiting"); the bar adds no second count.
        XCTAssertEqual(dropZone.label, "Drop zone, 4 waiting")
    }
}
