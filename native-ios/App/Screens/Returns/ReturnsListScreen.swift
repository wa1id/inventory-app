import AppCore
import CoreTransferable
import FeatureReturns
import InventoryStrings
import LabelEditor
import SwiftUI
import UniformTypeIdentifiers

/// Where the Returns tab's stack goes.
enum ReturnsRoute: Hashable {
    case caseDetail(String)
    case shops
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
                    case .shops:
                        ReturnsShopsScreen(model: feature.shops)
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

/// A label import the list started: from "+", or a file dropped on it.
struct ReturnsImportRequest: Identifiable {
    let id = UUID()
    let start: LabelImportScreen.Start
}

/// The list: the money on top, the filters, the returns in the server's `due` order.
struct ReturnsListScreen: View {
    let feature: ReturnsFeature
    @State private var importRequest: ReturnsImportRequest?
    @State private var addsWithoutLabel = false
    @State private var dropTargeted = false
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
                        ReturnsSummaryCard(words: format.summary(summary, spaceID: account.selection.spaceID))
                    }
                }
                Section {
                    Picker(L10n.Returns.List.filter, selection: Binding(get: { store.filter }, set: { filter in
                        Task { await store.show(filter: filter) }
                    })) {
                        ForEach(ReturnsFilter.allCases) { filter in
                            Text(Self.title(filter)).tag(filter)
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
            .overlay {
                if dropTargeted {
                    ReturnsDropOverlay()
                }
            }
            .dropDestination(for: ReturnsDroppedFile.self) { files, _ in
                guard store.mayAdd, let file = files.first else { return false }
                importRequest = ReturnsImportRequest(start: .file(file.url))
                return true
            } isTargeted: { dropTargeted = $0 && store.mayAdd }
        }
        .navigationTitle(L10n.Returns.List.title)
        .toolbar {
            ThuisShellToolbar()
            if store.mayAdd {
                ToolbarItem(placement: .primaryAction) {
                    Menu {
                        Button {
                            importRequest = ReturnsImportRequest(start: .choose)
                        } label: {
                            Label(L10n.Returns.List.importLabel, systemImage: "doc.viewfinder")
                        }
                        .accessibilityIdentifier("returns-add-import")
                        Button {
                            addsWithoutLabel = true
                        } label: {
                            Label(L10n.Returns.List.withoutLabel, systemImage: "square.and.pencil")
                        }
                        .accessibilityIdentifier("returns-add-without-label")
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
            if ReturnsDevLaunch.showsNewCase() { addsWithoutLabel = true }
            if let file = ReturnsDevLaunch.importFile() { importRequest = ReturnsImportRequest(start: .file(file)) }
        }
        #endif
        .sheet(isPresented: $addsWithoutLabel) {
            ReturnsNewCaseScreen(feature: feature) { caseID in
                addsWithoutLabel = false
                if let caseID { feature.navigation.open(caseID: caseID) }
            }
        }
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
        let hint = store.mayAdd ? L10n.Returns.List.emptyHint : L10n.Returns.List.emptyHintViewer
        switch store.filter {
        case .open:
            EmptyStateView(title: L10n.Returns.List.noOpen, message: hint, glyph: nil, identifier: "returns-empty")
        case .late:
            EmptyStateView(title: L10n.Returns.List.noLate, message: L10n.Returns.List.noLateHint, identifier: "returns-empty")
        case .done:
            EmptyStateView(title: L10n.Returns.List.noDone, message: "", identifier: "returns-empty")
        case .all:
            EmptyStateView(title: L10n.Returns.List.emptyTitle, message: hint, identifier: "returns-empty")
        }
    }

    static func title(_ filter: ReturnsFilter) -> String {
        switch filter {
        case .open: L10n.Returns.List.Filters.open
        case .late: L10n.Returns.List.Filters.late
        case .done: L10n.Returns.List.Filters.done
        case .all: L10n.Returns.List.Filters.all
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
            if let late = words.late {
                Label(late, systemImage: "exclamationmark.circle.fill")
                    .foregroundStyle(DesignColor.signal)
            }
            if let dropOff = words.dropOff {
                Label(dropOff, systemImage: "shippingbox")
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("returns-summary")
    }
}

/// One return in the list: title, shop, status in words, the next date, the amount.
struct ReturnsRow: View {
    let value: ReturnsCase
    let format: ReturnsFormat
    private let layout = LayoutScale()

    var body: some View {
        let due = format.due(value)
        let amount = format.rowAmount(value)
        let shape = layout.isStacked ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 12))
        shape {
            VStack(alignment: .leading, spacing: 3) {
                Text(value.title)
                    .font(.body.weight(.semibold))
                Text(value.shop?.name ?? L10n.Returns.List.noShop)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                Text(Self.statusLine(format.status(value.status), due: due))
                    .font(.subheadline)
            }
            if !layout.isStacked { Spacer(minLength: 8) }
            Text(amount ?? L10n.Returns.List.amountUnknown)
                .font(amount == nil ? .subheadline : .body.monospacedDigit())
                .foregroundStyle(amount == nil ? .secondary : .primary)
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }

    /// "Dropped off · Refund 27 days late", the second part in its tone's colour; one text, so
    /// it wraps as a sentence at large sizes.
    static func statusLine(_ status: String, due: ReturnsDueWords?) -> AttributedString {
        var line = AttributedString(status)
        guard let due else { return line }
        line += AttributedString(" · ")
        var words = AttributedString(due.text)
        words.foregroundColor = color(due.tone)
        line += words
        return line
    }

    static func color(_ tone: ReturnsDueWords.Tone) -> Color {
        switch tone {
        case .neutral: .secondary
        case .warning: ReturnsColor.warning
        case .late: DesignColor.signal
        case .good: ReturnsColor.good
        }
    }
}

/// "Drop the label here", over the list while a file is dragged onto it.
private struct ReturnsDropOverlay: View {
    var body: some View {
        RoundedRectangle(cornerRadius: 20)
            .strokeBorder(.tint, style: StrokeStyle(lineWidth: 3, dash: [10, 6]))
            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 20))
            .overlay {
                Label(L10n.Returns.List.dropHere, systemImage: "arrow.down.doc")
                    .font(.title3.weight(.semibold))
            }
            .padding(12)
            .allowsHitTesting(false)
            .accessibilityIdentifier("returns-drop-target")
    }
}

/// A PDF or picture dropped on the list (iPad drag and drop, Files in split view): copied out of
/// the drag's temporary file, for label editor's import.
struct ReturnsDroppedFile: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .pdf) { received in try copy(received.file) }
        FileRepresentation(importedContentType: .image) { received in try copy(received.file) }
    }

    static func copy(_ file: URL) throws -> ReturnsDroppedFile {
        let folder = FileManager.default.temporaryDirectory.appending(path: "returns-drop-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let target = folder.appending(path: file.lastPathComponent)
        try FileManager.default.copyItem(at: file, to: target)
        return ReturnsDroppedFile(url: target)
    }
}

/// The returns screens' two tones besides the signal red, dark enough to read as text on white
/// (4.5:1 and up) and light enough on black.
enum ReturnsColor {
    /// "Drop off by tomorrow", the printer's state before Print.
    static let warning = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 1.0, green: 0.74, blue: 0.33, alpha: 1)
            : UIColor(red: 0.6, green: 0.33, blue: 0.0, alpha: 1)
    })
    /// "Refunded", "Sent to the printer."
    static let good = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.4, green: 0.85, blue: 0.5, alpha: 1)
            : UIColor(red: 0.1, green: 0.45, blue: 0.2, alpha: 1)
    })
}
