import AppCore
import CryptoKit
@testable import FeatureInventory
import Foundation
import InventoryCore
import InventoryNetwork
import Testing
import ThuisAPI

/// migration.md: the legacy database is read through a migrated copy and mapped to bundles.
@Suite struct FeatureInventoryImportTests {
    typealias F = FeatureInventoryFixtures

    /// A private copy of a fixture database, as a phone would hold it.
    func legacyFile(_ name: String) throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appending(path: "legacy-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let file = folder.appending(path: "inventory.db")
        try FileManager.default.copyItem(at: try F.url(name, "db"), to: file)
        return file
    }

    func digest(_ url: URL) -> String? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        return SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    @Test func aVersion5DatabaseIsReadThroughAMigratedCopyAndLeftUnchanged() async throws {
        let file = try legacyFile("legacy-v5")
        let before = ["", "-wal", "-shm"].map { digest(URL(filePath: file.path + $0)) }
        let snapshot = try await LegacyInventorySnapshot.read(file: file)
        let after = ["", "-wal", "-shm"].map { digest(URL(filePath: file.path + $0)) }
        #expect(before == after)
        let counts = snapshot.counts
        #expect(counts.places == 2)
        #expect(counts.containers == 3)
        #expect(counts.items == 5)
        #expect(counts.photos == 3)
        #expect(snapshot.photoFiles["ph-drill"]?.thumb?.hasSuffix("7f3c-thumb.webp") == true)
    }

    @Test func theDumpMapsToOneBundleWithTheDropZoneIdsAndEveryTag() async throws {
        let snapshot = try await LegacyInventorySnapshot.read(file: try legacyFile("legacy-v7"))
        let bundles = InventoryImportBundles.make(from: snapshot.dump, spaceID: F.house)
        #expect(bundles.count == 1)
        let bundle = try #require(bundles.first)
        #expect(bundle.format == 1)
        #expect(bundle.spaceId == F.house)
        #expect(bundle.places?.contains { $0.id == DropZone.spaceId && $0.kind == .system } == true)
        #expect(bundle.containers?.contains { $0.id == DropZone.containerId && $0.placeId == DropZone.spaceId } == true)
        #expect(bundle.tags?.count == snapshot.dump.tags.count)
        #expect(bundle.items?.count == 5)
        let first = try #require(snapshot.dump.items.first)
        let mapped = try #require(bundle.items?.first { $0.id == first.id })
        #expect(mapped.createdAt == Date(timeIntervalSince1970: Double(first.createdAt) / 1000))
        #expect(mapped.quantity == Int64(first.quantity))
    }

    @Test func theBundleGoesOutSnakeCasedWithRFC3339Times() async throws {
        let snapshot = try await LegacyInventorySnapshot.read(file: try legacyFile("legacy-v7"))
        let bundle = try #require(InventoryImportBundles.make(from: snapshot.dump, spaceID: F.house).first)
        let transport = FeatureInventoryTransport(["inventory_import_create": [.failure]])
        let client = ThuisClientFactory.make(config: F.config, session: FeatureInventoryFixedToken(), appVersion: "0.3.0", transport: transport)
        _ = try? await client.inventoryImportCreate(body: .json(bundle))
        let sent = try #require(transport.sent("inventory_import_create").first)
        let object = try #require(try JSONSerialization.jsonObject(with: sent.body) as? [String: Any])
        #expect(object["space_id"] as? String == F.house)
        #expect(object["item_tags"] != nil)
        let item = try #require((object["items"] as? [[String: Any]])?.first)
        #expect(item["container_id"] != nil)
        #expect(item["search_text"] == nil)
        let created = try #require(item["created_at"] as? String)
        #expect(created.contains("T") && created.hasSuffix("Z"))
    }

