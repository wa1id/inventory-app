import AppCore
import CoreGraphics
import Foundation
import HTTPTypes
import ImageIO
@testable import LabelEditor
import Testing
import ThuisAPI
import UniformTypeIdentifiers

/// Upload building (label-editor.md, "Import"): what is sent, how it is named, HEIC made into a
/// JPEG, the 20 MB limit, and the recorded answers of `returns_case_import`.
@Suite struct LabelEditorUploadTests {
    static let pdf = Data("%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n".utf8)

    @Test func aPDFGoesAsItIs() throws {
        let upload = try LabelUploadPreparation.prepare(data: Self.pdf, fileName: "/private/var/Inbox/Retour Zalando.PDF")
        #expect(upload.data == Self.pdf)
        #expect(upload.fileName == "Retour Zalando.PDF")
        #expect(upload.mediaType == "application/pdf")
        #expect(!upload.isPicture)
        // A PDF named like something else gets the extension its content has.
        #expect(try LabelUploadPreparation.prepare(data: Self.pdf, fileName: "label.txt").fileName == "label.pdf")
        #expect(try LabelUploadPreparation.prepare(data: Self.pdf, fileName: "").fileName == "label.pdf")
    }

    @Test func pngAndJpegGoAsTheyAre() throws {
        let png = try Self.picture(width: 40, height: 60, type: .png)
        let upload = try LabelUploadPreparation.prepare(data: png, fileName: "Screenshot 2026-12-14.png")
        #expect(upload.data == png)
        #expect(upload.mediaType == "image/png")
        #expect(upload.fileName == "Screenshot 2026-12-14.png")
        let jpeg = try Self.picture(width: 40, height: 60, type: .jpeg)
        let photo = try LabelUploadPreparation.prepare(data: jpeg, fileName: "IMG_0001.JPEG")
        #expect(photo.data == jpeg)
        #expect(photo.mediaType == "image/jpeg")
        #expect(photo.fileName == "IMG_0001.JPEG")
    }

    @Test func heicBecomesAnUprightJPEGOfAtMost4096Pixels() throws {
        // A 4500 x 300 photo stored sideways (EXIF orientation 6: shown turned a quarter clockwise).
        let heic = try Self.picture(width: 4500, height: 300, type: .heic, orientation: 6)
        let upload = try LabelUploadPreparation.prepare(data: heic, fileName: "IMG_0042.HEIC")
        #expect(upload.mediaType == "image/jpeg")
        #expect(upload.fileName == "IMG_0042.jpg")
        #expect(LabelUploadPreparation.sniff(upload.data) == .jpeg)
        let size = try Self.pixelSize(upload.data)
        // Upright (taller than wide) and at most 4096 on the long side.
        #expect(size.height == 4096)
        #expect(abs(size.width - 273) <= 1)
        // Nothing left to turn: the orientation is baked in.
        #expect(try Self.orientation(upload.data) == 1)
    }

    @Test func anyOtherPictureBecomesAJPEGToo() throws {
        let tiff = try Self.picture(width: 120, height: 180, type: .tiff)
        let upload = try LabelUploadPreparation.prepare(data: tiff, fileName: "scan.tiff")
        #expect(upload.mediaType == "image/jpeg")
        #expect(upload.fileName == "scan.jpg")
        #expect(try Self.pixelSize(upload.data) == CGSize(width: 120, height: 180))
    }

    @Test func refusalsAreFoundBeforeUploading() throws {
        #expect(throws: LabelUploadRefusal.empty) { try LabelUploadPreparation.prepare(data: Data(), fileName: "a.pdf") }
        #expect(throws: LabelUploadRefusal.unsupported) { try LabelUploadPreparation.prepare(data: Data("not a label\n".utf8), fileName: "notes.txt") }
        var big = Self.pdf
        big.append(Data(count: LabelUploadPreparation.maxBytes))
        #expect(throws: LabelUploadRefusal.tooLarge) { try LabelUploadPreparation.prepare(data: big, fileName: "big.pdf") }
        let missing = FileManager.default.temporaryDirectory.appending(path: "labelEditor-missing-\(UUID().uuidString).pdf")
        #expect(throws: LabelUploadRefusal.unreadable) { try LabelUploadPreparation.prepare(fileAt: missing) }
        #expect(LabelUploadRefusal.tooLarge.reason == "returns.file_too_large")
    }

    @Test func aFileOnDiskIsRead() throws {
        let url = FileManager.default.temporaryDirectory.appending(path: "labelEditor-\(UUID().uuidString).pdf")
        try Self.pdf.write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let upload = try LabelUploadPreparation.prepare(fileAt: url)
        #expect(upload.data == Self.pdf)
        #expect(upload.fileName == url.lastPathComponent)
    }

