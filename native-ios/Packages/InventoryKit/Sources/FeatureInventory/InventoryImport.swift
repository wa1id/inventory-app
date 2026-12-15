import AppCore
import Foundation
import GRDB
import InventoryCore
import InventoryNetwork
import InventoryServices
import InventoryStorage
import ThuisAPI

// The import offer (docs/thuis/migration.md): what build 18 left on the phone goes to Thuis.
// Nothing on the phone is written: the legacy database is copied to a private folder, the copy is
// migrated and read, and the copy is deleted.

/// What the legacy database holds, read from a migrated copy.
public struct LegacyInventorySnapshot: Sendable {
    public var dump: HouseholdDump
    /// Each photo's stored full and thumbnail URIs, by photo id.
    public var photoFiles: [String: (full: String, thumb: String?)]

    public init(dump: HouseholdDump, photoFiles: [String: (full: String, thumb: String?)]) {
        self.dump = dump
        self.photoFiles = photoFiles
    }

    /// The counts the offer shows: user places and boxes (not the drop zone), items, photos.
    public var counts: (places: Int, containers: Int, items: Int, photos: Int) {
        (
            dump.spaces.filter { $0.kind != "system" }.count,
            dump.containers.filter { $0.kind != "system" }.count,
            dump.items.count,
            dump.photos.count
        )
    }

    public var isEmpty: Bool { dump.items.isEmpty && counts.places == 0 && counts.containers == 0 }

    /// Reads `file` (and its `-wal` and `-shm`) through a migrated copy in `scratch`, which is
    /// deleted afterwards. The original files are only read.
    public static func read(file: URL, scratch: URL = FileManager.default.temporaryDirectory) async throws -> LegacyInventorySnapshot {
        let folder = scratch.appending(path: "legacy-import-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let copy = folder.appending(path: file.lastPathComponent, directoryHint: .notDirectory)
        for suffix in ["", "-wal", "-shm"] {
            let source = URL(filePath: file.path + suffix)
            guard FileManager.default.fileExists(atPath: source.path) else { continue }
            try FileManager.default.copyItem(at: source, to: URL(filePath: copy.path + suffix))
        }
        let store = try DatabaseStore(path: copy.path)
        _ = try await store.migrate()
        let dump = try await HouseholdDumpCollector.collectHouseholdDump(from: store)
        let files = try await store.queue.read { db in
            var files: [String: (full: String, thumb: String?)] = [:]
            for row in try Row.fetchAll(db, sql: "SELECT id, uri, thumb_uri FROM item_photos") {
                files[row["id"]] = (row["uri"], row["thumb_uri"])
            }
            return files
        }
        try store.queue.close()
        return LegacyInventorySnapshot(dump: dump, photoFiles: files)
    }
}

/// Build 18's dump as the server's import bundles (migration.md, step 3).
public enum InventoryImportBundles {
    public static let maxRows = 20_000
    public static let maxBytes = 16 * 1024 * 1024

    static func date(_ millis: Int64) -> Date {
        Date(timeIntervalSince1970: Double(millis) / 1000)
    }

    static func kind(_ kind: RecordKind) -> Components.Schemas.InventoryImportKind {
        kind == "system" ? .system : .normal
    }

    /// The bundles for `spaceID`, in the order to send them: one when the dump fits, else split by
    /// place (parents first), each with every tag its item tags use.
    public static func make(
        from dump: HouseholdDump,
        spaceID: String,
        maxRows: Int = maxRows,
        maxBytes: Int = maxBytes
    ) -> [Components.Schemas.InventoryImportBundle] {
        let whole = bundle(spaceID: spaceID, groups: groups(dump), tags: dump.tags, everyTag: true)
        if rowCount(whole) <= maxRows, encodedSize(whole) <= maxBytes { return [whole] }
        var bundles: [Components.Schemas.InventoryImportBundle] = []
        var current: [Group] = []
        func flush() {
            guard !current.isEmpty else { return }
            bundles.append(bundle(spaceID: spaceID, groups: current, tags: dump.tags))
            current = []
        }
        for group in groups(dump).flatMap({ $0.split(maxRows: maxRows / 2) }) {
            let candidate = bundle(spaceID: spaceID, groups: current + [group], tags: dump.tags)
            if !current.isEmpty, rowCount(candidate) > maxRows || encodedSize(candidate) > maxBytes {
                flush()
            }
            current.append(group)
        }
        flush()
        return bundles
    }