    @Test func aLargeDumpIsSplitByPlaceWithItsTagsRepeated() async throws {
        let snapshot = try await LegacyInventorySnapshot.read(file: try legacyFile("legacy-v7"))
        let bundles = InventoryImportBundles.make(from: snapshot.dump, spaceID: F.house, maxRows: 8)
        #expect(bundles.count > 1)
        var seenPlaces = Set<String>()
        for bundle in bundles {
            let tagIDs = Set((bundle.tags ?? []).map(\.id))
            for link in bundle.itemTags ?? [] { #expect(tagIDs.contains(link.tagId)) }
            // Parents first: a container's place is in this bundle or an earlier one.
            seenPlaces.formUnion((bundle.places ?? []).map(\.id))
            for container in bundle.containers ?? [] { #expect(seenPlaces.contains(container.placeId)) }
        }
        let items = bundles.flatMap { $0.items ?? [] }.map(\.id)
        #expect(Set(items) == Set(snapshot.dump.items.map(\.id)))
        #expect(items.count == snapshot.dump.items.count)
    }

    /// The server counts build 18's drop zone (a place and a box on every phone) as `unchanged`:
    /// a first import must not say "2 things were already in Thuis" because of it.
    @Test func theReportLeavesBuild18sDropZoneOutOfAlreadyInThuis() async throws {
        let snapshot = try await LegacyInventorySnapshot.read(file: try legacyFile("legacy-v7"))
        let bundle = try #require(InventoryImportBundles.make(from: snapshot.dump, spaceID: F.house).first)
        func tally(created: Int64 = 0, unchanged: Int64 = 0, updated: Int64 = 0) -> Components.Schemas.InventoryImportTally {
            .init(created: created, restored: 0, skipped: 0, unchanged: unchanged, updated: updated)
        }
        func report(places: Components.Schemas.InventoryImportTally, containers: Components.Schemas.InventoryImportTally,
                    items: Components.Schemas.InventoryImportTally) -> Components.Schemas.InventoryImportReport {
            .init(
                counts: .init(containers: containers, itemTags: tally(), items: items, photos: tally(), places: places,
                              qrBindings: tally(), tags: tally()),
                photosAwaitingContent: [], shortCodesChanged: [], skipped: [], spaceId: F.house
            )
        }
        // A first import: the person's 2 places, 3 boxes and 5 items are new, the zone is "unchanged".
        var first = InventoryImportSummary()
        first.add(report(places: tally(created: 2, unchanged: 1), containers: tally(created: 3, unchanged: 1),
                         items: tally(created: 5)), names: [:], sent: bundle)
        #expect(first.created == .init(places: 2, containers: 3, items: 5))
        #expect(first.unchanged == .init())
        // Again (Try again, or a paired phone after import-household): only their own rows count.
        var again = InventoryImportSummary()
        again.add(report(places: tally(unchanged: 3), containers: tally(unchanged: 4), items: tally(unchanged: 5)),
                  names: [:], sent: bundle)
        #expect(again.unchanged == .init(places: 2, containers: 3, items: 5))
    }
}

/// Photo suggestions through the server (inventory.md, "Photo suggestions").
@Suite struct FeatureInventoryRecognitionTests {
    typealias F = FeatureInventoryFixtures

    @Test func notConfiguredSendsNoPhoto() async throws {
        let transport = FeatureInventoryTransport(["recognize_status_get": [.fixture("recognize_status_get.off")]])
        let client = ThuisClientFactory.make(config: F.config, session: FeatureInventoryFixedToken(), appVersion: "0.3.0", transport: transport)
        let recognition = InventoryRecognitionClient(client: client, language: "nl")
        let photo = FileManager.default.temporaryDirectory.appending(path: "rec-\(UUID().uuidString).jpg")
        try Data([0xFF, 0xD8, 0xFF]).write(to: photo)
        #expect(await recognition.recognize(imageAt: photo) == .failed(.notConfigured))
        #expect(transport.sent("recognize_suggestion_create").isEmpty)
        #expect(await recognition.isAvailable() == false)
        #expect(transport.sent("recognize_status_get").count == 1)
    }

    @Test func refusalsKeepTheirReason() async throws {
        let transport = FeatureInventoryTransport([
            "recognize_status_get": [.ok(#"{"available":true,"max_image_bytes":5242880,"accepted_types":["image/webp"]}"#)],
            "recognize_suggestion_create": [.problem(.serviceUnavailable, try F.text("recognize_suggestion_create.not_configured"))],
        ])
        let client = ThuisClientFactory.make(config: F.config, session: FeatureInventoryFixedToken(), appVersion: "0.3.0", transport: transport)
        let recognition = InventoryRecognitionClient(client: client, language: "en")
        let photo = FileManager.default.temporaryDirectory.appending(path: "rec-\(UUID().uuidString).webp")
        try Data([0x52, 0x49, 0x46, 0x46, 0, 0, 0, 0, 0x57, 0x45, 0x42, 0x50]).write(to: photo)
        #expect(await recognition.recognize(imageAt: photo, nameHint: "drill") == .failed(.notConfigured))
        #expect(await recognition.lastReason == "recognize.not_configured")
        let sent = try #require(transport.sent("recognize_suggestion_create").first)
        #expect(sent.request.headerFields[.contentType] == "image/webp")
        #expect(URLComponents(string: sent.request.path ?? "")?.queryItems?.contains(URLQueryItem(name: "name_hint", value: "drill")) == true)
    }
}

/// Every reason inventory owns has words, in English and Dutch, and the registry claims each once.
@Suite struct FeatureInventoryTextsTests {
    @Test func everyReasonHasText() {
        let provider = InventoryProblemTextProvider()
        for reason in InventoryReasons.all {
            let problem = ThuisProblem(status: 422, code: .invalid, reason: reason, detail: "server words")
            let text = provider.text(for: problem)
            #expect(text?.isEmpty == false, "\(reason)")
            #expect(text != "server words")
        }
        let texts = ProblemTexts.thuis(language: "en")
        texts.register(provider)
        #expect(texts.overlappingReasons.isEmpty)
        #expect(texts.claimedReasons == InventoryReasons.all)
    }

    @Test func refusalsDescribeThemselves() {
        let refusal = InventoryRefusal(problem: ThuisProblem(status: 409, code: .conflict), text: "The drop zone can’t be changed.")
        let copy = describeError(refusal, context: .save)
        #expect(copy.body == "The drop zone can’t be changed.")
        #expect(describeError(InventoryOffline(), context: .save).kind == .offline)
    }
}
