import AppCore
import FeatureInventory
import Foundation
import InventoryStorage
import InventoryStrings
import SwiftUI
import ThuisAPI

/// The import offer (docs/thuis/migration.md): what build 18 kept on this phone, added to a Thuis
/// space. The legacy database is only read, through a migrated copy; the import is idempotent, so
/// "Try again" sends the same bundles and only the photos still missing.
@MainActor
@Observable
final class InventoryImportOfferModel {
    enum Phase {
        case reading
        case ready(LegacyInventorySnapshot)
        case adding(LegacyInventorySnapshot)
        case failed(LegacyInventorySnapshot)
        case done(InventoryImportSummary)
        case nothing
    }

    private(set) var phase: Phase = .reading
    /// The automatic offer after signing in is showing.
    var isPresented = false
    /// The space the rows go to.
    var target: String?
    /// The legacy database has rows and this person has not finished an import from this phone.
    private(set) var isOpen = false

    private let feature: InventoryFeature
    private let dependencies: ThuisDependencies
    private let importer: InventoryImporter
    private let file: URL?
    private let defaults: UserDefaults
    private var snapshotTask: Task<LegacyInventorySnapshot?, Never>?

    /// Set once the phone offered the import on its own (it is never offered to a second person
    /// without them choosing it in Account).
    static let offeredKey = "thuis.import.offered"

    init(feature: InventoryFeature, dependencies: ThuisDependencies, file: URL? = LegacyInventoryProbe.liveFile, defaults: UserDefaults = .standard) {
        self.feature = feature
        self.dependencies = dependencies
        self.file = file
        self.defaults = defaults
        importer = InventoryImporter(
            client: dependencies.client,
            uploader: InventoryPhotoUploader(client: dependencies.client, files: feature.photoFiles),
            localDirectory: dependencies.localDataDirectory,
            userID: dependencies.account.userID,
            defaults: defaults
        )
        #if DEBUG
        if ThuisDevLaunch.isDemo { return }
        #endif
        isOpen = !importer.isDone() && LegacyInventoryProbe.hasInventory(at: file)
    }

    #if DEBUG
    /// `-inventoryShow importOffer`: the sample inventory written to the scratch database, offered.
    func showDemo() async {
        await InventoryImportDemo.write()
        isOpen = LegacyInventoryProbe.hasInventory(at: file)
        prepare()
        isPresented = true
    }
    #endif

    /// After the first sign-in on this phone: the offer, once.
    func offerOnce() async {
        guard isOpen, !defaults.bool(forKey: Self.offeredKey) else { return }
        defaults.set(true, forKey: Self.offeredKey)
        prepare()
        isPresented = true
    }

    /// Reads the copy (counts and rows) in the background.
    func prepare() {
        if case .done = phase { return }
        guard snapshotTask == nil, let file else { return }
        phase = .reading
        snapshotTask = Task.detached(priority: .userInitiated) {
            try? await LegacyInventorySnapshot.read(file: file)
        }
        Task {
            let snapshot = await snapshotTask?.value
            if let snapshot, !snapshot.isEmpty {
                phase = .ready(snapshot)
            } else {
                phase = .nothing
                // Read, and nothing of the person's in it: no offer to keep in Account.
                if snapshot != nil { isOpen = false }
                snapshotTask = nil
            }
        }
        target = defaultTarget()
    }

    func dismissed() {
        isPresented = false
    }

    // MARK: Which space (migration.md, "Which space")

    /// A paired phone: its household session is still in the Keychain, or it joined before.
    var wasPaired: Bool {
        HouseholdSessionStore(keychain: ExpoCompatibleKeychain()).load() != nil
            || UserDefaults.standard.string(forKey: PreferenceKey.householdJoinedBefore) != nil
    }

    /// The shared space named Home, when the person may add to it.
    var homeSpace: MeSpaceChoice? {
        choices.first { $0.kind == .shared && $0.name.caseInsensitiveCompare("Home") == .orderedSame }
    }

