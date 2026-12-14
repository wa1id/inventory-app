import FeatureInventory
import Foundation
import SwiftUI

/// Server photos (`thuis-file://<file id>?sha256=…`, docs/thuis/inventory.md "Photos"): the file
/// from `Library/Caches/Thuis/photos/`, downloaded once when it is not there yet. Thumbnails and the
/// photo viewer ask this after the stored-URI resolver, which only knows this phone's own files.
struct InventoryPhotoSource: Sendable {
    let files: InventoryPhotoFiles

    func url(for uri: String) async -> URL? {
        guard let ref = InventoryPhotoRef(uri: uri) else { return nil }
        if let cached = files.cachedURL(for: ref) { return cached }
        return await files.file(for: ref)
    }
}

extension EnvironmentValues {
    /// Set by the Inventory tab in Thuis; nil in previews and build 18's tests.
    @Entry var inventoryPhotoSource: InventoryPhotoSource?
}