    /// One place's rows (or a part of them: then the place row rides in the first part).
    struct Group {
        var places: [HouseholdDump.SpaceRow]
        var containers: [HouseholdDump.ContainerRow]
        var items: [HouseholdDump.ItemRow]
        var itemTags: [HouseholdDump.ItemTagRow]
        var qrBindings: [QrBinding]
        var photos: [HouseholdDump.PhotoRow]

        var rows: Int { places.count + containers.count + items.count + itemTags.count + qrBindings.count + photos.count }

        /// Splits a place too large for one bundle by container, keeping each container whole.
        func split(maxRows: Int) -> [Group] {
            guard rows > maxRows, containers.count > 1 else { return [self] }
            var parts: [Group] = []
            var part = Group(places: places, containers: [], items: [], itemTags: [], qrBindings: [], photos: [])
            for container in containers {
                let items = self.items.filter { $0.containerId == container.id }
                let ids = Set(items.map(\.id))
                let piece = Group(
                    places: [], containers: [container], items: items,
                    itemTags: itemTags.filter { ids.contains($0.itemId) },
                    qrBindings: qrBindings.filter { $0.containerId == container.id },
                    photos: photos.filter { ids.contains($0.itemId) }
                )
                if part.rows + piece.rows > maxRows, !part.containers.isEmpty {
                    parts.append(part)
                    part = Group(places: [], containers: [], items: [], itemTags: [], qrBindings: [], photos: [])
                }
                part.containers += piece.containers
                part.items += piece.items
                part.itemTags += piece.itemTags
                part.qrBindings += piece.qrBindings
                part.photos += piece.photos
            }
            parts.append(part)
            return parts
        }
    }

    /// Every place with what is in it, places in the dump's order; rows whose place is unknown go
    /// with the first group (the server reports them as `parent_missing`).
    static func groups(_ dump: HouseholdDump) -> [Group] {
        var containersByPlace: [String: [HouseholdDump.ContainerRow]] = [:]
        for container in dump.containers { containersByPlace[container.spaceId, default: []].append(container) }
        var itemsByContainer: [String: [HouseholdDump.ItemRow]] = [:]
        for item in dump.items { itemsByContainer[item.containerId, default: []].append(item) }
        var tagsByItem: [String: [HouseholdDump.ItemTagRow]] = [:]
        for link in dump.itemTags { tagsByItem[link.itemId, default: []].append(link) }
        var photosByItem: [String: [HouseholdDump.PhotoRow]] = [:]
        for photo in dump.photos { photosByItem[photo.itemId, default: []].append(photo) }
        var qrByContainer: [String: [QrBinding]] = [:]
        for binding in dump.qrBindings { qrByContainer[binding.containerId, default: []].append(binding) }

        var placed = Set<String>()
        var groups: [Group] = dump.spaces.map { place in
            let containers = containersByPlace[place.id] ?? []
            let items = containers.flatMap { itemsByContainer[$0.id] ?? [] }
            placed.formUnion(containers.map(\.id))
            return Group(
                places: [place], containers: containers, items: items,
                itemTags: items.flatMap { tagsByItem[$0.id] ?? [] },
                qrBindings: containers.flatMap { qrByContainer[$0.id] ?? [] },
                photos: items.flatMap { photosByItem[$0.id] ?? [] }
            )
        }
        let orphanContainers = dump.containers.filter { !placed.contains($0.id) }
        let knownContainers = Set(dump.containers.map(\.id))
        let orphanItems = orphanContainers.flatMap { itemsByContainer[$0.id] ?? [] }
            + dump.items.filter { !knownContainers.contains($0.containerId) }
        if !orphanContainers.isEmpty || !orphanItems.isEmpty {
            groups.append(Group(
                places: [], containers: orphanContainers, items: orphanItems,
                itemTags: orphanItems.flatMap { tagsByItem[$0.id] ?? [] },
                qrBindings: orphanContainers.flatMap { qrByContainer[$0.id] ?? [] },
                photos: orphanItems.flatMap { photosByItem[$0.id] ?? [] }
            ))
        }
        return groups
    }