    /// The spaces the person may write inventory in; the personal one first.
    var choices: [MeSpaceChoice] {
        guard let me = dependencies.account.me else { return [] }
        return me.writableSpaces(for: InventoryVisibility.writePermission)
            .map { MeSpaceChoice(id: $0.id, name: $0.name, kind: $0.kind) }
            .sorted { ($0.kind == .personal ? 0 : 1) < ($1.kind == .personal ? 0 : 1) }
    }

    /// Paired to Home, fixed; else the picker (without the personal space when a paired phone has
    /// no Home it may write in).
    var targetIsFixed: Bool {
        wasPaired && homeSpace != nil
    }

    var pickerChoices: [MeSpaceChoice] {
        wasPaired ? choices.filter { $0.kind != .personal } : choices
    }

    private func defaultTarget() -> String? {
        if wasPaired, let home = homeSpace { return home.id }
        let options = pickerChoices
        return options.first { $0.kind == .personal }?.id ?? options.first?.id
    }

    // MARK: Adding

    func add() async {
        guard let target else { return }
        let snapshot: LegacyInventorySnapshot
        switch phase {
        case .ready(let ready), .failed(let ready): snapshot = ready
        default: return
        }
        phase = .adding(snapshot)
        do {
            let summary = try await importer.run(snapshot, spaceID: target)
            phase = .done(summary)
            isOpen = false
            await feature.sync(.afterWrite)
        } catch {
            phase = .failed(snapshot)
        }
    }
}

/// A space the import can go to.
struct MeSpaceChoice: Identifiable, Hashable {
    let id: String
    let name: String
    let kind: Components.Schemas.SpaceKind
}

