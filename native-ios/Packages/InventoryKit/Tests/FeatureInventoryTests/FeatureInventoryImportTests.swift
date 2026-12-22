import AppCore
import CoreGraphics
import CryptoKit
@testable import FeatureInventory
import Foundation
import ImageIO
import InventoryCore
import InventoryNetwork
import InventoryStorage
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

    /// A plain 800 x 600 JPEG, as build 18's earliest photos were.
    func jpeg() throws -> Data {
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let context = try #require(CGContext(data: nil, width: 800, height: 600, bitsPerComponent: 8, bytesPerRow: 0,
                                             space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(red: 0.2, green: 0.5, blue: 0.8, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 800, height: 600))
        let image = try #require(context.makeImage())
        let data = NSMutableData()
        let destination = try #require(CGImageDestinationCreateWithData(data, "public.jpeg" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        #expect(CGImageDestinationFinalize(destination))
        return data as Data
    }

    /// migration.md step 4: each photo goes up with its picture and a 320 px thumbnail. Build
    /// 18's earliest photos have no thumbnail file, so the import makes one; a photo whose file
    /// is gone is counted for the report.
    @Test func anImportedPhotoWithoutAThumbnailGetsOneMade() async throws {
        let read = try await LegacyInventorySnapshot.read(file: try legacyFile("legacy-v7"))
        let root = FileManager.default.temporaryDirectory.appending(path: "import-\(UUID().uuidString)", directoryHint: .isDirectory)
        let documents = root.appending(path: "Documents", directoryHint: .isDirectory)
        let photos = documents.appending(path: "item-photos", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: photos, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        // snap.jpg is on the phone without a thumbnail; drill.webp is gone.
        try jpeg().write(to: photos.appending(path: "snap.jpg"))
        // Stored as build 18 wrote them: the absolute path of an older container.
        let old = "file:///var/mobile/Containers/Data/Application/0A1B2C3D/Documents/item-photos/"
        var files = read.photoFiles
        for (id, file) in files {
            files[id] = (file.full.replacingOccurrences(of: "file:///photos/", with: old),
                         file.thumb?.replacingOccurrences(of: "file:///photos/", with: old))
        }
        let snapshot = LegacyInventorySnapshot(dump: read.dump, photoFiles: files)
        let tally = #"{"created":0,"restored":0,"skipped":0,"unchanged":0,"updated":0}"#
        let kinds = ["containers", "item_tags", "items", "photos", "places", "qr_bindings", "tags"]
        let counts = kinds.map { "\"\($0)\":\(tally)" }.joined(separator: ",")
        let awaiting = read.dump.photos.map { "\"\($0.id)\"" }.joined(separator: ",")
        let report = #"{"counts":{\#(counts)},"photos_awaiting_content":[\#(awaiting)],"short_codes_changed":[],"skipped":[],"space_id":"\#(F.personal)"}"#
        let transport = FeatureInventoryTransport([
            "inventory_import_create": [.ok(report)],
            "inventory_photo_content_put": [.fixture("inventory_photo_thumbnail_put.ok")],
            "inventory_photo_thumbnail_put": [.fixture("inventory_photo_thumbnail_put.ok")],
        ])
        let client = ThuisClientFactory.make(config: F.config, session: FeatureInventoryFixedToken(), appVersion: "0.3.0", transport: transport)
        let suite = "import-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let importer = InventoryImporter(
            client: client, uploader: InventoryPhotoUploader(client: client, files: nil), localDirectory: root, userID: "person",
            defaults: defaults, resolver: PhotoPathResolver(documents: documents, caches: root.appending(path: "Caches"))
        )
        let summary = try await importer.run(snapshot, spaceID: F.personal)
        #expect(summary.photosUploaded == 1)
        #expect(summary.photosMissing == 1)
        #expect(transport.sent("inventory_photo_content_put").count == 1)
        let thumb = try #require(transport.sent("inventory_photo_thumbnail_put").first)
        #expect(thumb.request.path?.contains("3d42ce7f-197a-444c-a8bf-ed37fb566351") == true)
        let source = try #require(CGImageSourceCreateWithData(thumb.body as CFData, nil))
        let properties = try #require(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
        #expect(properties[kCGImagePropertyPixelWidth] as? Int == 320)
        #expect(properties[kCGImagePropertyPixelHeight] as? Int == 240)
        #expect(importer.isDone())
    }
}

/// The import's photo step goes on past a photo that cannot go (DATA-5): the server refuses it,
/// or its file is empty; "Try again" does not stop at it again; a cut-off run is seen at launch.
@Suite struct FeatureInventoryImportPhotoTests {
    typealias F = FeatureInventoryFixtures

    struct Setup {
        let root: URL
        let documents: URL
        let photos: URL
        let snapshot: LegacyInventorySnapshot
        let report: String
        let defaults: UserDefaults
        let suite: String

