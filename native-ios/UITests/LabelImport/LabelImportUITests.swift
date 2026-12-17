import XCTest

/// The label import driven like a person (docs/thuis/label-editor.md, "Tests"): import, Fit,
/// Rotate, Next, Print, through the label import gallery (`-gallery labelImport`, Debug) until
/// returns' screens open it. Against the demo answers, and against the shared dev server when
/// `THUIS_DEV_TOKEN` is set (`mac.sh uitest` forwards it): there the print lands as ZPL in
/// ~/thuis-dev/prints/.
@MainActor
final class LabelImportUITests: XCTestCase {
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

    func testDemoImportFitRotateNextPrint() throws {
        app.launchArguments = ["-gallery", "labelImport", "-galleryPage", "1", "-AppleLanguages", "(en)"]
        app.launch()
        try importFitRotateNextPrint()
    }

    func testDevServerImportPrintsALabel() throws {
        let environment = ProcessInfo.processInfo.environment
        guard let token = environment["THUIS_DEV_TOKEN"], !token.isEmpty else {
            throw XCTSkip("THUIS_DEV_TOKEN is not set (docs/thuis/dev-loop.md)")
        }
        let origin = environment["THUIS_DEV_ORIGIN"] ?? "http://localhost:18180"
        app.launchArguments = ["-gallery", "labelImport", "-galleryPage", "1", "-thuisOrigin", origin, "-thuisDevSession", token, "-AppleLanguages", "(en)"]
        app.launch()
        try importFitRotateNextPrint()
    }

    /// Dragging the frame moves it (the frame is then unsaved: Cancel asks before leaving);
    /// pinching it changes the print size.
    func testDragAndPinchTheFrame() throws {
        app.launchArguments = ["-gallery", "labelImport", "-galleryPage", "1", "-AppleLanguages", "(en)"]
        app.launch()
        let frame = element("label-editor-frame")
        XCTAssertTrue(frame.waitForExistence(timeout: 30))
        let scale = element("label-editor-scale")
        let before = scale.label

        let start = frame.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 60, dy: 40)))
        XCTAssertEqual(scale.label, before, "a drag moves the frame at the same size")

        frame.pinch(withScale: 0.6, velocity: -1)
        XCTAssertNotEqual(scale.label, before, "a pinch on the frame changes the print size")

        element("label-cancel").tap()
        XCTAssertTrue(element("label-editor-discard").waitForExistence(timeout: 5), "Cancel asks before dropping the frame")
        attachScreenshot("leave without saving")
    }

    /// Shrunk below actual size, the print size and "The barcode may not scan" are words a person
    /// must read: in light mode (the test simulator's) they pass the contrast audit (system orange
    /// did not: about 2.2:1 on white).
    func testScaleWarningReads() throws {
        app.launchArguments = ["-gallery", "labelImport", "-galleryPage", "1", "-AppleLanguages", "(en)"]
        app.launch()
        let smaller = element("label-editor-smaller")
        XCTAssertTrue(smaller.waitForExistence(timeout: 60), "the editor did not open")
        let warning = element("label-editor-scale-warning")
        for _ in 0..<40 where !warning.exists { smaller.tap() }
        XCTAssertTrue(warning.waitForExistence(timeout: 5), "a print smaller than actual size warns")
        attachScreenshot("scale warning")
        // Only the scale's words are judged here (the page and the rest have their own tests): an
        // issue the handler does not let through fails the test.
        let checked: Set<String> = ["label-editor-scale", "label-editor-scale-warning"]
        try app.performAccessibilityAudit(for: .contrast) { issue in
            !checked.contains(issue.element?.identifier ?? "")
        }
    }

    func testSourcesOfferFilesPhotosAndPaste() throws {
        app.launchArguments = ["-gallery", "labelImport", "-galleryPage", "0", "-AppleLanguages", "(en)"]
        app.launch()
        XCTAssertTrue(element("label-source-files").waitForExistence(timeout: 30))
        XCTAssertTrue(element("label-source-photos").exists)
        // The system draws PasteButton itself, a moment later and not always with its identifier.
        XCTAssertTrue(element("label-source-paste").waitForExistence(timeout: 10) || app.buttons["Paste"].waitForExistence(timeout: 5))
        attachScreenshot("sources")
    }

    func testAFileThuisCannotUseOffersAnother() throws {
        app.launchArguments = ["-gallery", "labelImport", "-galleryPage", "6", "-AppleLanguages", "(en)"]
        app.launch()
        XCTAssertTrue(element("label-choose-another").waitForExistence(timeout: 30))
        XCTAssertEqual(element("label-problem-text").label, "Thuis can’t use this file. Use a PDF or a picture of the label.")
    }

    /// The editor opens on the server's frame; Rotate turns it at the same size, Fit snaps it to
    /// the label, Next shows what prints, Print sends it.
    private func importFitRotateNextPrint() throws {
        let fit = element("label-editor-fit")
        XCTAssertTrue(fit.waitForExistence(timeout: 60), "the editor did not open")
        let scale = element("label-editor-scale")
        XCTAssertTrue(scale.exists)
        let before = scale.label
        attachScreenshot("editor")
        // A PDF with text offers to remember its position for labels like this one.
        let remember = element("label-editor-remember")
        XCTAssertTrue(remember.waitForExistence(timeout: 10), "a label with text offers the switch")
        XCTAssertTrue(
            ["Remember this position for labels like this one", "Replace the saved position for labels like this one"].contains(remember.label),
            remember.label
        )
        XCTAssertFalse(element("label-editor-remember-needs-shop").exists)

        element("label-editor-rotate").tap()
        let frame = element("label-editor-frame")
        XCTAssertTrue(frame.exists)
        XCTAssertEqual(scale.label, before, "Rotate keeps the scale")

        // Fit snaps to the label the server found (the opened frame may be a saved position
        // instead, so its size may differ) and says what it snapped to.
        fit.tap()
        XCTAssertTrue(element("label-editor-hint").waitForExistence(timeout: 20), "Fit says what it snapped to")
        XCTAssertTrue(scale.label.hasPrefix("Print size "))

        element("label-next").tap()
        let print = element("label-print")
        XCTAssertTrue(print.waitForExistence(timeout: 60), "no Print after Next")
        XCTAssertTrue(element("label-preview-image").exists)
        attachScreenshot("preview")
        print.tap()
        XCTAssertTrue(element("label-print-sent").waitForExistence(timeout: 30), "the print was not sent")
        attachScreenshot("printed")
        element("label-done").tap()
    }
}
