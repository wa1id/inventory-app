import AppCore
import Foundation
import InventoryStrings

/// The reasons the inventory area gives texts for (docs/thuis/README.md, "Strings").
///
/// Most inventory refusals carry no reason (the drop zone's rules, 20 photos, "restore the
/// container first", a photo that already has a picture are plain 409 `conflict`): inventory's
/// screens prevent them, and word the rest per operation (inventory.md, "Refusals").
/// `Tests/FeatureInventoryTests/Fixtures/reasons.txt` is what the server sends; a test keeps the
/// two equal.
public enum InventoryReasons {
    /// Every `<module>.<reason>` the inventory area owns: inventory's own and recognition's.
    public static let all: Set<String> = [
        "inventory.key_invalid",
        "inventory.key_reused",
        "inventory.sync_restart",
        "recognize.not_configured",
        "recognize.busy",
        "recognize.not_working",
        "recognize.timeout",
        "recognize.too_many",
        "recognize.photo_too_large",
        "recognize.photo_type",
        "recognize.photo_empty",
        "recognize.photo_cut_off",
        "recognize.hint_too_long",
    ]
}

/// The words for inventory's and recognition's reasons, in the app's language.
public struct InventoryProblemTextProvider: ProblemTextProvider {
    public init() {}

    public var reasons: Set<String> { InventoryReasons.all }

    public func text(for problem: ThuisProblem) -> String? {
        switch problem.reason {
        case "inventory.key_invalid", "inventory.key_reused": L10n.Inventory.Problems.keyReused
        case "inventory.sync_restart": L10n.Inventory.Problems.syncRestart
        case "recognize.not_configured": L10n.Inventory.Problems.Recognize.notConfigured
        case "recognize.busy": L10n.Inventory.Problems.Recognize.busy
        case "recognize.not_working": L10n.Inventory.Problems.Recognize.notWorking
        case "recognize.timeout": L10n.Inventory.Problems.Recognize.timeout
        case "recognize.too_many": L10n.Inventory.Problems.Recognize.tooMany
        case "recognize.photo_too_large": L10n.Inventory.Problems.Recognize.photoTooLarge
        case "recognize.photo_type": L10n.Inventory.Problems.Recognize.photoType
        case "recognize.photo_empty": L10n.Inventory.Problems.Recognize.photoEmpty
        case "recognize.photo_cut_off": L10n.Inventory.Problems.Recognize.photoCutOff
        case "recognize.hint_too_long": L10n.Inventory.Problems.Recognize.hintTooLong
        default: nil
        }
    }
}
