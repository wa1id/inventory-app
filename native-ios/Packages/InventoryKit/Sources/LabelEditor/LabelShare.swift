import AppCore
import Foundation
import UniformTypeIdentifiers

/// The share extension's first steps (label-editor.md, "Share extension"): the shared file, taken
/// as a file, and what a failed `/me` means. Here rather than in the extension so they are tested.
public enum LabelShare {
    /// Why the extension stops before the import.
    public enum Stop: Sendable, Equatable {
        /// 401: "Open Thuis to sign in again."
        case signInAgain
        /// No answer at all: core's "Needs internet".
        case offline
        /// Thuis answered, but not with the person's spaces (it is restarting, 502, 403, ...):
        /// the registry's words for that answer, never "Needs internet".
        case refused(String)
    }

    /// What `/me` failing with `error` means: a 401 is the session; any other answer of the
    /// server is that answer in words; no answer at all is offline.
    public static func stop(for error: any Error, texts: ProblemTexts) -> Stop {
        guard let problem = error as? ThuisProblem else { return .offline }
        return problem.code == .unauthenticated ? .signInAgain : .refused(texts.text(for: problem))
    }

    /// Where the extension keeps its copy of the shared file; each share replaces the last.
    public static var folder: URL {
        FileManager.default.temporaryDirectory.appending(path: "ThuisShare", directoryHint: .isDirectory)
    }

    /// The one PDF or picture shared, copied into `folder` as a file with its name. It is never
    /// read into memory here (an extension has about 120 MB): the import reads it from the file,
    /// which refuses a file that is far too large from its size alone. Nil when there is not
    /// exactly one PDF or picture, or it cannot be had.
    @MainActor
    public static func copyFile(from attachments: [NSItemProvider], into folder: URL = LabelShare.folder) async -> URL? {
        let usable = attachments.compactMap { provider in contentType(of: provider).map { (provider, $0) } }
        guard usable.count == 1, let (provider, type) = usable.first else { return nil }
        var named = LabelUploadPreparation.baseName(provider.suggestedName ?? "")
        if named.isEmpty { named = "label" }
        if (named as NSString).pathExtension.isEmpty, let ext = type.preferredFilenameExtension { named += ".\(ext)" }
        let name = named
        return await withCheckedContinuation { continuation in
            // The file lasts only while the handler runs: copy it out there (a clone on APFS).
            _ = provider.loadFileRepresentation(for: type, openInPlace: false) { url, _, _ in
                continuation.resume(returning: url.flatMap { copy($0, named: name, into: folder) })
            }
        }
    }

    /// The provider's PDF, else its first picture type.
    public static func contentType(of provider: NSItemProvider) -> UTType? {
        let types = provider.registeredContentTypes
        return types.first { $0.conforms(to: .pdf) } ?? types.first { $0.conforms(to: .image) }
    }

    /// Removes the copy (the extension closes).
    public static func discard(_ folder: URL = LabelShare.folder) {
        try? FileManager.default.removeItem(at: folder)
    }

    static func copy(_ file: URL, named name: String, into folder: URL) -> URL? {
        let files = FileManager.default
        discard(folder)
        do {
            try files.createDirectory(at: folder, withIntermediateDirectories: true)
            let target = folder.appending(path: name, directoryHint: .notDirectory)
            try files.copyItem(at: file, to: target)
            return target
        } catch {
            return nil
        }
    }
}
