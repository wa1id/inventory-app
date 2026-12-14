import AppCore
import Foundation

// FeatureReturns: return cases on the Thuis server (docs/thuis/returns.md). Owner: returns.

/// The reasons the returns area gives texts for. The label editor area owns the upload, file,
/// page, frame and render reasons (``LabelEditorReasons`` in LabelEditor); the two sets never
/// overlap (docs/thuis/README.md, "Strings"). Returns also owns the kernel's `printing.*`
/// reasons, which reach the app only through a return's print in build 19.
///
/// `Tests/FeatureReturnsTests/Fixtures/reasons.txt` is what the server sends (made by
/// `scripts/openapi/reasons.mjs` from the backend, read-only); a test keeps the two equal.
public enum ReturnsReasons {
    public static let all: Set<String> = Set([
        "title_invalid", "name_invalid", "shop_name_invalid", "too_long", "tracking_invalid",
        "currency_invalid", "amount_negative", "amount_not_positive", "amount_too_large",
        "days_out_of_range", "day_in_future", "set_and_cleared", "currency_fixed",
        "owner_invalid", "personal_owner", "owner_admin_only", "not_dropped_off", "not_refunded",
        "receipt_missing", "receipt_other_space", "receipt_type", "receipt_in_use",
        "shop_exists", "shop_changed", "template_needs_shop",
        "already_refunded", "already_dropped_off", "already_disputed", "drop_off_first",
        "cancelled", "still_open", "not_allowed", "not_deleted", "list_restart",
        "closed", "no_label", "label_changed", "print_in_progress", "recently_printed", "copies",
        "print_key", "print_key_reused",
    ].map { "returns.\($0)" }).union([
        "printing.no_printer", "printing.key_reused", "printing.not_cancellable",
    ])
}
