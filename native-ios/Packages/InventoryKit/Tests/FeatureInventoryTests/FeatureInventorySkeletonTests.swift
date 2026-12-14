import AppCore
import FeatureInventory
import Testing

@Suite struct FeatureInventorySkeletonTests {
    @Test func cacheSchemaRegisters() throws {
        let cache = try ThuisCache.inMemory(schemas: [InventoryCacheSchema.self])
        #expect(InventoryCacheSchema.area == "inventory")
        _ = cache
    }

    @Test func reasonsAreModulePrefixed() {
        #expect(InventoryReasons.all.allSatisfy { $0.hasPrefix("inventory.") || $0.hasPrefix("recognize.") })
    }
}
