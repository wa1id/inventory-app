import XCTest

/// Xcode's accessibility audit over the shell's own chrome (08 §9): Thuis's tab items and the
/// Inventory tab's section bar (the bottom bar with the section bar above it on an iPhone; on an
/// iPad the floating bar at the top in portrait, the sidebar in landscape, and the section bar
/// along the bottom). Build 18's connection banner and removed-phone layer went with the
/// household (inventory.md). Run it on both:
/// `scripts/mac.sh uitest` and `DEVICE=ipad`. Screen content
/// under the chrome belongs to the screens' own audits; where it shows here, its exceptions say
/// so.
@MainActor
final class ShellAccessibilityUITests: XCTestCase {
    private var app: XCUIApplication!

    override func setUp() async throws {
        continueAfterFailure = true
        app = XCUIApplication()
    }

    override func tearDown() async throws {
        app.terminate()
        app = nil
        XCUIDevice.shared.orientation = .portrait
    }

    private func launch(_ arguments: [String] = []) {
        app.launchArguments = ["-legacyShell", "YES", "-demo", "YES", "-thuisTab", "inventory"] + arguments
        app.launch()
    }

    private func screen(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }

    /// `auditScreen` (UITests/Support), plus the one issue its exceptions cannot single out: an
    /// iPad's top tab bar and sidebar are stock UIKit, whose titles keep a fixed size, and XCTest
    /// resolves no element for them (no identifier, label or frame), so they are let through by
    /// that alone. On an iPhone the bottom tab bar raises nothing.
    private func audit(_ name: String, except exceptions: [AuditException] = []) throws {
        let isPad = app.shellIsPad
        try app.performAccessibilityAudit(for: .all) { issue in
            if isPad, issue.element == nil, issue.auditType == .dynamicType { return true }
            let identifier = issue.element?.identifier ?? ""
            let label = issue.element?.label ?? ""
            let covered = exceptions.contains { exception in
                exception.type == issue.auditType
                    && (exception.element == nil || exception.element == identifier || exception.element == label)
            }
            if !covered {
                print("[audit] \(name): \(issue.auditType.rawValue) \(issue.compactDescription) (id \"\(identifier)\", label \"\(label)\", frame \(issue.element?.frame ?? .zero))")
            }
            return covered
        }
    }

    /// The Scan tab: the camera's permission screen under the tab items, with no list. The
    /// camera permission is reset first, so the test never depends on what an earlier one left:
    /// once the simulator has granted the camera (XCUITest's interruption handler can tap Allow
    /// on the system prompt), the Scan tab shows the camera's failure panel instead, since the
    /// simulator has no camera. That panel belongs to the camera, whose own audits cover it (the
    /// media gallery's real-failure page), not to the shell.
    func testTheTabItemsPassTheAudit() throws {
        app.resetAuthorizationStatus(for: .camera)
        launch(["-demoTab", "scan"])
        XCTAssertTrue(screen("screen-scan").waitForExistence(timeout: 15))
        XCTAssertTrue(app.buttons["camera-allow"].waitForExistence(timeout: 5), "the Scan tab shows the camera's permission screen")
        sleep(2)
        try audit("tabs")
        guard app.shellIsPad else { return }
        // The sidebar, open in landscape, with Thuis's tabs; the sections in their bar beside it.
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(app.cells.matching(identifier: "tab-thuis-inventory").firstMatch.waitForExistence(timeout: 5))
        XCTAssertTrue(app.shellTab("tab-scan").waitForExistence(timeout: 5))
        sleep(2)
        try audit("sidebar")
    }
}
