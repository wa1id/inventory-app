import AppCore
import FeatureReturns
import LabelEditor
import ThuisAPI

/// The print step's printer in the extension (label-editor.md, "Print step"): returns'
/// `ReturnsPrinter`, the same one the app uses (one `Idempotency-Key` per tap, the "print
/// again?" question, the printer's state before Print), with returns' problem texts registered
/// beside the label editor's. Owner: returns.
enum ShareExtensionPrinter {
    @MainActor
    static func make(client: Client, texts: ProblemTexts, language: String) -> (any LabelPrinting)? {
        ReturnsProblemTextProvider.register(in: texts)
        LabelEditorProblems.register(in: texts)
        return ReturnsPrinter(client: client, texts: texts)
    }
}
