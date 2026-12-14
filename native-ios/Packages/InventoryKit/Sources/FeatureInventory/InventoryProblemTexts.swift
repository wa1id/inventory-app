import AppCore
import Foundation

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