        init() async throws {
            let read = try await LegacyInventorySnapshot.read(file: try FeatureInventoryImportTests().legacyFile("legacy-v7"))
            root = FileManager.default.temporaryDirectory.appending(path: "import-\(UUID().uuidString)", directoryHint: .isDirectory)
            documents = root.appending(path: "Documents", directoryHint: .isDirectory)
            photos = documents.appending(path: "item-photos", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: photos, withIntermediateDirectories: true)
            var files = read.photoFiles
            for (id, file) in files {
                files[id] = (file.full.replacingOccurrences(of: "file:///photos/", with: photos.absoluteString), nil)
            }
            snapshot = LegacyInventorySnapshot(dump: read.dump, photoFiles: files)
            let tally = #"{"created":0,"restored":0,"skipped":0,"unchanged":0,"updated":0}"#
            let kinds = ["containers", "item_tags", "items", "photos", "places", "qr_bindings", "tags"]
            let counts = kinds.map { "\"\($0)\":\(tally)" }.joined(separator: ",")
            let awaiting = read.dump.photos.map { "\"\($0.id)\"" }.joined(separator: ",")
            report = #"{"counts":{\#(counts)},"photos_awaiting_content":[\#(awaiting)],"short_codes_changed":[],"skipped":[],"space_id":"\#(F.personal)"}"#
            suite = "import-\(UUID().uuidString)"
            defaults = try #require(UserDefaults(suiteName: suite))
        }

        /// Every photo the dump has, by file name, in the order the server lists them.
        var fileNames: [String] {
            snapshot.dump.photos.compactMap { snapshot.photoFiles[$0.id].flatMap { URL(string: $0.full)?.lastPathComponent } }
        }

        func importer(_ transport: FeatureInventoryTransport) -> InventoryImporter {
            let client = ThuisClientFactory.make(config: F.config, session: FeatureInventoryFixedToken(), appVersion: "0.3.0", transport: transport)
            return InventoryImporter(
                client: client, uploader: InventoryPhotoUploader(client: client, files: nil), localDirectory: root, userID: "person",
                defaults: defaults, resolver: PhotoPathResolver(documents: documents, caches: root.appending(path: "Caches"))
            )
        }

        func clean() {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: root)
        }
    }

    @Test func aRefusedPhotoIsCountedAndThePhotosAfterItStillGo() async throws {
        let setup = try await Setup()
        defer { setup.clean() }
        #expect(setup.fileNames.count == 2)
        for name in setup.fileNames { try FeatureInventoryImportTests().jpeg().write(to: setup.photos.appending(path: name)) }
        let transport = FeatureInventoryTransport([
            "inventory_import_create": [.ok(setup.report)],
            "inventory_photo_content_put": [
                .problem(.unprocessableContent, F.problem(status: 422, code: "invalid")),
                .fixture("inventory_photo_thumbnail_put.ok"),
            ],
            "inventory_photo_thumbnail_put": [.fixture("inventory_photo_thumbnail_put.ok")],
        ])
        let importer = setup.importer(transport)
        let summary = try await importer.run(setup.snapshot, spaceID: F.personal)
        #expect(summary.photosRefused == 1)
        #expect(summary.photosUploaded == 1)
        #expect(transport.sent("inventory_photo_content_put").count == 2)
        #expect(importer.isDone())
        #expect(!importer.wasCutOff())
    }

    @Test func anEmptyFileIsNeverSentAndTryAgainDoesNotStopAtIt() async throws {
        let setup = try await Setup()
        defer { setup.clean() }
        let names = setup.fileNames
        try Data().write(to: setup.photos.appending(path: names[0]))
        try FeatureInventoryImportTests().jpeg().write(to: setup.photos.appending(path: names[1]))
        // The second photo's upload is cut off: the run stops and is resumable.
        let transport = FeatureInventoryTransport([
            "inventory_import_create": [.ok(setup.report)],
            "inventory_photo_content_put": [.failure],
            "inventory_photo_thumbnail_put": [.fixture("inventory_photo_thumbnail_put.ok")],
        ])
        let importer = setup.importer(transport)
        await #expect(throws: (any Error).self) { _ = try await importer.run(setup.snapshot, spaceID: F.personal) }
        #expect(transport.sent("inventory_photo_content_put").count == 1)
        #expect(importer.wasCutOff())
        #expect(importer.cutOffSpace() == F.personal)
        // Try again: the empty file is not sent, the other goes.
        transport.answer("inventory_photo_content_put", with: [.fixture("inventory_photo_thumbnail_put.ok")])
        let summary = try await importer.run(setup.snapshot, spaceID: F.personal)
        #expect(summary.photosRefused == 1)
        #expect(summary.photosUploaded == 1)
        #expect(transport.sent("inventory_photo_content_put").count == 2)
        #expect(transport.sent("inventory_photo_content_put").allSatisfy { !$0.body.isEmpty })
        #expect(importer.isDone())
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
        #expect(texts.claimedReasons == InventoryReasons.all.union(IdentityProblemTexts().reasons))
    }

    @Test func refusalsDescribeThemselves() {
        let refusal = InventoryRefusal(problem: ThuisProblem(status: 409, code: .conflict), text: "The drop zone can’t be changed.")
        let copy = describeError(refusal, context: .save)
        #expect(copy.body == "The drop zone can’t be changed.")
        #expect(describeError(InventoryOffline(), context: .save).kind == .offline)
    }
}
