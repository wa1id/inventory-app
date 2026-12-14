#if DEBUG
import Foundation
import InventoryAppModels
import InventoryServices
import InventoryStorage

/// `-demo YES -inventoryShow importOffer|settings` (screenshots, Debug only):
/// - `importOffer`: build 18's sample inventory (the previews' seed) written to a scratch
///   database in the temporary folder, and offered on the Home card as if it were this phone's;
/// - `settings`: Inventory settings opens over Account (with `-thuisShow account`).
///
/// The scratch database is never `Documents/SQLite/inventory.db`, and "Add to Thuis" sends to the
/// demo transport.
@MainActor
enum InventoryImportDemo {
    static var show: String? {
        guard ThuisDevLaunch.isDemo else { return nil }
        return UserDefaults.standard.string(forKey: "inventoryShow")
    }

    nonisolated static var folder: URL {
        FileManager.default.temporaryDirectory.appending(path: "inventory-import-demo", directoryHint: .isDirectory)
    }

    /// Where the scratch database goes (`<folder>/SQLite/inventory.db`, as `openLive` lays it out).
    nonisolated static var file: URL {
        folder.appending(path: "SQLite", directoryHint: .isDirectory).appending(path: "inventory.db")
    }

    /// Writes the sample inventory afresh.
    static func write() async {
        try? FileManager.default.removeItem(at: folder)
        guard let store = try? await DatabaseStore.openLive(documents: folder) else { return }
        let resolver = PhotoPathResolver(documents: folder, caches: folder.appending(path: "Caches", directoryHint: .isDirectory))
        let repositories = LocalRepositories(store: store, environment: AppContainerPreviewData.environment)
        _ = try? await AppContainerPreviewData.seed(repositories, photos: ImageStore(resolver: resolver))
    }
}
#endif
