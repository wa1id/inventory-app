import SwiftUI
import UIKit
import LabelEditorUI

/// The share extension's entry point ("Thuis" in the share sheet for a PDF or an image):
/// docs/thuis/label-editor.md, "Share extension". Owner: label editor.
///
/// Skeleton: it closes at once. The label editor area replaces this with the import flow from
/// LabelEditorUI (upload, crop, save) hosted in a UIHostingController.
final class ShareViewController: UIViewController {
    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        extensionContext?.completeRequest(returningItems: nil)
    }
}
