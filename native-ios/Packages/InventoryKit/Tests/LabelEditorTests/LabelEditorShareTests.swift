import AppCore
import Foundation
import InventoryStrings
@testable import LabelEditor
import Testing
import UniformTypeIdentifiers

/// The share extension's first steps (label-editor.md, "Share extension"): the shared file is
/// taken as a file, never read whole into the extension's memory, and a `/me` that Thuis answered
/// with a refusal is not called offline.
@MainActor
@Suite struct LabelEditorShareTests {
    static let pdf = Data("%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n".utf8)

    /// A file on disk, shared the way Files and Mail share one.
    static func shared(_ data: Data, name: String) throws -> (NSItemProvider, URL) {
        let folder = FileManager.default.temporaryDirectory.appending(path: "labelEditor-share-source-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let url = folder.appending(path: name)
        try data.write(to: url)
        let provider = try #require(NSItemProvider(contentsOf: url))
        provider.suggestedName = name
        return (provider, folder)
    }

    static func folder() -> URL {
        FileManager.default.temporaryDirectory.appending(path: "labelEditor-share-\(UUID().uuidString)", directoryHint: .isDirectory)
    }

    @Test func theSharedFileIsCopiedAsAFileWithItsName() async throws {
        let (provider, source) = try Self.shared(Self.pdf, name: "Retour Zalando.pdf")
        defer { try? FileManager.default.removeItem(at: source) }
        let folder = Self.folder()
        defer { LabelShare.discard(folder) }

        let copied = try #require(await LabelShare.copyFile(from: [provider], into: folder))
        #expect(copied.deletingLastPathComponent().standardizedFileURL == folder.standardizedFileURL)
        #expect(copied.lastPathComponent == "Retour Zalando.pdf")
        #expect(try Data(contentsOf: copied) == Self.pdf)
        // The import reads it from there, as it reads a file from Files.
        let upload = try LabelUploadPreparation.prepare(fileAt: copied)
        #expect(upload.data == Self.pdf)
        #expect(upload.mediaType == "application/pdf")

        // A second share replaces the first copy; closing takes it away.
        let (again, otherSource) = try Self.shared(Self.pdf, name: "Bol.pdf")
        defer { try? FileManager.default.removeItem(at: otherSource) }
        let second = try #require(await LabelShare.copyFile(from: [again], into: folder))
        #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path) == ["Bol.pdf"])
        LabelShare.discard(folder)
        #expect(!FileManager.default.fileExists(atPath: second.path))
    }

    @Test func notExactlyOnePDFOrPictureIsRefused() async throws {
        let (first, a) = try Self.shared(Self.pdf, name: "a.pdf")
        let (second, b) = try Self.shared(Self.pdf, name: "b.pdf")
        let (text, c) = try Self.shared(Data("notes\n".utf8), name: "notes.txt")
        defer { for folder in [a, b, c] { try? FileManager.default.removeItem(at: folder) } }
        let folder = Self.folder()
        defer { LabelShare.discard(folder) }
        #expect(await LabelShare.copyFile(from: [first, second], into: folder) == nil)
        #expect(await LabelShare.copyFile(from: [text], into: folder) == nil)
        #expect(await LabelShare.copyFile(from: [], into: folder) == nil)
        #expect(LabelShare.contentType(of: first) == .pdf)
    }

    @Test func aRefusalOfMeIsWordedNotCalledOffline() {
        let texts = ProblemTexts.thuis(language: "en")
        #expect(LabelShare.stop(for: ThuisProblem(status: 401, code: .unauthenticated), texts: texts) == .signInAgain)
        #expect(LabelShare.stop(for: URLError(.notConnectedToInternet), texts: texts) == .offline)
        #expect(LabelShare.stop(for: ThuisProblem(status: 502, code: .unavailable), texts: texts) == .refused(L10n.Thuis.Problems.unavailable))
        #expect(LabelShare.stop(for: ThuisProblem(status: 503, code: .unavailable), texts: texts) == .refused("Thuis is not reachable right now."))
        #expect(LabelShare.stop(for: ThuisProblem(status: 500, code: .internal), texts: texts) == .refused(L10n.Thuis.Problems.internal))
        #expect(LabelShare.stop(for: ThuisProblem(status: 403, code: .forbidden), texts: texts) == .refused(L10n.Thuis.Problems.forbidden))
    }
}
