import XCTest

/// An audit issue a screen's test lets through, with the reason written next to the test.
struct AuditException {
    /// What else an exception can be narrowed by (`AuditException(_:_:because:)`). Every field
    /// that is set must match.
    struct Match {
        /// The issue's description starts with this ("Contrast nearly passed"), so the same
        /// element's worse issue ("Contrast failed") still fails.
        var description: String?
        /// The element's identifier or label is exactly this.
        var element: String?
        /// The element's label starts with this.
        var labelPrefix: String?
        /// The element's whole label matches this regular expression (a short code on a tape).
        var labelPattern: String?
        /// The element's label passes this test (what a regular expression cannot say simply,
        /// such as "only emoji").
        var labelTest: (@Sendable (String) -> Bool)?
        /// The element is of this type (a search field, a text field).
        var elementType: XCUIElement.ElementType?
        /// The element's frame starts at least this far down the window, in points.
        var minY: CGFloat?
        /// More than half of the element's frame lies below this line (its middle is below it),
        /// in points down the window: text that sits mostly in whatever starts there, not text
        /// that rests above it and only reaches into it. The line is measured on the running app
        /// (where the soft scroll edge effect over the bottom chrome starts), not a fixed
        /// distance from the bottom.
        var mostlyBelow: CGFloat?
        /// The element's frame lies inside this rectangle, in window points (to within a point
        /// for rounding): text drawn inside one control, such as a bar item, whose frame is
        /// measured on the running app.
        var within: CGRect?
        /// The audit attached the issue to no element at all.
        var withoutElement = false
    }

    let type: XCUIAccessibilityAuditType
    /// The identifier or label of the element it covers; nil covers every element.
    let element: String?
    let reason: String
    var match = Match()

    init(_ type: XCUIAccessibilityAuditType, element: String? = nil, because reason: String) {
        self.type = type
        self.element = element
        self.reason = reason
    }

    /// An exception narrowed by `match`.
    init(_ type: XCUIAccessibilityAuditType, _ match: Match, because reason: String) {
        self.type = type
        self.element = match.element
        self.reason = reason
        self.match = match
    }

    /// Whether this exception lets `issue` through, judged on `audited`: what the handler read of
    /// the issue's element (`AuditedElement.read(_:)`), never the element itself, which can leave
    /// the screen while the handler runs.
    func covers(_ issue: XCUIAccessibilityAuditIssue, read audited: AuditedElement) -> Bool {
        covers(issue.auditType, issue.compactDescription, read: audited)
    }

    /// `covers(_:read:)` on an issue's type and description. An exception narrowed by anything
    /// of an element (its identifier, words, type or frame) lets through only an issue whose
    /// element was read: not one the audit tied to no element, nor one whose element was gone.
    func covers(_ auditType: XCUIAccessibilityAuditType, _ description: String, read audited: AuditedElement) -> Bool {
        guard type == auditType else { return false }
        if let prefix = match.description, !description.hasPrefix(prefix) { return false }
        if match.withoutElement { return audited.isNoElement }
        let seen = audited.seen
        if let prefix = match.labelPrefix {
            guard let seen, seen.label.hasPrefix(prefix) else { return false }
        }
        if let pattern = match.labelPattern {
            guard let seen, let regex = try? Regex(pattern), seen.label.wholeMatch(of: regex) != nil else { return false }
        }
        if let test = match.labelTest {
            guard let seen, test(seen.label) else { return false }
        }
        if let elementType = match.elementType {
            guard let seen, seen.elementType == elementType else { return false }
        }
        if let minY = match.minY {
            guard let seen, seen.frame.minY >= minY else { return false }
        }
        if let line = match.mostlyBelow {
            guard let seen, seen.frame.midY > line else { return false }
        }
        if let rect = match.within {
            guard let seen, rect.insetBy(dx: -1, dy: -1).contains(seen.frame) else { return false }
        }
        if let element {
            guard let seen, element == seen.identifier || element == seen.label else { return false }
        }
        return true
    }
}

extension XCUIApplication {
    /// Runs Xcode's accessibility audit (contrast, element detection, hit regions, descriptions,
    /// clipped text, Dynamic Type, traits) on what the app shows now and fails the test on each
    /// issue `exceptions` doesn't cover. With `reportOnly` it never fails and prints every issue
    /// as an "[audit]" line instead, for surveys.
    func auditScreen(
        _ name: String,
        types: XCUIAccessibilityAuditType = .all,
        except exceptions: [AuditException] = [],
        reportOnly: Bool = false
    ) throws {
        try performAccessibilityAudit(for: types) { issue in
            let element = AuditedElement.read(issue.element)
            let covered = exceptions.contains { $0.covers(issue, read: element) }
            if !covered {
                print("[audit] \(name): \(Self.auditTypeName(issue.auditType)): \(issue.compactDescription) (\(element.summary))")
            }
            return covered || reportOnly
        }
    }

    private static func auditTypeName(_ type: XCUIAccessibilityAuditType) -> String {
        switch type {
        case .contrast: "contrast"
        case .elementDetection: "elementDetection"
        case .hitRegion: "hitRegion"
        case .sufficientElementDescription: "sufficientElementDescription"
        case .dynamicType: "dynamicType"
        case .textClipped: "textClipped"
        case .trait: "trait"
        default: "type \(type.rawValue)"
        }
    }
}

/// What the audit's issue handler read of an issue's element: once, as the handler starts, in one
/// snapshot. The exceptions are judged and the issue is printed on these values, so nothing is
/// asked again of an element that may have left the screen since the audit measured it (a list
/// redrawing its header, a row it no longer builds). Asked for its label or frame, such an
/// element failed the test with "Failed to get matching snapshot" whatever the issue was.
enum AuditedElement {
    /// What a snapshot of the element held.
    struct Seen {
        let identifier: String
        let label: String
        let elementType: XCUIElement.ElementType
        let frame: CGRect
    }

    /// The audit tied the issue to no element.
    case noElement
    /// The audit tied the issue to an element that was gone when the handler read it. Only an
    /// exception that names nothing of an element lets the issue through; the others cannot be
    /// judged on it, so it is reported.
    case gone
    /// The element as its snapshot held it.
    case seen(Seen)

    /// One snapshot of `element`: `.gone` when it no longer resolves, without failing the test.
    @MainActor
    static func read(_ element: XCUIElement?) -> AuditedElement {
        guard let element else { return .noElement }
        guard let snapshot = try? element.snapshot() else { return .gone }
        return .seen(Seen(identifier: snapshot.identifier, label: snapshot.label, elementType: snapshot.elementType, frame: snapshot.frame))
    }

    var seen: Seen? {
        guard case .seen(let seen) = self else { return nil }
        return seen
    }

    var isNoElement: Bool {
        guard case .noElement = self else { return false }
        return true
    }

    /// The element as an "[audit]" line names it.
    var summary: String {
        switch self {
        case .noElement:
            "id \"\", label \"\""
        case .gone:
            "its element left the screen before it could be read"
        case .seen(let seen):
            "id \"\(seen.identifier)\", label \"\(seen.label)\" at \(Int(seen.frame.minX)),\(Int(seen.frame.minY)) \(Int(seen.frame.width))x\(Int(seen.frame.height))"
        }
    }
}
