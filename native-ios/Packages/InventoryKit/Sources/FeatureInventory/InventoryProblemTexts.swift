import AppCore
import Foundation

/// The reasons the inventory area gives texts for (docs/thuis/README.md, "Strings").
public enum InventoryReasons {
    /// Every `<module>.<reason>` the inventory area owns: inventory's own and recognition's.
    public static let all: Set<String> = [
        "inventory.sync_restart",
        "recognize.not_configured",
        "recognize.busy",
        "recognize.not_working",
        "recognize.timeout",
        "recognize.too_many",
    ]
}
