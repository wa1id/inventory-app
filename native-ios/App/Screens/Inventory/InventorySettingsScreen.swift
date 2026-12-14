import AppCore
import FeatureInventory
import InventoryAppModels
import InventoryStrings
import SwiftUI

/// Inventory settings, from Account (docs/thuis/inventory.md, "Screens that change"): how the
/// inventory works, the import offer while it is open, and what this phone holds. Build 18's
/// household, backup and privacy rows are gone (sign-in and core's Privacy replace them).
struct InventorySettingsScreen: View {
    let host: InventoryTabHost
    @Environment(ThuisContainer.self) private var container
    @State private var showsOffer = false
    @State private var facts: [(String, String)] = []

    var body: some View {
        Form {
            Section(L10n.Settings.help) {
                Button {
                    // The gate swaps the Inventory tab to onboarding by itself.
                    host.app.onboarding.replay()
                    container.router.showsAccount = false
                    container.router.selectedTab = .module(.inventory)
                } label: {
                    Label(L10n.Settings.howItWorks, systemImage: "info.circle")
                }
                .accessibilityIdentifier("settings-replay")
            }
            if host.importOffer.isOpen {
                Section {
                    Button {
                        host.importOffer.prepare()
                        showsOffer = true
                    } label: {
                        Label(L10n.Inventory.ImportOffer.accountRow, systemImage: "square.and.arrow.down")
                    }
                    .accessibilityIdentifier("settings-import")
                }
            }
            Section(L10n.Settings.technical) {
                ForEach(facts, id: \.0) { fact in
                    LabeledContent(fact.0, value: fact.1)
                }
            }
        }
        .navigationTitle(L10n.Inventory.settingsRow)
        .navigationBarTitleDisplayMode(.inline)
        .accessibilityIdentifier("screen-inventory-settings")
        .sheet(isPresented: $showsOffer) {
            InventoryImportOfferSheet(model: host.importOffer)
        }
        .task(id: host.app.database.revision) { await loadFacts() }
    }

    private func loadFacts() async {
        let feature = host.feature
        let items = (try? await feature.repositories.items.countAll()) ?? 0
        let unsorted = (try? await feature.repositories.items.countUnsorted()) ?? 0
        var facts: [(String, String)] = [
            (L10n.Inventory.ImportOffer.items, items.formatted()),
            (L10n.Tabs.dropZone, unsorted.formatted()),
        ]
        let waiting = feature.unsentCount()
        if waiting > 0 { facts.append((L10n.Inventory.Drafts.waiting, waiting.formatted())) }
        if let synced = feature.lastSynced {
            facts.append((L10n.Inventory.Sync.updated, synced.formatted(date: .abbreviated, time: .shortened)))
        }
        self.facts = facts
    }
}
