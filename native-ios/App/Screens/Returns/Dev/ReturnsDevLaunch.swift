#if DEBUG
// DEBUG only (dev-loop.md): what the Returns tab opens at launch, for screenshots and UI tests.
import FeatureReturns
import Foundation
import InventoryStrings

/// `-returnsCase <id>` opens that return; `-returnsShow shops|ask-again|drop-off|refund|edit|new|import`
/// opens the shops screen, the print question, a sheet over the return, the new return, or the
/// import of the bundled A4 return label as if it was dropped on the list (UI tests: no file
/// picker to drive).
@MainActor
enum ReturnsDevLaunch {
    private static var tabApplied = false
    private static var caseApplied = false

    static var caseID: String? { UserDefaults.standard.string(forKey: "returnsCase") }
    static var show: String? { UserDefaults.standard.string(forKey: "returnsShow") }

    /// The stack to start with, once per launch.
    static func startPath() -> [ReturnsRoute] {
        guard !tabApplied else { return [] }
        tabApplied = true
        if show == "shops" { return [.shops] }
        return caseID.map { [.caseDetail($0)] } ?? []
    }

    /// Whether the list opens "Without a label" at launch.
    static func showsNewCase() -> Bool {
        show == "new"
    }

    /// The bundled A4 return label, copied as a dropped file is, for `-returnsShow import`.
    static func importFile() -> URL? {
        guard show == "import", !importApplied else { return nil }
        importApplied = true
        guard let source = Bundle.main.url(forResource: "labelimport-return-label-a4", withExtension: "pdf") else { return nil }
        return try? ReturnsDroppedFile.copy(source).url
    }

    private static var importApplied = false

    /// What the return's screen shows over itself at launch, once.
    static func caseSheet() -> ReturnsCaseSheet? {
        guard !caseApplied, caseID != nil else { return nil }
        switch show {
        case "drop-off": caseApplied = true; return .dropOff
        case "refund": caseApplied = true; return .refund
        case "edit": caseApplied = true; return .edit
        default: return nil
        }
    }

    /// The print question as the server's `returns.recently_printed` makes it, once.
    static func askAgain() -> (String, String)? {
        guard !caseApplied, caseID != nil, show == "ask-again" else { return nil }
        caseApplied = true
        return (L10n.Returns.Print.againPrintedTitle, L10n.Returns.Print.printedMinutesAgo(count: 4))
    }
}
#endif
