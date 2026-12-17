import AppCore
import Foundation

// FeatureReturns: return cases on the Thuis server (docs/thuis/returns.md). Owner: returns.

/// The reasons the returns area gives texts for. The label editor area owns the upload, file,
/// page, frame and render reasons (``LabelEditorReasons`` in LabelEditor); the two sets never
/// overlap (docs/thuis/README.md, "Strings"). Returns also owns the kernel's `printing.*`
/// reasons, which reach the app only through a return's print.
///
/// `Tests/FeatureReturnsTests/Fixtures/reasons.txt` is what the server sends (made by
/// `scripts/openapi/reasons.mjs` from the backend, read-only); a test keeps the two equal.
public enum ReturnsReasons {
    public static let all: Set<String> = Set([
        "title_invalid", "name_invalid", "too_long",
        "amount_negative", "set_and_cleared", "not_deleted",
        "list_restart", "no_label", "label_changed",
        "print_in_progress", "recently_printed", "copies",
        "print_key", "print_key_reused",
    ].map { "returns.\($0)" }).union([
        "printing.no_printer", "printing.key_reused", "printing.not_cancellable",
    ])
}