    /// - Parameter everyTag: the whole dump in one bundle keeps every tag; a part has the tags
    ///   its item tags use (a bundle's item tags may only refer to its own tags).
    static func bundle(spaceID: String, groups: [Group], tags: [Tag], everyTag: Bool = false) -> Components.Schemas.InventoryImportBundle {
        let itemTags = groups.flatMap(\.itemTags)
        let usedTags = Set(itemTags.map(\.tagId))
        let bundleTags = everyTag ? tags : tags.filter { usedTags.contains($0.id) }
        return Components.Schemas.InventoryImportBundle(
            containers: groups.flatMap(\.containers).map { row in
                .init(
                    createdAt: date(row.createdAt), id: row.id, kind: kind(row.kind), name: row.name,
                    placeId: row.spaceId, shortCode: row.shortCode, updatedAt: date(row.updatedAt),
                    visualType: row.visualType.rawValue
                )
            },
            format: 1,
            itemTags: itemTags.map { .init(itemId: $0.itemId, tagId: $0.tagId) },
            items: groups.flatMap(\.items).map { row in
                .init(
                    category: row.category, containerId: row.containerId, createdAt: date(row.createdAt), id: row.id,
                    name: row.name, notes: row.notes, quantity: Int64(row.quantity), updatedAt: date(row.updatedAt)
                )
            },
            photos: groups.flatMap(\.photos).map { row in
                .init(
                    byteSize: row.byteSize.map { Int64($0) }, createdAt: date(row.createdAt),
                    height: row.height.map { Int64($0) }, id: row.id, itemId: row.itemId,
                    width: row.width.map { Int64($0) }
                )
            },
            places: groups.flatMap(\.places).map { row in
                .init(
                    color: row.color, createdAt: date(row.createdAt), icon: row.icon, id: row.id,
                    kind: kind(row.kind), name: row.name, updatedAt: date(row.updatedAt)
                )
            },
            qrBindings: groups.flatMap(\.qrBindings).map { row in
                .init(
                    containerId: row.containerId, createdAt: date(row.createdAt), id: row.id, token: row.token,
                    updatedAt: date(row.updatedAt)
                )
            },
            spaceId: spaceID,
            tags: bundleTags.map { .init(createdAt: date($0.createdAt), id: $0.id, name: $0.name, normalizedName: $0.normalizedName) }
        )
    }

    static func rowCount(_ bundle: Components.Schemas.InventoryImportBundle) -> Int {
        (bundle.places?.count ?? 0) + (bundle.containers?.count ?? 0) + (bundle.items?.count ?? 0)
            + (bundle.tags?.count ?? 0) + (bundle.itemTags?.count ?? 0) + (bundle.qrBindings?.count ?? 0)
            + (bundle.photos?.count ?? 0)
    }

    static func encodedSize(_ bundle: Components.Schemas.InventoryImportBundle) -> Int {
        (try? JSONEncoder().encode(bundle).count) ?? 0
    }
}

/// The sum of every bundle's report, and what the photo step left behind (migration.md, step 5).
public struct InventoryImportSummary: Sendable, Hashable {
    public var created = Tally()
    public var unchanged = Tally()
    public var updated = Tally()
    /// Rows not added, by reason, each with its name when the phone has one.
    public var skipped: [Components.Schemas.InventoryImportSkipReason: [String]] = [:]
    public var shortCodesChanged: [Components.Schemas.InventoryShortCodeChange] = []
    /// Photos whose file is not on this phone (`r2:` rows or missing files).
    public var photosMissing = 0
    /// Photos whose file is on this phone but cannot go (empty, damaged, too large: the server
    /// refused it, or it was never sent). The import goes on without them.
    public var photosRefused = 0
    public var photosUploaded = 0

