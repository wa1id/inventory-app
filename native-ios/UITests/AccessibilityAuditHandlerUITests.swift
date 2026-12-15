import XCTest

/// The accessibility audit's issue handler (`Support/AccessibilityAudit.swift`): it reads an
/// issue's element once, and an element that has left the screen by then neither fails the test
/// on the read nor lets its issue through an exception that names it.
@MainActor
final class AccessibilityAuditHandlerUITests: XCTestCase {
    private typealias Match = AuditException.Match

    /// An exception narrowed by each thing the handler reads of an element, in turn.
    private static let narrowed: [AuditException] = [
        AuditException(.contrast, Match(element: "Buttons"), because: "its words"),
        AuditException(.contrast, Match(element: ""), because: "an empty identifier"),
        AuditException(.contrast, Match(labelPrefix: "Butt"), because: "the start of its words"),
        AuditException(.contrast, Match(labelPrefix: ""), because: "any words"),
        AuditException(.contrast, Match(labelPattern: ".*"), because: "words matching a pattern"),
        AuditException(.contrast, Match(labelTest: { _ in true }), because: "words passing a test"),
        AuditException(.contrast, Match(elementType: .staticText), because: "its type"),
        AuditException(.contrast, Match(minY: 0), because: "where it starts"),
        AuditException(.contrast, Match(mostlyBelow: 0), because: "where its middle is"),
        AuditException(.contrast, Match(within: CGRect(x: 0, y: 0, width: 1000, height: 1000)), because: "the rectangle it lies in"),
    ]

    /// A section header the audit could have measured, as the handler reads it.
    private static let header = AuditedElement.seen(AuditedElement.Seen(
        identifier: "", label: "Buttons", elementType: .staticText, frame: CGRect(x: 20, y: 400, width: 80, height: 20)
    ))

    func testAnExceptionNarrowedByAnElementJudgesOnlyAnElementThatWasRead() {
        for exception in Self.narrowed {
            XCTAssertTrue(exception.covers(.contrast, "Contrast failed", read: Self.header), exception.reason)
            XCTAssertFalse(exception.covers(.contrast, "Contrast failed", read: .gone), exception.reason)
            XCTAssertFalse(exception.covers(.contrast, "Contrast failed", read: .noElement), exception.reason)
        }
    }

    func testAnIssueWithoutAnElementIsNotOneWhoseElementWasGone() {
        let without = AuditException(.contrast, Match(withoutElement: true), because: "no element")
        XCTAssertTrue(without.covers(.contrast, "Contrast failed", read: .noElement))
        XCTAssertFalse(without.covers(.contrast, "Contrast failed", read: .gone))
        XCTAssertFalse(without.covers(.contrast, "Contrast failed", read: Self.header))
    }

    func testAnExceptionThatNamesNothingOfAnElementStillJudgesByTypeAndDescription() {
        let nearly = AuditException(.contrast, Match(description: "Contrast nearly passed"), because: "stock colours")
        XCTAssertTrue(nearly.covers(.contrast, "Contrast nearly passed", read: .gone))
        XCTAssertFalse(nearly.covers(.contrast, "Contrast failed", read: .gone))
        XCTAssertFalse(nearly.covers(.textClipped, "Contrast nearly passed", read: .gone))
    }

    /// The handler's read of an element that leaves while the app runs: Home's where line goes
    /// when the search field takes focus.
    func testReadingAnElementThatLeftTheScreenNeitherFailsTheTestNorReadsIt() {
        let app = XCUIApplication()
        app.launchArguments = ["-legacyShell", "YES", "-demo", "YES", "-thuisTab", "inventory"]
        app.launch()
        defer { app.terminate() }
        let whereLine = app.descendants(matching: .any)["Kept on this phone"].firstMatch
        XCTAssertTrue(whereLine.waitForExistence(timeout: 25))
        guard case .seen(let seen) = AuditedElement.read(whereLine) else { return XCTFail("the where line was not read") }
        XCTAssertEqual(seen.label, "Kept on this phone")

        app.searchFields.firstMatch.tap()
        let gone = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: whereLine)
        wait(for: [gone], timeout: 5)

        guard case .gone = AuditedElement.read(whereLine) else { return XCTFail("the where line was read after it left") }
        XCTAssertTrue(AuditedElement.read(nil).isNoElement)
    }
}
