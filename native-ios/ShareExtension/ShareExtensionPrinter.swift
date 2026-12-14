import AppCore
import LabelEditor
import ThuisAPI

/// The print step's printer in the extension (label-editor.md, "Print step"). Returns replaces
/// this body with its `ReturnsPrinter` (FeatureReturns, extension-safe) and registers its
/// problem texts there; until then Debug builds use the label editor's dev printer and Release
/// builds offer no Print (the flow ends at the preview with Done). Owner: returns, from the
/// commit that adds `ReturnsPrinter`.
enum ShareExtensionPrinter {
    @MainActor
    static func make(client: Client, texts: ProblemTexts, language: String) -> (any LabelPrinting)? {
        #if DEBUG
        return LabelEditorDevPrinter(client: client, texts: texts, language: language)
        #else
        return nil
        #endif
    }
}