    public struct Tally: Sendable, Hashable {
        public var places = 0
        public var containers = 0
        public var items = 0
    }

    public init() {}

    mutating func add(_ report: Components.Schemas.InventoryImportReport, names: [String: String],
                      sent bundle: Components.Schemas.InventoryImportBundle) {
        let counts = report.counts
        created.places += Int(counts.places.created + counts.places.restored)
        created.containers += Int(counts.containers.created + counts.containers.restored)
        created.items += Int(counts.items.created + counts.items.restored)
        // Every build 18 phone has a drop zone; the server maps it onto the space's own and counts
        // it `unchanged`. It is not the person's to add, so "already in Thuis" leaves it out.
        let zonePlaces = (bundle.places ?? []).count(where: { $0.kind == .system || $0.id == DropZone.spaceId })
        let zoneContainers = (bundle.containers ?? []).count(where: { $0.kind == .system || $0.id == DropZone.containerId })
        unchanged.places += max(0, Int(counts.places.unchanged) - zonePlaces)
        unchanged.containers += max(0, Int(counts.containers.unchanged) - zoneContainers)
        unchanged.items += Int(counts.items.unchanged)
        updated.places += Int(counts.places.updated)
        updated.containers += Int(counts.containers.updated)
        updated.items += Int(counts.items.updated)
        for skip in report.skipped {
            skipped[skip.reason, default: []].append(names[skip.id] ?? "")
        }
        shortCodesChanged += report.shortCodesChanged
    }
}

/// Runs the import and remembers its progress in the person's local folder, so "Try again" and a
/// relaunch re-send the same bundles and upload only the photos still missing (migration.md,
/// step 6). The done flag (`thuis.import.<user id>.done`) is set only after the photos. A photo the
/// server refuses (or one whose file is empty or too large) is counted and left out: it never
/// stops the photos after it, and "Try again" does not send it again.
public actor InventoryImporter {
    struct Progress: Codable {
        var spaceID: String
        var bundlesSent: Int
        var awaiting: [String]
        var uploaded: [String]
        /// Photos left out for good (absent in files written before this was kept).
        var refused: [String]?
    }

    private let client: Client
    private let uploader: InventoryPhotoUploader
    /// Nil when the person has no local folder: the progress is then kept for this run only.
    private let progressFile: URL?
    private let defaults: UserDefaults
    private let userID: String
    private let resolver: PhotoPathResolver

    public init(client: Client, uploader: InventoryPhotoUploader, localDirectory: URL?, userID: String,
                defaults: UserDefaults = .standard, resolver: PhotoPathResolver = PhotoPathResolver()) {
        self.client = client
        self.uploader = uploader
        progressFile = localDirectory?.appending(path: "import-progress.json", directoryHint: .notDirectory)
        self.defaults = defaults
        self.userID = userID
        self.resolver = resolver
    }

    public static func doneKey(userID: String) -> String { "thuis.import.\(userID).done" }

    public nonisolated func isDone() -> Bool {
        defaults.bool(forKey: Self.doneKey(userID: userID))
    }

    /// Whether an import was started and did not finish (cut off by a lock, a kill, the network):
    /// the next launch goes on with it (migration.md, step 4).
    public nonisolated func wasCutOff() -> Bool {
        guard let progressFile, !isDone() else { return false }
        return FileManager.default.fileExists(atPath: progressFile.path)
    }

    /// The space the cut-off import was going to.
    public nonisolated func cutOffSpace() -> String? {
        guard let progressFile, let data = try? Data(contentsOf: progressFile) else { return nil }
        return (try? JSONDecoder().decode(Progress.self, from: data))?.spaceID
    }

    /// Sends the bundles, then the photos the server waits for; returns the summed report.
    public func run(_ snapshot: LegacyInventorySnapshot, spaceID: String) async throws -> InventoryImportSummary {
        var progress = loadProgress(spaceID: spaceID)
        // Written before the first request, so a run cut off anywhere is resumed at the next launch.
        save(progress)
        var names: [String: String] = [:]
        for place in snapshot.dump.spaces { names[place.id] = place.name }
        for container in snapshot.dump.containers { names[container.id] = container.name ?? container.shortCode }
        for item in snapshot.dump.items { names[item.id] = item.name }
        var summary = InventoryImportSummary()
        // Every bundle is sent again (the import is idempotent by ids) so the report is whole.
        var awaiting: [String] = []
        for bundle in InventoryImportBundles.make(from: snapshot.dump, spaceID: spaceID) {
            let report = try await client.inventoryImportCreate(body: .json(bundle)).value { try $0.ok.body.json }
            summary.add(report, names: names, sent: bundle)
            awaiting += report.photosAwaitingContent
        }
        progress.bundlesSent += 1
        progress.awaiting = awaiting
        save(progress)
        let uploaded = Set(progress.uploaded)
        var refused = Set(progress.refused ?? [])
        for photoID in awaiting where !uploaded.contains(photoID) {
            if refused.contains(photoID) {
                summary.photosRefused += 1
                continue
            }
            guard let files = snapshot.photoFiles[photoID], let full = resolver.resolve(files.full),
                  let data = try? Data(contentsOf: full)
            else {
                summary.photosMissing += 1
                continue
            }
            do {
                // The server's limit, and an empty file (build 18 could leave one): never sent.
                guard !data.isEmpty, data.count <= InventoryPhotoUploader.maxFullBytes else { throw PhotoLeftOut() }
                _ = try await uploader.putContent(photoID: photoID, full: data)
            } catch let problem as ThuisProblem where problem.code == .conflict && problem.reason == nil {
                // The photo has its picture already (an earlier attempt whose answer was lost).
            } catch let error where Self.leavesPhotoOut(error) {
                refused.insert(photoID)
                progress.refused = refused.sorted()
                summary.photosRefused += 1
                save(progress)
                continue
            }
            // Build 18's earliest photos have no thumbnail (or lost it): make one, so lists in
            // Thuis never load the full picture. A thumbnail the server refuses is left out.
            let ownThumb = files.thumb.flatMap { resolver.resolve($0) }.flatMap { try? Data(contentsOf: $0) }
            if let thumbData = ownThumb ?? (try? ImageStore.thumbnail(of: data)),
               !thumbData.isEmpty, thumbData.count <= InventoryPhotoUploader.maxThumbnailBytes {
                do {
                    _ = try await uploader.putThumbnail(photoID: photoID, thumbnail: thumbData)
                } catch let error where Self.leavesPhotoOut(error) {}
            }
            progress.uploaded.append(photoID)
            summary.photosUploaded += 1
            save(progress)
        }
        defaults.set(true, forKey: Self.doneKey(userID: userID))
        if let progressFile { try? FileManager.default.removeItem(at: progressFile) }
        return summary
    }

    /// A photo that cannot go, never sent.
    struct PhotoLeftOut: Error {}

    /// Whether `error` is about the photo itself (its bytes, its row), so the import goes on
    /// without it. Offline, signed out (401) or the server busy (429, 5xx) stop the run instead:
    /// "Try again" sends it then.
    static func leavesPhotoOut(_ error: any Error) -> Bool {
        if error is PhotoLeftOut { return true }
        guard let problem = error as? ThuisProblem else { return false }
        return InventoryDraftSender.judges(problem)
    }

    private func loadProgress(spaceID: String) -> Progress {
        if let progressFile, let data = try? Data(contentsOf: progressFile),
           let progress = try? JSONDecoder().decode(Progress.self, from: data),
           progress.spaceID == spaceID {
            return progress
        }
        return Progress(spaceID: spaceID, bundlesSent: 0, awaiting: [], uploaded: [], refused: [])
    }

    private func save(_ progress: Progress) {
        guard let progressFile else { return }
        try? FileManager.default.createDirectory(at: progressFile.deletingLastPathComponent(), withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(progress) { try? data.write(to: progressFile, options: .atomic) }
    }
}
