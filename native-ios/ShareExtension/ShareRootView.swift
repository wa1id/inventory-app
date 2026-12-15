import InventoryStrings
import LabelEditor
import LabelEditorUI
import SwiftUI

/// The extension's screen: a message with Close, or the import flow.
struct ShareRootView: View {
    let model: ShareModel
    let close: () -> Void

    var body: some View {
        NavigationStack {
            Group {
                switch model.state {
                case .importing:
                    if let flow = model.flow {
                        LabelImportFlow(flow: flow) { _ in close() }
                    }
                case .loading:
                    ProgressView()
                        .controlSize(.large)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                case .signIn:
                    message(L10n.LabelEditor.Share.signIn, systemImage: "person.crop.circle.badge.exclamationmark")
                case .signInAgain:
                    message(L10n.LabelEditor.Share.signInAgain, systemImage: "person.crop.circle.badge.exclamationmark")
                case .oneFile:
                    message(L10n.LabelEditor.Share.oneFile, systemImage: "doc.badge.ellipsis")
                case .offline:
                    message(L10n.Thuis.needsInternet, systemImage: "wifi.exclamationmark", retry: true)
                case .refused(let text):
                    // Thuis answered (it may be restarting): its words, not "Needs internet".
                    message(text, systemImage: "exclamationmark.triangle", retry: true)
                }
            }
            .toolbar {
                if model.state != .importing {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(L10n.Common.close, action: close)
                            .accessibilityIdentifier("share-close")
                    }
                }
            }
        }
        .task { await model.start() }
        .accessibilityIdentifier("share-root")
    }

    private func message(_ text: String, systemImage: String, retry: Bool = false) -> some View {
        GeometryReader { proxy in
            ScrollView {
                VStack(spacing: 18) {
                    Image(systemName: systemImage)
                        .font(.largeTitle)
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    Text(text)
                        .font(.headline)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("share-message")
                    if retry {
                        Button(L10n.Common.tryAgain) { Task { await model.start() } }
                            .buttonStyle(.labelProminent)
                    }
                    Button(L10n.Common.close, action: close)
                        .buttonStyle(.bordered)
                }
                .padding(28)
                .frame(maxWidth: .infinity, minHeight: proxy.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
        .navigationTitle(L10n.Thuis.appName)
        .navigationBarTitleDisplayMode(.inline)
    }
}
