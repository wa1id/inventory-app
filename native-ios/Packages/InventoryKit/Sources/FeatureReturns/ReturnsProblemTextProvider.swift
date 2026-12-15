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
        case "returns.shop_name_invalid": return T.shopNameInvalid
        case "returns.too_long":
            guard let max = params["max"] else { return nil }
            return T.tooLong(max: max)
        case "returns.tracking_invalid": return T.trackingInvalid
        case "returns.currency_invalid": return T.currencyInvalid
        case "returns.amount_negative": return T.amountNegative
        case "returns.amount_not_positive": return T.amountNotPositive
        case "returns.amount_too_large": return T.amountTooLarge
        case "returns.days_out_of_range":
            return T.daysOutOfRange(min: params["min"] ?? "1", max: params["max"] ?? "365")
        case "returns.day_in_future": return T.dayInFuture
        case "returns.set_and_cleared": return T.setAndCleared
        case "returns.currency_fixed": return T.currencyFixed
        case "returns.owner_invalid": return T.ownerInvalid
        case "returns.personal_owner": return T.personalOwner
        case "returns.owner_admin_only": return T.ownerAdminOnly
        case "returns.not_dropped_off": return T.notDroppedOff
        case "returns.not_refunded": return T.notRefunded
        case "returns.list_restart": return T.listRestart
        case "returns.receipt_missing": return T.receiptMissing
        case "returns.receipt_other_space": return T.receiptOtherSpace
        case "returns.receipt_type": return T.receiptType
        case "returns.receipt_in_use": return T.receiptInUse
        case "returns.shop_exists": return T.shopExists
        case "returns.shop_changed": return T.shopChanged
        case "returns.template_needs_shop": return T.templateNeedsShop
        case "returns.already_refunded": return T.alreadyRefunded
        case "returns.already_dropped_off": return T.alreadyDroppedOff
        case "returns.already_disputed": return T.alreadyDisputed
        case "returns.drop_off_first": return T.dropOffFirst
        case "returns.cancelled": return T.cancelled
        case "returns.still_open": return T.stillOpen
        case "returns.not_allowed": return T.notAllowed
        case "returns.not_deleted": return T.notDeleted
        case "returns.closed": return T.closed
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