/// The offer: counts, the target, "Add to Thuis" and "Not now"; then the report.
struct InventoryImportOfferSheet: View {
    @Bindable var model: InventoryImportOfferModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                switch model.phase {
                case .reading:
                    Section { ProgressView().frame(maxWidth: .infinity) }
                case .nothing:
                    Section { Text(L10n.Inventory.HomeCard.empty) }
                case .ready(let snapshot), .adding(let snapshot), .failed(let snapshot):
                    offer(snapshot)
                case .done(let summary):
                    report(summary)
                }
            }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { toolbar }
            .interactiveDismissDisabled(isAdding)
        }
        .accessibilityIdentifier("inventory-import-offer")
    }

    private var title: String { Self.title(for: model.phase) }

    /// The navigation title: the report's once done, otherwise the sheet's short title, which fits
    /// beside Not now on an iPhone SE in Dutch too (the Account row's longer wording did not).
    static func title(for phase: InventoryImportOfferModel.Phase) -> String {
        if case .done = phase { return L10n.Inventory.ImportOffer.reportTitle }
        return L10n.Inventory.ImportOffer.screenTitle
    }

    private var isAdding: Bool {
        if case .adding = model.phase { return true }
        return false
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        switch model.phase {
        case .done, .nothing:
            ToolbarItem(placement: .confirmationAction) {
                Button(L10n.Inventory.ImportOffer.done) { dismiss() }
                    .accessibilityIdentifier("inventory-import-done")
            }
        default:
            ToolbarItem(placement: .cancellationAction) {
                Button(L10n.Inventory.ImportOffer.notNow) { dismiss() }
                    .disabled(isAdding)
                    .accessibilityIdentifier("inventory-import-not-now")
            }
        }
    }

    @ViewBuilder
    private func offer(_ snapshot: LegacyInventorySnapshot) -> some View {
        Section {
            Text(L10n.Inventory.ImportOffer.title).font(.headline)
            Text(L10n.Inventory.ImportOffer.body).foregroundStyle(.secondary)
        }
        Section {
            let counts = snapshot.counts
            LabeledContent(L10n.Inventory.ImportOffer.places, value: counts.places.formatted())
            LabeledContent(L10n.Inventory.ImportOffer.containers, value: counts.containers.formatted())
            LabeledContent(L10n.Inventory.ImportOffer.items, value: counts.items.formatted())
            LabeledContent(L10n.Inventory.ImportOffer.photos, value: counts.photos.formatted())
        }
        Section {
            if model.targetIsFixed, let home = model.homeSpace {
                LabeledContent(L10n.Inventory.ImportOffer.space, value: home.name)
                Text(L10n.Inventory.ImportOffer.pairedHome).font(.footnote).foregroundStyle(.secondary)
            } else {
                Picker(L10n.Inventory.ImportOffer.space, selection: $model.target) {
                    ForEach(model.pickerChoices) { choice in
                        Text(choice.name).tag(Optional(choice.id))
                    }
                }
                .accessibilityIdentifier("inventory-import-space")
            }
        }
        Section {
            if case .failed = model.phase {
                Text(L10n.Inventory.ImportOffer.failed).foregroundStyle(.red)
            }
            Button {
                Task { await model.add() }
            } label: {
                HStack {
                    Text(buttonTitle).font(.body.weight(.semibold))
                    if isAdding {
                        Spacer()
                        ProgressView()
                    }
                }
            }
            .disabled(isAdding || model.target == nil)
            .accessibilityIdentifier("inventory-import-add")
        }
    }

    private var buttonTitle: String {
        switch model.phase {
        case .adding: L10n.Inventory.ImportOffer.adding
        case .failed: L10n.Inventory.ImportOffer.tryAgain
        default: L10n.Inventory.ImportOffer.add
        }
    }

    @ViewBuilder
    private func report(_ summary: InventoryImportSummary) -> some View {
        Section {
            // Only what was added: "Added 0 items" three times says nothing on a second run.
            if summary.created.items > 0 { Text(L10n.Inventory.ImportOffer.addedItems(count: summary.created.items)) }
            if summary.created.containers > 0 {
                Text(L10n.Inventory.ImportOffer.addedContainers(count: summary.created.containers))
            }
            if summary.created.places > 0 { Text(L10n.Inventory.ImportOffer.addedPlaces(count: summary.created.places)) }
            let unchanged = summary.unchanged.items + summary.unchanged.containers + summary.unchanged.places
                + summary.updated.items + summary.updated.containers + summary.updated.places
            if unchanged > 0 {
                Text(L10n.Inventory.ImportOffer.unchanged(count: unchanged)).foregroundStyle(.secondary)
            }
        }
        if !summary.shortCodesChanged.isEmpty {
            Section {
                Text(L10n.Inventory.ImportOffer.shortCodes(count: summary.shortCodesChanged.count))
                ForEach(summary.shortCodesChanged, id: \.containerId) { change in
                    Text(L10n.Inventory.ImportOffer.newCode(name: change.old, code: change.new))
                        .font(.footnote.monospaced())
                }
            }
        }
        let skipped = summary.skipped.sorted { $0.key.rawValue < $1.key.rawValue }
        if !skipped.isEmpty {
            Section(L10n.Inventory.ImportOffer.notAdded(count: skipped.reduce(0) { $0 + $1.value.count })) {
                ForEach(skipped, id: \.key) { reason, names in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(Self.words(for: reason))
                        let named = names.filter { !$0.isEmpty }
                        if !named.isEmpty {
                            Text(named.joined(separator: ", ")).font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
        if summary.photosMissing > 0 {
            Section {
                Text(L10n.Inventory.ImportOffer.photosMissing(count: summary.photosMissing))
            }
        }
    }

    static func words(for reason: Components.Schemas.InventoryImportSkipReason) -> String {
        switch reason {
        case .elsewhere: L10n.Inventory.ImportOffer.Skipped.elsewhere
        case .deleted: L10n.Inventory.ImportOffer.Skipped.deleted
        case .parentMissing: L10n.Inventory.ImportOffer.Skipped.parentMissing
        case .invalid: L10n.Inventory.ImportOffer.Skipped.invalid
        case .tokenInUse: L10n.Inventory.ImportOffer.Skipped.tokenInUse
        case .containerHasLabel: L10n.Inventory.ImportOffer.Skipped.containerHasLabel
        }
    }
}
