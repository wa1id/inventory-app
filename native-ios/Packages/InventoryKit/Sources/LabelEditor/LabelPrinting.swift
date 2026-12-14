import Foundation

/// How the label import flow prints, without knowing returns (docs/thuis/label-editor.md, "Print
/// step"). Returns' printer implements it (FeatureReturns, `ReturnsPrinter`) and the host passes
/// it in: the app's import screen and the share extension alike, so a label shared from Mail is
/// positioned **and printed** without leaving Mail. All words come from the implementation
/// (returns owns the print texts); the flow only shows them.
@MainActor
public protocol LabelPrinting: AnyObject {
    /// The printer's state in words, before Print is tapped (`printing_status_get`): nil when it
    /// is ready, else one plain sentence ("The printer's computer is off. It will print when it's
    /// back."). Nil also when it cannot be read; Print still works then.
    func statusLine() async -> String?

    /// One tap on Print for `caseID`: makes a new `Idempotency-Key`, sends it, and retries only a
    /// transport failure of this same tap with the same key.
    func print(caseID: String) async -> LabelPrintOutcome

    /// The person answered yes to ``LabelPrintOutcome/askAgain(question:detail:)``: a new tap with
    /// a new key and `confirm: true`.
    func printAgain(caseID: String) async -> LabelPrintOutcome
}

/// What one print tap came to, in the words the flow shows.
public enum LabelPrintOutcome: Sendable, Hashable {
    /// Sent. `message`: "Sent to the printer." plus the printer's state when it is not ready.
    case sent(message: String)
    /// The label was printed (or sent) a few minutes ago (`returns.recently_printed`): ask
    /// `question` ("Print again?" or "Send it again?") with `detail` under it.
    case askAgain(question: String, detail: String)
    /// Refused or failed: show `message` (from the problem texts) and keep the Print button.
    case failed(message: String)
}
