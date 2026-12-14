import AppCore
import Foundation
import InventoryStrings

/// The label editor's words for its server reasons (docs/thuis/README.md, "Strings"): exactly
/// ``LabelEditorReasons/all``, each from `L10n.LabelEditor.Problems`.
public struct LabelEditorProblems: ProblemTextProvider {
    public init() {}

    public var reasons: Set<String> { LabelEditorReasons.all }

    public func text(for problem: ThuisProblem) -> String? {
        guard let reason = problem.reason else { return nil }
        typealias T = L10n.LabelEditor.Problems
        switch reason {
        case "returns.file_empty": return T.fileEmpty
        case "returns.file_name_invalid": return T.fileNameInvalid
        case "returns.upload_interrupted": return T.uploadInterrupted
        case "returns.file_too_large": return T.fileTooLarge
        case "returns.file_type": return T.fileType
        case "returns.file_encrypted": return T.fileEncrypted
        case "returns.file_unreadable": return T.fileUnreadable
        case "returns.too_many_pages":
            // The server always sends both; without them the sentence would lie, so the code's text.
            guard let pages = problem.params["pages"], let max = problem.params["max"] else { return nil }
            return T.tooManyPages(pages: pages, max: max)
        case "returns.page_too_large": return T.pageTooLarge
        case "returns.no_such_page": return T.noSuchPage
        case "returns.frame_invalid": return T.frameInvalid
        case "returns.preview_size": return T.previewSize
        case "returns.render_timeout": return T.renderTimeout
        case "returns.render_busy": return T.renderBusy
        case "returns.render_unavailable": return T.renderUnavailable
        default: return nil
        }
    }

    /// Adds the provider to `texts` once: the app's composition (returns' feature) and the share
    /// extension both call it, and a second call changes nothing.
    public static func register(in texts: ProblemTexts) {
        guard texts.claimedReasons.isDisjoint(with: LabelEditorReasons.all) else { return }
        texts.register(LabelEditorProblems())
    }

    /// No answer from the server (offline, timed out): core's words.
    public static var offlineText: String { L10n.Thuis.needsInternet }

    /// The text for a refusal found on the phone, worded as the server's same reason.
    public static func text(for refusal: LabelUploadRefusal, in texts: ProblemTexts) -> String {
        texts.text(for: ThuisProblem(status: 422, code: .invalid, reason: refusal.reason))
    }
}
