import Foundation
import InventoryCore
import InventoryNetwork
import InventoryStorage
import InventoryTestSupport
import Testing
@testable import InventoryServices

// RN: src/services/household/__tests__/import.test.ts's dump checks, plus the 04 §11.2 shape it
// does not pin. Build 19's import offer reads build 18's database through this collector; the
// household import that posted the dump went with the household (inventory.md, "Retired").

private let photoId = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"

/// A fresh in-memory database migrated to v7, with the local repositories over it (RN
/// `initializeRepositories(openNodeDatabase())`).
private func freshLocal() throws -> LocalRepositories {
    let store = try DatabaseStore.inMemory()
    try store.migrate()
    return LocalRepositories(store: store)
}

/// RN `repos.spaces.create(Garage)`, a box in it, and an item.
private func seedGarage(_ local: LocalRepositories, item: ItemDraft? = nil) async throws -> (space: Space, container: Container) {
    let space = try await local.spaces.create(CreateSpaceInput(name: "Garage", icon: "🚗", color: "#5B8DEF"))
    let container = try await local.containers.create(CreateContainerInput(spaceId: space.id, visualType: .box))
    if var item {
        item.containerId = container.id
        _ = try await local.items.create(item)
    }
    return (space, container)
}

@Suite("household dump (04 §11.2)")
struct HouseholdDumpCollectorTests {
    @Test("collects local rows including system drop-zone")
    func collectsLocalRowsIncludingSystemDropZone() async throws {
        let local = try freshLocal()
        _ = try await seedGarage(local, item: ItemDraft(containerId: "", name: "Drill"))
        let dump = try await HouseholdDumpCollector.collectHouseholdDump(from: local.store)
        #expect(dump.spaces.contains { $0.id == "drop-zone-space" })
        #expect(dump.containers.contains { $0.id == "drop-zone" })
        #expect(dump.items.contains { $0.name == "Drill" })
    }

    @Test("the dump carries every row of the seven tables, NULL columns as explicit nulls, photo URIs left out")
    func dumpShape() async throws {
        let local = try freshLocal()
        let (space, container) = try await seedGarage(local)
        let item = try await local.items.create(ItemDraft(
            containerId: container.id, name: "Cable", category: "Power", tags: ["usb"],
            photo: ItemPhotoInput(id: photoId, uri: "file:///p.webp", thumbUri: "file:///p-thumb.webp")
        ))
        _ = try await local.qr.createAndBind(container.id)

        let dump = try await HouseholdDumpCollector.collectHouseholdDump(from: local.store)
        #expect(Set(dump.spaces.map(\.id)) == ["drop-zone-space", space.id])
        #expect(dump.spaces.first { $0.id == "drop-zone-space" }?.kind == .system)
        #expect(dump.containers.first { $0.id == container.id }?.name == nil)
        #expect(dump.containers.first { $0.id == "drop-zone" }?.visualType == .other)
        #expect(dump.items.map(\.id) == [item.id])
        #expect(dump.items.first?.searchText == "cable power")
        #expect(dump.tags.map(\.normalizedName) == ["usb"])
        #expect(dump.itemTags == [HouseholdDump.ItemTagRow(itemId: item.id, tagId: dump.tags[0].id)])
        #expect(dump.qrBindings.map(\.containerId) == [container.id])
        #expect(dump.photos == [HouseholdDump.PhotoRow(id: photoId, itemId: item.id, width: nil, height: nil, byteSize: nil, createdAt: item.createdAt)])

        let json = try #require(JSONValue.parse(try JSONEncoder().encode(dump)))
        let photo = try #require(json.objectValue?["photos"]?.arrayValue?.first?.objectValue)
        #expect(photo["width"] == .null)
        #expect(photo["uri"] == nil)
        let row = try #require(json.objectValue?["containers"]?.arrayValue?.first { $0.objectValue?["id"] == .string(container.id) }?.objectValue)
        #expect(row["name"] == .null)
    }
}
