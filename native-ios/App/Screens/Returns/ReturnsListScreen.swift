import AppCore
import FeatureReturns
import InventoryStrings
import LabelEditor
import SwiftUI

/// Where the Returns tab's stack goes.
enum ReturnsRoute: Hashable {
    case caseDetail(String)
}

/// The Returns tab (returns.md, "Screens"): its own stack, the list at the root, and a case
/// pushed for a link, a notification or a new return.
struct ReturnsTabRoot: View {
    let feature: ReturnsFeature
    @State private var path: [ReturnsRoute] = []

    var body: some View {
        NavigationStack(path: $path) {
            ReturnsListScreen(feature: feature)
                .navigationDestination(for: ReturnsRoute.self) { route in
                    switch route {
                    case .caseDetail(let id):
                        ReturnsCaseScreen(feature: feature, caseID: id)
                    }
                }
        }
        .onChange(of: feature.navigation.requests, initial: true) {
            guard let id = feature.navigation.caseToOpen else { return }
            feature.navigation.caseToOpen = nil
            if path.last != .caseDetail(id) { path = [.caseDetail(id)] }
        }
        #if DEBUG
        .task {
            let start = ReturnsDevLaunch.startPath()
            if !start.isEmpty { path = start }
        }
        #endif
    }
}

/// A label import the list started from "+".
struct ReturnsImportRequest: Identifiable {
    let id = UUID()
    let start: LabelImportScreen.Start
}

/// The list: the money waiting on top, Waiting or All, the returns newest first.
struct ReturnsListScreen: View {
    let feature: ReturnsFeature
    @State private var importRequest: ReturnsImportRequest?
    @State private var notice: String?
    @State private var restoring = false

    private var store: ReturnsStore { feature.store }

