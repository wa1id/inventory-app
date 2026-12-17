import AppCore
import Foundation
import InventoryStrings

/// Returns' words for its server reasons (docs/thuis/README.md, "Strings"): exactly
/// ``ReturnsReasons/all``, each from `L10n.Returns.Problems`, with the params the server sends.
public struct ReturnsProblemTextProvider: ProblemTextProvider {
    public init() {}

    public var reasons: Set<String> { ReturnsReasons.all }

    public func text(for problem: ThuisProblem) -> String? {
        guard let reason = problem.reason else { return nil }
        typealias T = L10n.Returns.Problems
        let params = problem.params
        switch reason {
        case "returns.title_invalid": return T.titleInvalid
        case "returns.name_invalid": return T.nameInvalid
        case "returns.too_long":
            guard let max = params["max"] else { return nil }
            return T.tooLong(max: max)
        case "returns.amount_negative": return T.amountNegative
        case "returns.set_and_cleared": return T.setAndCleared
        case "returns.not_deleted": return T.notDeleted
        case "returns.list_restart": return T.listRestart
        case "returns.no_label": return T.noLabel
        case "returns.label_changed": return T.labelChanged
        case "returns.print_in_progress": return T.printInProgress
        case "returns.recently_printed":
            // The print step asks instead (ReturnsPrinter); this is for anywhere else.
            guard problem.params["minutes"] != nil else { return T.recentlyPrinted }
            return ReturnsPrinter.question(for: problem).detail
        case "returns.copies":
            return T.copies(min: params["min"] ?? "1", max: params["max"] ?? "5")
        case "returns.print_key": return T.printKey
        case "returns.print_key_reused", "printing.key_reused": return T.printKeyReused
        case "printing.no_printer": return T.noPrinter
        case "printing.not_cancellable":
            switch params["status"] {
            case "sent": return T.notCancellableSent
            case "printed": return T.notCancellablePrinted
            case "failed": return T.notCancellableFailed
            case "expired": return T.notCancellableExpired
            case "cancelled": return T.notCancellableCancelled
            default: return T.notCancellable
            }
        default: return nil
        }
    }

    /// Adds the provider to `texts` once (the app's feature and the share extension both call it).
    public static func register(in texts: ProblemTexts) {
        guard texts.claimedReasons.isDisjoint(with: ReturnsReasons.all) else { return }
        texts.register(ReturnsProblemTextProvider())
    }
}
