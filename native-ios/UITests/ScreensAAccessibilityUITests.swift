import XCTest

/// What VoiceOver gets on the screens-a screens beyond the audit (06 §17, 08 §9): RN's testIDs
/// kept as identifiers, rows and controls that read as one element, and the sticker notice at
/// AX5 (a form above the keyboard is `ComponentsBottomBarUITests`). The app runs in its
/// DEBUG demo mode.
@MainActor
final class ScreensAAccessibilityUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        continueAfterFailure = false
        app = XCUIApplication()
    }

    override func tearDown() async throws {
        app.terminate()
        app = nil
    }

    private func launch(_ arguments: [String]) {
        app.launchArguments = ["-legacyShell", "YES", "-demo", "YES", "-thuisTab", "inventory"] + arguments + ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryL"]
        app.launch()
    }

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    // MARK: - RN testIDs

    func testHomesListAndTheScanCameraKeepTheirRNIdentifiers() throws {
        launch([])
        XCTAssertTrue(element("screen-home").waitForExistence(timeout: 15))
        XCTAssertTrue(app.collectionViews["home-list"].waitForExistence(timeout: 5))
        // The list's own controls keep theirs inside it.
        XCTAssertTrue(element("drop-zone-card").exists)

        app.terminate()
        launch(["-demoArea", "labels", "-demoState", "camera"])
        XCTAssertTrue(element("screen-scan").waitForExistence(timeout: 15))
        XCTAssertTrue(element("scan-camera").waitForExistence(timeout: 5))
        XCTAssertTrue(app.buttons["scan-torch"].exists)
        XCTAssertTrue(app.buttons["scan-type-code"].exists)
    }

    // MARK: - The sticker camera at the largest text size

    func testTheStickerNoticeStaysUnderTheTitleAtTheLargestSize() throws {
        app.launchArguments = ["-legacyShell", "YES", "-demo", "YES", "-thuisTab", "inventory", "-demoArea", "labels", "-demoState", "stickerLocked",
                               "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        app.launch()
        let title = element("camera-pill")
        let heading = app.staticTexts["The drop zone cannot be changed"]
        XCTAssertTrue(heading.waitForExistence(timeout: 20))
        XCTAssertTrue(title.exists)
        // The title takes two lines at AX5; the notice starts below it, never over it.
        XCTAssertGreaterThanOrEqual(heading.frame.minY, title.frame.maxY)
    }
}
