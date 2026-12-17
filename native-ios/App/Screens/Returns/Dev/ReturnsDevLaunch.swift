#if DEBUG
// DEBUG only (dev-loop.md): what the Returns tab opens at launch, for screenshots and UI tests.
import FeatureReturns
import Foundation
import InventoryStrings

/// `-returnsCase <id>` opens that return; `-returnsShow ask-again|edit|import|all` opens the
/// print question or the edit sheet over the return, the import of the bundled A4 return label
/// (UI tests: no file picker to drive), or the list on All (screenshots).
@MainActor
enum ReturnsDevLaunch {
    private static var tabApplied = false
    private static var caseApplied = false
    private static var importApplied = false
    private static var filterApplied = false

    static var caseID: String? { UserDefaults.standard.string(forKey: "returnsCase") }
    static var show: String? { UserDefaults.standard.string(forKey: "returnsShow") }

    /// The stack to start with, once per launch.
    static func startPath() -> [ReturnsRoute] {
        guard !tabApplied else { return [] }
        tabApplied = true
        return caseID.map { [.caseDetail($0)] } ?? []
    }

    /// The list's filter at launch, once: All for `-returnsShow all`.
    static func filter() -> ReturnsFilter? {
        guard show == "all", !filterApplied else { return nil }
        filterApplied = true
        return .all
    }

    /// A copy of the bundled A4 return label, for `-returnsShow import`, once.
    static func importFile() -> URL? {
        guard show == "import", !importApplied else { return nil }
        importApplied = true
        guard let source = Bundle.main.url(forResource: "labelimport-return-label-a4", withExtension: "pdf") else { return nil }
        let folder = FileManager.default.temporaryDirectory.appending(path: "returns-import-\(UUID().uuidString)", directoryHint: .isDirectory)
        let target = folder.appending(path: source.lastPathComponent)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try FileManager.default.copyItem(at: source, to: target)
            return target
        } catch {
            return nil
        }
    }

    /// What the return's screen shows over itself at launch, once.
    static func caseSheet() -> ReturnsCaseSheet? {
        guard !caseApplied, caseID != nil, show == "edit" else { return nil }
        caseApplied = true
        return .edit
    }

    /// The print question as the server's `returns.recently_printed` makes it, once.
    static func askAgain() -> (String, String)? {
        guard !caseApplied, caseID != nil, show == "ask-again" else { return nil }
        caseApplied = true
        return (L10n.Returns.Print.againPrintedTitle, L10n.Returns.Print.printedMinutesAgo(count: 4))
    }
}
#endif
