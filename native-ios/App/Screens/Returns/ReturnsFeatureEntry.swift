import AppCore
import FeatureReturns
import InventoryStrings
import LabelEditor
import SwiftUI

/// The returns feature of this build (returns.md): the store, the actions and the printer
/// (FeatureReturns), and the views the shell shows.
@MainActor
enum ReturnsFeatureEntry {
    static var entry: ThuisFeatureEntry? {
        var entry = ThuisFeatureEntry(key: .returns, schemas: [ReturnsCacheSchema.self]) { dependencies in
            let feature = ReturnsFeature.make(dependencies)
            return ThuisFeatureParts(feature: feature, views: ReturnsFeatureViews(feature: feature))
        }
        #if DEBUG
        entry.demoResponder = ReturnsDemoChain()
        #endif
        return entry
    }
}

/// The returns views for the shell.
@MainActor
struct ReturnsFeatureViews: ThuisFeatureViews {
    let key = ThuisModuleKey.returns
    let feature: ReturnsFeature

    func tabRoot() -> AnyView {
        AnyView(ReturnsTabRoot(feature: feature))
    }

    func homeCard() -> AnyView? {
        AnyView(ReturnsHomeCard(feature: feature))
    }

    func bottomAccessory() -> AnyView? { nil }

    func accountRows() -> AnyView? { nil }

    /// A label file opened in Thuis: label editor's import with returns' printer; when it ends,
    /// the new return opens in the Returns tab.
    func importLabel(_ file: URL, finished: @escaping @MainActor () -> Void) -> AnyView? {
        AnyView(ReturnsImportHost(feature: feature, start: .file(file), target: .newCase(title: nil), finished: finished))
    }
}

/// Label editor's import for returns: its context, returns' printer, and what happens after.
struct ReturnsImportHost: View {
    let feature: ReturnsFeature
    let start: LabelImportScreen.Start
    let target: LabelImportFlowModel.Target
    let finished: @MainActor () -> Void
    @Environment(ThuisContainer.self) private var container: ThuisContainer?

    var body: some View {
        LabelImportScreen(
            start: start,
            target: target,
            context: LabelEditorContext(dependencies: feature.dependencies),
            printer: feature.printer
        ) { caseID in
            finished()
            feature.store.changed(caseIDs: caseID.map { [$0] } ?? [])
            guard let caseID, case .newCase = target else { return }
            container?.router.selectedTab = .module(.returns)
            feature.navigation.open(caseID: caseID)
        }
    }
}

/// Home's card (core.md, "Tab bar"): one line, the money waiting for a refund.
struct ReturnsHomeCard: View {
    let feature: ReturnsFeature
    @Environment(ThuisContainer.self) private var container: ThuisContainer?

    var body: some View {
        let store = feature.store
        let words = store.summary.map { ReturnsFormat().summary($0) }
        Button {
            container?.router.selectedTab = .module(.returns)
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Image(systemName: "shippingbox.and.arrow.backward")
                    .foregroundStyle(.tint)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(L10n.Returns.tabTitle)
                        .font(.headline)
                    if let words {
                        Text(words.headline)
                            .font(.subheadline)
                    }
                }
                Spacer(minLength: 0)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityHint(L10n.Returns.Summary.show)
        .accessibilityIdentifier("returns-home-card")
        .task(id: feature.dependencies.account.selection) {
            await store.loadSummary()
        }
    }
}
