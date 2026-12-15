import AppCore
import FeatureInventory
import Foundation
import InventoryStorage
import InventoryStrings
import SwiftUI
import ThuisAPI
import UIKit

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
        /// Build 18's database could not be read (locked, damaged): nothing was changed, and the
        /// person may try again (never "Nothing added yet", which reads as "it is all gone").
        case unreadable
    }

    /// What reading the copy gave.
    private enum ReadOutcome: Sendable {
        case read(LegacyInventorySnapshot)
        case failed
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
    private var snapshotTask: Task<ReadOutcome, Never>?
    /// A cut-off import goes on by itself once the copy is read.
    private var addsWhenReady = false
    /// A cut-off import is resumed once per launch, not each time the Home card appears.
    private static var resumedThisLaunch = false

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

    /// After the first sign-in on this phone: the offer, once. An import that was cut off (a
    /// lock, a kill, the network) goes on at the next launch instead (migration.md, step 4).
    func offerOnce() async {
        if isOpen, !Self.resumedThisLaunch, importer.wasCutOff() {
            Self.resumedThisLaunch = true
            resume()
            return
        }
        guard isOpen, !defaults.bool(forKey: Self.offeredKey) else { return }
        defaults.set(true, forKey: Self.offeredKey)
        prepare()
        isPresented = true
    }

    /// The sheet again, adding to the space the cut-off run went to, by itself once the copy is
    /// read: the bundles go again (idempotent) and only the photos still missing are sent.
    func resume() {
        prepare()
        if let space = importer.cutOffSpace(), targetIsFixed ? space == target : pickerChoices.contains(where: { $0.id == space }) {
            target = space
        }
        addsWhenReady = true
        isPresented = true
    }

    /// Reads the copy (counts and rows) in the background.
    func prepare() {
        if case .done = phase { return }
        guard snapshotTask == nil, let file else { return }
        phase = .reading
        snapshotTask = Task.detached(priority: .userInitiated) {
            do {
                return .read(try await LegacyInventorySnapshot.read(file: file))
            } catch {
                return .failed
            }
        }
        Task {
            let outcome = await snapshotTask?.value ?? .failed
            switch outcome {
            case .read(let snapshot) where !snapshot.isEmpty:
                phase = .ready(snapshot)
                if addsWhenReady {
                    addsWhenReady = false
                    await add()
                }
            case .read:
                phase = .nothing
                // Read, and nothing of the person's in it: no offer to keep in Account.
                isOpen = false
                snapshotTask = nil
            case .failed:
                // Not read: the offer stays (Account keeps it too) and can be tried again.
                phase = .unreadable
                addsWhenReady = false
                snapshotTask = nil
            }
        }
        target = defaultTarget()
    }

    /// "Try again" after the copy could not be read.
    func retryRead() {
        guard case .unreadable = phase else { return }
        snapshotTask = nil
        prepare()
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
        // A short lock or a switch to another app does not cut the run off; what iOS stops is
        // resumed at the next launch.
        let background = ImportBackgroundTask()
        background.begin()
        defer { background.end() }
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

/// The time iOS gives a run that goes on in the background.
@MainActor
private final class ImportBackgroundTask {
    private var id = UIBackgroundTaskIdentifier.invalid

    func begin() {
        id = UIApplication.shared.beginBackgroundTask(withName: "thuis.inventory.import") { [weak self] in
            MainActor.assumeIsolated { self?.end() }
        }
    }

    func end() {
        guard id != .invalid else { return }
        UIApplication.shared.endBackgroundTask(id)
        id = .invalid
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
                case .unreadable:
                    Section {
                        Text(L10n.Inventory.ImportOffer.unreadable)
                        Button(L10n.Inventory.ImportOffer.tryAgain) { model.retryRead() }
                            .accessibilityIdentifier("inventory-import-read-again")
                    }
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
            } else if model.pickerChoices.isEmpty {
                // Why Add cannot be pressed: no space this person may add to.
                Text(L10n.Inventory.ImportOffer.noSpace)
                    .foregroundStyle(.secondary)
                    .accessibilityIdentifier("inventory-import-no-space")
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
        if summary.photosMissing > 0 || summary.photosRefused > 0 {
            Section {
                if summary.photosMissing > 0 {
                    Text(L10n.Inventory.ImportOffer.photosMissing(count: summary.photosMissing))
                }
                if summary.photosRefused > 0 {
                    Text(L10n.Inventory.ImportOffer.photosRefused(count: summary.photosRefused))
                }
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