    var body: some View {
        let account = feature.dependencies.account
        let format = ReturnsFormat()
        ScreenFrame(.tabRoot) {
            List {
                if let summary = store.summary {
                    Section {
                        ReturnsSummaryCard(words: format.summary(summary))
                    }
                }
                Section {
                    Picker(L10n.Returns.List.filter, selection: Binding(get: { store.filter }, set: { filter in
                        Task { await store.show(filter: filter) }
                    })) {
                        ForEach(ReturnsFilter.allCases) { filter in
                            Text(filter.title).tag(filter)
                        }
                    }
                    .pickerStyle(.segmented)
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
                    .accessibilityIdentifier("returns-filter")
                    if store.listIsCached, let at = store.listUpdatedAt, !account.isOnline || store.listState.failure != nil {
                        Text(L10n.Returns.List.lastUpdated(when: format.ago(at)))
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .listRowBackground(Color.clear)
                            .accessibilityIdentifier("returns-last-updated")
                    }
                }
                rows(format: format)
            }
            .listSectionSpacing(.compact)
            .accessibilityIdentifier("screen-returns")
            .refreshable { await store.refresh() }
            .pinnedNotice {
                if let deleted = feature.navigation.lastDeleted {
                    BannerView(
                        tone: .info,
                        message: L10n.Returns.List.deleted,
                        primary: BannerAction(label: L10n.Returns.List.undo, isLoading: restoring, identifier: "returns-undo") {
                            Task { await restore(deleted) }
                        },
                        onDismiss: { feature.navigation.lastDeleted = nil },
                        identifier: "returns-deleted"
                    )
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                } else if let notice {
                    BannerView(tone: .warning, message: notice, onDismiss: { self.notice = nil }, identifier: "returns-notice")
                        .padding(.horizontal, 16)
                        .padding(.vertical, 8)
                }
            }
        }
        .navigationTitle(L10n.Returns.List.title)
        .toolbar {
            ThuisShellToolbar()
            if store.mayAdd {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        importRequest = ReturnsImportRequest(start: .choose)
                    } label: {
                        Label(L10n.Returns.List.add, systemImage: "plus")
                    }
                    .accessibilityIdentifier("returns-add")
                }
            }
        }
        .task(id: account.selection) { await store.load() }
        .onChange(of: account.selection) { feature.navigation.lastDeleted = nil }
        .sheet(item: $importRequest) { request in
            ReturnsImportHost(feature: feature, start: request.start, target: .newCase(title: nil)) {
                importRequest = nil
            }
        }
        #if DEBUG
        .task {
            if let file = ReturnsDevLaunch.importFile() { importRequest = ReturnsImportRequest(start: .file(file)) }
            if let filter = ReturnsDevLaunch.filter() { await store.show(filter: filter) }
        }
        #endif
    }

    private func restore(_ c: ReturnsCase) async {
        restoring = true
        defer { restoring = false }
        let outcome = await feature.actions.restore(c)
        feature.navigation.lastDeleted = nil
        if outcome.succeeded {
            feature.navigation.open(caseID: c.id)
        } else {
            notice = outcome.message
        }
    }

    @ViewBuilder
    private func rows(format: ReturnsFormat) -> some View {
        let rows = store.rows
        if rows.isEmpty {
            Section {
                switch store.listState {
                case .failed(let failure) where store.listUpdatedAt == nil:
                    EmptyStateView(
                        title: L10n.Returns.List.loadFailed,
                        message: failure.text(feature.dependencies.problemTexts),
                        primary: StateAction(label: L10n.Common.tryAgain, identifier: "error-retry") { Task { await store.refresh() } },
                        identifier: "returns-load-failed"
                    )
                    .fixedSize(horizontal: false, vertical: true)
                case .loading, .idle:
                    ProgressView()
                        .frame(maxWidth: .infinity)
                        .listRowBackground(Color.clear)
                default:
                    emptyState
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        } else {
            Section {
                ForEach(rows, id: \.id) { c in
                    NavigationLink(value: ReturnsRoute.caseDetail(c.id)) {
                        ReturnsRow(value: c, format: format)
                    }
                    .accessibilityIdentifier("returns-row-\(c.id)")
                    .onAppear {
                        if c.id == rows.last?.id { Task { await store.loadMore() } }
                    }
                }
                if store.isLoadingMore {
                    ProgressView().frame(maxWidth: .infinity)
                } else if store.loadMoreFailure != nil {
                    Button(L10n.Returns.List.loadMoreFailed) { Task { await store.loadMore() } }
                        .accessibilityIdentifier("returns-load-more")
                }
            }
        }
    }

    @ViewBuilder
    private var emptyState: some View {
        switch store.filter {
        case .waiting:
            EmptyStateView(title: L10n.Returns.List.noWaiting, message: L10n.Returns.List.noWaitingHint, identifier: "returns-empty")
        case .all:
            let hint = store.mayAdd ? L10n.Returns.List.emptyHint : L10n.Returns.List.emptyHintViewer
            EmptyStateView(title: L10n.Returns.List.emptyTitle, message: hint, identifier: "returns-empty")
        }
    }
}

/// The money card over the list (the console's "Money waiting").
struct ReturnsSummaryCard: View {
    let words: ReturnsSummaryWords

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(L10n.Returns.Summary.title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.secondary)
            if let amount = words.amount {
                Text(amount)
                    .font(.largeTitle.weight(.bold))
                    .minimumScaleFactor(0.7)
                    .lineLimit(2)
            } else {
                Text(words.headline)
                    .font(.title3.weight(.semibold))
            }
            if let from = words.from {
                Text(from)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("returns-summary")
    }
}

/// One return in the list: its name, then the title when the note names it and whether the label
/// printed; the amount and "Received" at the end.
struct ReturnsRow: View {
    let value: ReturnsCase
    let format: ReturnsFormat
    private let layout = LayoutScale()

    var body: some View {
        let shape = layout.isStacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 12))
        shape {
            VStack(alignment: .leading, spacing: 3) {
                Text(ReturnsFormat.name(of: value))
                    .font(.headline)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Text(format.rowDetail(of: value))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            }
            if !layout.isStacked { Spacer(minLength: 8) }
            if value.expectedAmountCents != nil || value.refundReceivedOn != nil {
                VStack(alignment: layout.isStacked ? .leading : .trailing, spacing: 3) {
                    if let cents = value.expectedAmountCents {
                        Text(format.money(cents, currency: value.currency))
                            .font(.body.monospacedDigit())
                    }
                    if value.refundReceivedOn != nil {
                        Text(L10n.Returns.List.received)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(ReturnsColor.good)
                    }
                }
            }
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }
}

/// The returns screens' two tones besides the signal red, dark enough to read as text on white
/// (4.5:1 and up) and light enough on black.
enum ReturnsColor {
    /// The printer's state before Print.
    static let warning = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 1.0, green: 0.74, blue: 0.33, alpha: 1)
            : UIColor(red: 0.6, green: 0.33, blue: 0.0, alpha: 1)
    })
    /// "Received", "Sent to the printer."
    static let good = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.4, green: 0.85, blue: 0.5, alpha: 1)
            : UIColor(red: 0.1, green: 0.45, blue: 0.2, alpha: 1)
    })
}