    /// The generated client percent-encodes `X-File-Name` itself: the raw name goes in, and the
    /// wire carries exactly `FileNameHeader.value(for:)`, never encoded twice.
    @Test func importSendsTheRawBodyAndAPercentEncodedName() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_case_import", with: try .fixture("returns_case_import.created", status: .created, etag: "\"2\""))
        let name = "Retour é 100% (1).pdf"
        let upload = LabelUpload(data: Self.pdf, fileName: name, mediaType: "application/pdf")
        let result = try await LabelEditorFixtures.api(transport).importCase(upload, spaceID: "space-1", title: "Shoes")
        let sent = try #require(transport.sent("returns_case_import").first)
        #expect(sent.body == Self.pdf)
        #expect(sent.request.headerFields[HTTPField.Name("X-File-Name")!] == FileNameHeader.value(for: name))
        #expect(sent.request.headerFields[HTTPField.Name("X-File-Name")!] == "Retour%20%C3%A9%20100%25%20%281%29.pdf")
        let query = try #require(sent.request.path)
        #expect(query.contains("space_id=space-1"))
        #expect(query.contains("title=Shoes"))
        #expect(!result.alreadyImported)
        #expect(result.caseInfo.shopName == "Zalando")
        #expect(result.caseInfo.mayPrint)
        #expect(result.label?.crop.source == .suggested)
    }

    @Test func theSameFileAgainIsItsReturn() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_case_import", with: try .fixture("returns_case_import.already_imported", etag: "\"2\""))
        let upload = LabelUpload(data: Self.pdf, fileName: "return-label-a4.pdf", mediaType: "application/pdf")
        let result = try await LabelEditorFixtures.api(transport).importCase(upload, spaceID: "space-1")
        #expect(result.alreadyImported)
        #expect(result.label != nil)
        let created = try LabelEditorFixtures.detail("returns_case_import.created")
        #expect(result.caseInfo.id == created._case.id)
    }

    @Test func refusalsAndSilenceAreTold() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_case_import", with: try .fixture("returns_case_import.file_type", status: .unsupportedMediaType), .offline)
        let api = LabelEditorFixtures.api(transport)
        let upload = LabelUpload(data: Self.pdf, fileName: "a.pdf", mediaType: "application/pdf")
        await #expect(throws: LabelEditorFailure.self) { _ = try await api.importCase(upload, spaceID: "s") }
        do throws(LabelEditorFailure) {
            _ = try await api.importCase(upload, spaceID: "s")
            Issue.record("expected offline")
        } catch {
            #expect(error == .offline)
        }
        transport.answer("returns_case_import", with: try .fixture("returns_case_import.file_type", status: .unsupportedMediaType))
        do throws(LabelEditorFailure) {
            _ = try await api.importCase(upload, spaceID: "s")
            Issue.record("expected a refusal")
        } catch {
            #expect(error.reason == "returns.file_type")
        }
    }

    @Test func aNewLabelForAReturn() async throws {
        let transport = LabelEditorReplayTransport()
        transport.answer("returns_label_create", with: try .fixture("returns_label_create.created", status: .created, etag: "\"1\""))
        let upload = LabelUpload(data: Self.pdf, fileName: "return-label-2-pages.pdf", mediaType: "application/pdf")
        let label = try await LabelEditorFixtures.api(transport).createLabel(upload, caseID: "case-1")
        #expect(label.pages.count == 2)
        let sent = try #require(transport.sent("returns_label_create").first)
        #expect(sent.request.path?.hasPrefix("/api/v1/returns/cases/case-1/labels") == true)
        #expect(sent.request.headerFields[HTTPField.Name("X-File-Name")!] == "return-label-2-pages.pdf")
    }

    // MARK: Pictures for the tests

    static func picture(width: Int, height: Int, type: UTType, orientation: Int = 1) throws -> Data {
        let space = CGColorSpaceCreateDeviceRGB()
        let context = try #require(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.setFillColor(CGColor(red: 0, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width / 4, height: height / 4))
        let image = try #require(context.makeImage())
        let output = NSMutableData()
        let destination = try #require(CGImageDestinationCreateWithData(output as CFMutableData, type.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, [kCGImagePropertyOrientation: orientation] as CFDictionary)
        #expect(CGImageDestinationFinalize(destination))
        return output as Data
    }

    static func pixelSize(_ data: Data) throws -> CGSize {
        let source = try #require(CGImageSourceCreateWithData(data as CFData, nil))
        let properties = try #require(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
        let width = try #require(properties[kCGImagePropertyPixelWidth] as? Int)
        let height = try #require(properties[kCGImagePropertyPixelHeight] as? Int)
        return CGSize(width: width, height: height)
    }

    static func orientation(_ data: Data) throws -> Int {
        let source = try #require(CGImageSourceCreateWithData(data as CFData, nil))
        let properties = try #require(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
        return properties[kCGImagePropertyOrientation] as? Int ?? 1
    }
}
