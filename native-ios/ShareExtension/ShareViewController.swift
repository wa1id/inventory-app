import SwiftUI
import UIKit

/// The share extension's entry point ("Thuis" in the share sheet for a PDF or a picture):
/// docs/thuis/label-editor.md, "Share extension". Owner: label editor. Hosts ``ShareRootView``:
/// the stored session, `/me`, then the same import flow as the app (position and print without
/// leaving Mail); Done or Cancel closes the extension.
final class ShareViewController: UIViewController {
    private var model: ShareModel?

    override func viewDidLoad() {
        super.viewDidLoad()
        let items = (extensionContext?.inputItems as? [NSExtensionItem]) ?? []
        let model = ShareModel(attachments: items.flatMap { $0.attachments ?? [] })
        self.model = model
        let host = UIHostingController(rootView: ShareRootView(model: model) { [weak self] in self?.close() })
        addChild(host)
        host.view.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(host.view)
        NSLayoutConstraint.activate([
            host.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            host.view.topAnchor.constraint(equalTo: view.topAnchor),
            host.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        host.didMove(toParent: self)
    }

    private func close() {
        model?.finish()
        extensionContext?.completeRequest(returningItems: nil)
    }
}
