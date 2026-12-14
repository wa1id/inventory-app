import AppCore
import CryptoKit
import Foundation
import OpenAPIRuntime
import ThuisAPI

/// A photo file on the server, as the screens hold it in `ItemPhoto.uri`:
/// `thuis-file://<file id>?sha256=<hex>`. The screens resolve it through
/// ``InventoryPhotoFiles`` (cached bytes, else a download).
public struct InventoryPhotoRef: Sendable, Hashable {
    public static let scheme = "thuis-file"

    public var fileID: String
    public var sha256: String?

    public init(fileID: String, sha256: String?) {
        self.fileID = fileID
        self.sha256 = sha256
    }

    public init?(uri: String) {
        guard let components = URLComponents(string: uri), components.scheme == Self.scheme,
              let host = components.host, !host.isEmpty
        else { return nil }
        fileID = host
        sha256 = components.queryItems?.first { $0.name == "sha256" }?.value
    }

    public var uri: String {
        var text = "\(Self.scheme)://\(fileID)"
        if let sha256 { text += "?sha256=\(sha256)" }
        return text
    }

    /// The cache file's name: the content hash when known (identical bytes share a file), else
    /// the file id.
    var cacheName: String {
        let name = sha256 ?? fileID
        return name.filter { $0.isLetter || $0.isNumber || $0 == "-" }
    }
}

/// Photo bytes beside the cache: `Library/Caches/Thuis/photos/<sha256>`, fetched from
/// `GET /api/v1/files/{id}/content`, evictable at any time (cache-and-sync.md, "The cache file").
public actor InventoryPhotoFiles {
    /// The largest file the app downloads (the server's limit for a full picture).
    static let maxBytes = 12 * 1024 * 1024

    public nonisolated let directory: URL
    private let client: Client?
    private var inFlight: [String: Task<URL?, Never>] = [:]

    /// - Parameters:
    ///   - client: nil only for previews and tests that never download.
    ///   - directory: `Library/Caches/Thuis/photos` in the app.
    public init(client: Client?, directory: URL) {
        self.client = client
        self.directory = directory
    }

    /// `Library/Caches/Thuis/photos`.
    public static var defaultDirectory: URL {
        URL.cachesDirectory.appending(path: "Thuis/photos", directoryHint: .isDirectory)
    }

    /// The cached file of `ref`, or nil when it is not on the phone.
    public nonisolated func cachedURL(for ref: InventoryPhotoRef) -> URL? {
        let url = fileURL(for: ref)
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    nonisolated func fileURL(for ref: InventoryPhotoRef) -> URL {
        directory.appending(path: ref.cacheName, directoryHint: .notDirectory)
    }

    /// The file of `ref`, downloaded first when needed; nil offline or when the server has none.
    public func file(for ref: InventoryPhotoRef) async -> URL? {
        if let cached = cachedURL(for: ref) { return cached }
        let key = ref.cacheName
        if let running = inFlight[key] { return await running.value }
        let task = Task { await download(ref) }
        inFlight[key] = task
        let url = await task.value
        inFlight[key] = nil
        return url
    }

    private func download(_ ref: InventoryPhotoRef) async -> URL? {
        guard let client else { return nil }
        do {
            let output = try await client.platformFilesContent(path: .init(id: ref.fileID))
            let body = try output.value { try $0.ok.body.binary }
            let data = try await Data(collecting: body, upTo: Self.maxBytes)
            return try store(data, for: ref)
        } catch {
            return nil
        }
    }

    /// Keeps `data` as the cached bytes of `ref` (after an upload, so the photo shows at once).
    @discardableResult
    public nonisolated func store(_ data: Data, for ref: InventoryPhotoRef) throws -> URL {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let url = fileURL(for: ref)
        try data.write(to: url, options: .atomic)
        return url
    }
}

/// Sends an item's photo: `inventory_photo_create` with the full picture, then the thumbnail
/// (`inventory_photo_thumbnail_put`, idempotent). Each step is resumable on its own: a create
/// retried with the same Idempotency-Key answers with the first photo.
public struct InventoryPhotoUploader: Sendable {
    /// The server's limits (inventory.md, "Photos").
    public static let maxFullBytes = 10 * 1024 * 1024
    public static let maxThumbnailBytes = 1024 * 1024

    let client: Client
    let files: InventoryPhotoFiles?

    public init(client: Client, files: InventoryPhotoFiles?) {
        self.client = client
        self.files = files
    }

    /// Creates the photo with the full picture. Returns the server's row.
    public func create(itemID: String, full: Data, fileName: String, key: IdempotencyKey) async throws -> Components.Schemas.InventoryPhoto {
        let output = try await client.inventoryPhotoCreate(
            path: .init(itemId: itemID),
            headers: .init(
                idempotencyKey: key.value,
                xFileName: FileNameHeader.value(for: fileName),
                contentLength: Int64(full.count)
            ),
            body: .binary(HTTPBody(full))
        )
        let photo = try output.value { try $0.created.body.json }
        if let fileID = photo.fileId {
            _ = try? files?.store(full, for: InventoryPhotoRef(fileID: fileID, sha256: photo.sha256))
        }
        return photo
    }

    /// Sets the photo's thumbnail (idempotent).
    public func putThumbnail(photoID: String, thumbnail: Data) async throws -> Components.Schemas.InventoryPhoto {
        let output = try await client.inventoryPhotoThumbnailPut(
            path: .init(photoId: photoID),
            headers: .init(contentLength: Int64(thumbnail.count)),
            body: .binary(HTTPBody(thumbnail))
        )
        let photo = try output.value { try $0.ok.body.json }
        if let fileID = photo.thumbFileId {
            _ = try? files?.store(thumbnail, for: InventoryPhotoRef(fileID: fileID, sha256: photo.thumbSha256))
        }
        return photo
    }

    /// Fills a photo row that has no picture yet (the import's photos), idempotent.
    public func putContent(photoID: String, full: Data) async throws -> Components.Schemas.InventoryPhoto {
        let output = try await client.inventoryPhotoContentPut(
            path: .init(photoId: photoID),
            headers: .init(contentLength: Int64(full.count)),
            body: .binary(HTTPBody(full))
        )
        return try output.value { try $0.ok.body.json }
    }

    /// The hex SHA-256 of `data`, as the server reports `sha256`.
    public static func sha256(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }
}
