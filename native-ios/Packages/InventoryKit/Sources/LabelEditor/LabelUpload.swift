import Foundation
import ImageIO
import UniformTypeIdentifiers

/// A label file ready to send (`returns_case_import`, `returns_label_create`): a PDF, PNG or JPEG
/// as the server takes it, and the file's name.
public struct LabelUpload: Sendable, Hashable {
    /// The bytes as sent: the file itself, or a JPEG made from another picture.
    public let data: Data
    /// The file's own name, no folders (the generated client percent-encodes it for
    /// `X-File-Name`; see ``LabelUploadPreparation``).
    public let fileName: String
    /// `application/pdf`, `image/png` or `image/jpeg`.
    public let mediaType: String

    public init(data: Data, fileName: String, mediaType: String) {
        self.data = data
        self.fileName = fileName
        self.mediaType = mediaType
    }

    /// A picture rather than a PDF.
    public var isPicture: Bool { mediaType.hasPrefix("image/") }
}

/// Why a file cannot be sent, found on the phone before uploading it. Each is worded like the
/// server's reason for the same thing (``reason``).
public enum LabelUploadRefusal: Error, Sendable, Hashable {
    /// No bytes.
    case empty
    /// Over 20 MB, even after a picture was made smaller.
    case tooLarge
    /// Neither a PDF nor a picture.
    case unsupported
    /// The file could not be read on this phone (gone, no access).
    case unreadable

    /// The server's reason for the same refusal (its text is the label editor's).
    public var reason: String {
        switch self {
        case .empty: "returns.file_empty"
        case .tooLarge: "returns.file_too_large"
        case .unsupported: "returns.file_type"
        case .unreadable: "returns.file_unreadable"
        }
    }
}

/// Turns what the person picked into a ``LabelUpload`` (label-editor.md, "Import"): a PDF, PNG or
/// JPEG goes as it is; any other picture (HEIC from the camera or Photos, TIFF, GIF, WebP) is
/// made into a JPEG of at most 4096 pixels on its long side, upright, with ImageIO thumbnails so
/// the share extension never decodes a whole photo at full size. At most 20 MiB is sent: a
/// larger PNG or JPEG is made smaller the same way; a larger PDF is refused.
public enum LabelUploadPreparation {
    /// The server's limit (backend returns.md: 20 MiB).
    public static let maxBytes = 20 * 1024 * 1024
    /// The long side of a picture made into a JPEG.
    public static let maxPicturePixels = 4096
    /// JPEG quality of a converted picture: a barcode needs sharp edges.
    static let jpegQuality = 0.9

    /// The file the person picked or opened (a security-scoped URL from Files is opened here).
    public static func prepare(fileAt url: URL) throws(LabelUploadRefusal) -> LabelUpload {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let data: Data
        do {
            // A PDF over the limit is refused without reading all of it.
            if let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size > maxBytes * 4 {
                throw LabelUploadRefusal.tooLarge
            }
            data = try Data(contentsOf: url, options: .mappedIfSafe)
        } catch let refusal as LabelUploadRefusal {
            throw refusal
        } catch {
            throw .unreadable
        }
        return try prepare(data: data, fileName: url.lastPathComponent)
    }

    /// Bytes with a name (Photos, the camera, Paste, the share extension).
    public static func prepare(data: Data, fileName: String) throws(LabelUploadRefusal) -> LabelUpload {
        guard !data.isEmpty else { throw .empty }
        let name = baseName(fileName)
        switch sniff(data) {
        case .pdf:
            guard data.count <= maxBytes else { throw .tooLarge }
            return LabelUpload(data: data, fileName: named(name, ext: "pdf", keepingExtensions: ["pdf"]), mediaType: "application/pdf")
        case .png where data.count <= maxBytes:
            return LabelUpload(data: data, fileName: named(name, ext: "png", keepingExtensions: ["png"]), mediaType: "image/png")
        case .jpeg where data.count <= maxBytes:
            return LabelUpload(data: data, fileName: named(name, ext: "jpg", keepingExtensions: ["jpg", "jpeg"]), mediaType: "image/jpeg")
        case .png, .jpeg, .otherPicture:
            guard let jpeg = jpeg(from: data) else { throw .unsupported }
            guard jpeg.count <= maxBytes else { throw .tooLarge }
            return LabelUpload(data: jpeg, fileName: named(name, ext: "jpg", keepingExtensions: []), mediaType: "image/jpeg")
        case .other:
            throw .unsupported
        }
    }

    enum Kind: Equatable {
        case pdf, png, jpeg, otherPicture, other
    }

    /// What the bytes are, by their first bytes as the server sniffs them; any other picture
    /// ImageIO can read is `otherPicture`.
    static func sniff(_ data: Data) -> Kind {
        let head = [UInt8](data.prefix(16))
        if head.starts(with: Array("%PDF-".utf8)) { return .pdf }
        if head.starts(with: [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) { return .png }
        if head.starts(with: [0xFF, 0xD8, 0xFF]) { return .jpeg }
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              CGImageSourceGetCount(source) > 0,
              let type = CGImageSourceGetType(source) as String?,
              let uti = UTType(type), uti.conforms(to: .image) else { return .other }
        return .otherPicture
    }

    /// The picture as an upright JPEG of at most ``maxPicturePixels`` on its long side.
    static func jpeg(from data: Data) -> Data? {
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPicturePixels,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        let output = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(output as CFMutableData, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: jpegQuality] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return output as Data
    }

    /// The name without folders, at most 200 characters (the server allows 255 after decoding).
    static func baseName(_ name: String) -> String {
        let base = (name as NSString).lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
        return String(base.prefix(200))
    }

    /// `name` with the extension the content has: kept when it is already one of `keeping`,
    /// replaced (or added) otherwise. An empty name becomes "label".
    static func named(_ name: String, ext: String, keepingExtensions keeping: [String]) -> String {
        let current = (name as NSString).pathExtension.lowercased()
        if keeping.contains(current), !(name as NSString).deletingPathExtension.isEmpty { return name }
        var stem = current.isEmpty ? name : (name as NSString).deletingPathExtension
        if stem.isEmpty { stem = "label" }
        return "\(stem).\(ext)"
    }
}
