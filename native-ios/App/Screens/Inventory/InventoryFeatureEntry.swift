import AppCore
import FeatureInventory
import InventoryAppModels
import InventoryCore
import InventoryStorage
import InventoryStrings
import SwiftUI

// Owner: inventory (docs/thuis/inventory.md, "Owns"). The Inventory tab in Thuis: the feature
// (FeatureInventory) and the screens of build 18 over it, through one `AppContainer` per
// signed-in person in its Thuis mode (`AppContainer.thuis`).

/// The inventory feature of this build.
@MainActor
enum InventoryFeatureEntry {
    static var entry: ThuisFeatureEntry? {
        var entry = ThuisFeatureEntry(key: .inventory, schemas: [InventoryCacheSchema.self]) { dependencies in
            let feature = InventoryFeature.make(dependencies)
            let app = InventoryTabHost.makeContainer(feature: feature)
            let host = InventoryTabHost(feature: feature, app: app, dependencies: dependencies)
            return ThuisFeatureParts(feature: feature, views: InventoryFeatureViews(host: host))
        }
        // Downloaded photos are the person's household's pictures, and the captures are theirs:
        // both go at sign-out.
        entry.eraseFiles = {
            try? FileManager.default.removeItem(at: InventoryPhotoFiles.defaultDirectory)
            try? FileManager.default.removeItem(at: AppContainer.thuisCaptureRoot)
        }
        #if DEBUG
        entry.demoResponder = InventoryDemoResponder()
        #endif
        return entry
    }
}

/// One signed-in person's inventory: the feature, the screens' container and the import offer.
@MainActor
@Observable
final class InventoryTabHost {
    let feature: InventoryFeature
    let app: AppContainer
    let importOffer: InventoryImportOfferModel

    init(feature: InventoryFeature, app: AppContainer, dependencies: ThuisDependencies) {
        self.feature = feature
        self.app = app
        #if DEBUG
        let legacyFile = InventoryImportDemo.show == "importOffer" ? InventoryImportDemo.file : LegacyInventoryProbe.liveFile
        #else
        let legacyFile = LegacyInventoryProbe.liveFile
        #endif
        importOffer = InventoryImportOfferModel(feature: feature, dependencies: dependencies, file: legacyFile)
        // Links and the Quick Snap quick action reach the screens' router.
        feature.openLabel = { [weak app] token in
            guard let app, let url = URL(string: formatQrPayload(token)) else { return }
            _ = app.router.open(url)
        }
        feature.openQuickSnap = { [weak app] in
            _ = app?.router.performQuickAction(type: InventoryFeature.quickSnapAction)
        }
    }

    /// The screens' container: Thuis mode, in demo mode with onboarding done unless asked for.
    static func makeContainer(feature: InventoryFeature) -> AppContainer {
        let app = makeScreensContainer(feature: feature)
        // A capture is needed only until its item has its own copy or the server has it: what is
        // a day old belongs to nothing (an Add sheet keeps its photo for half an hour). Only
        // Thuis's own capture folder, never a demo's.
        let photos = app.imageStore
        if app.photoPathResolver.documents == AppContainer.thuisCaptureRoot {
            Task.detached(priority: .utility) {
                photos.deletePhotos(writtenBefore: Date(timeIntervalSinceNow: -24 * 3600))
            }
        }
        return app
    }

    private static func makeScreensContainer(feature: InventoryFeature) -> AppContainer {
        let platform = ShellPlatform.live()
        #if DEBUG
        // `-demo YES -legacyShell YES` (build 18's UI tests): the Inventory tab runs build 18's
        // screens on its seeded in-memory database (``ShellDemo``), writes included, inside the
        // Thuis shell. Never in Release.
        if ThuisDevLaunch.isDemo, UserDefaults.standard.bool(forKey: "legacyShell"),
           let local = ShellDemo.makeContainer(platform: platform) {
            return local
        }
        if ThuisDevLaunch.isDemo {
            let onboarded = !UserDefaults.standard.bool(forKey: "demoOnboarding")
            let preferences = InMemoryPreferences(onboarded ? [PreferenceKey.onboardingCompleted: "true"] : [:])
            return AppContainer.thuis(feature: feature, platform: platform, preferences: preferences)
        }
        #endif
        return AppContainer.thuis(feature: feature, platform: platform)
    }

    /// Whether the person may add anything anywhere (Quick Snap's accessory, Add).
    var mayWrite: Bool {
        !feature.visibility.writableSpaces.isEmpty
    }
}

/// The views the Thuis shell shows for inventory.
@MainActor
struct InventoryFeatureViews: ThuisFeatureViews {
    let key = ThuisModuleKey.inventory
    let host: InventoryTabHost

    func tabRoot() -> AnyView {
        AnyView(InventoryTabRoot(host: host))
    }

    func homeCard() -> AnyView? {
        AnyView(InventoryHomeCard(host: host))
    }

    /// The section bar (build 18's tabs, with Add and its Quick Snap long press): a tab bar
    /// inside the tab would show two bars (docs/thuis/inventory.md, "The tab").
    /// The sections, once build 18's gate shows the main shell: not under the boot screen or
    /// How it works. Core reads this in its body, so the gate's change brings the bar back. Before
    /// iOS 26.1 core attaches the accessory by whether any tab has one, so there it stays, disabled.
    func bottomAccessory() -> AnyView? {
        let ready = host.app.boot.phase == .main
        if #available(iOS 26.1, *), !ready { return nil }
        return AnyView(InventorySectionBar(app: host.app, mayWrite: host.mayWrite).disabled(!ready))
    }

    func accountRows() -> AnyView? {
        AnyView(InventoryAccountRows(host: host))
    }
}

/// The Inventory tab: build 18's boot gate and tabs over the server's repositories, with the
/// space switcher and the account button on every root screen.
struct InventoryTabRoot: View {
    let host: InventoryTabHost

    var body: some View {
        RootView()
            .shellEnvironment(host.app)
            .environment(\.inventoryPhotoSource, InventoryPhotoSource(files: host.feature.photoFiles))
            .environment(\.showsThuisToolbar, true)
    }
}

extension EnvironmentValues {
    /// Whether the tab stacks put Thuis's space switcher and account button in their root
    /// screens' toolbars (set by ``InventoryTabRoot``; off in previews and build 18's tests).
    @Entry var showsThuisToolbar = false
}

/// ``ThuisShellToolbar`` on a tab root when the Thuis shell is around it.
struct InventoryShellToolbar: ViewModifier {
    @Environment(\.showsThuisToolbar) private var shows

    func body(content: Content) -> some View {
        if shows {
            content.toolbar { ThuisShellToolbar() }
        } else {
            content
        }
    }
}

/// Home's card (`/me` module `home_card`): the newest items, and the way to the inventory. Home
/// is what shows after signing in, so the import offer (migration.md) is presented from here.
struct InventoryHomeCard: View {
    let host: InventoryTabHost
    @Environment(ThuisContainer.self) private var container
    @State private var recent: [ItemWithContext] = []
    @State private var loaded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(L10n.Inventory.HomeCard.title)
                .font(.headline)
                .accessibilityAddTraits(.isHeader)
            if loaded, recent.isEmpty {
                Text(L10n.Inventory.HomeCard.empty)
                    .foregroundStyle(.secondary)
            }
            ForEach(recent, id: \.id) { row in
                Button {
                    open(row)
                } label: {
                    HStack(spacing: 12) {
                        Thumb(uri: row.photoThumbUri ?? row.photoUri, size: 40)
                        VStack(alignment: .leading, spacing: 2) {
                            // A Quick Snap shot not named yet: build 18's "Needs a name".
                            if ItemRowText.isUnnamed(row.item.name) {
                                Text(verbatim: L10n.Entities.unnamedItem)
                                    .foregroundStyle(.secondary)
                            } else {
                                Text(verbatim: row.item.name)
                                    .foregroundStyle(.primary)
                                    .lineLimit(2)
                            }
                            // The app's own name for the drop zone, whatever the server stores
                            // (inventory.md): "Wachtrij" in Dutch, as in the tab.
                            Text(verbatim: PlaceRowText.isDropZone(row) ? L10n.Where.dropZone : row.containerName ?? row.spaceName)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                        Spacer(minLength: 0)
                    }
                    .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("inventory-home-card-item")
            }
            Button(L10n.Inventory.HomeCard.showAll) {
                container.router.selectedTab = .module(.inventory)
            }
            .accessibilityIdentifier("inventory-home-card-open")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        // Its whole height in Home's list row, whatever arrives later: at the accessibility
        // sizes the row otherwise cut the words to one line under an empty band.
        .fixedSize(horizontal: false, vertical: true)
        .environment(\.inventoryPhotoSource, InventoryPhotoSource(files: host.feature.photoFiles))
        .task(id: host.app.database.revision) {
            recent = (try? await host.feature.repositories.items.listRecent(limit: 3)) ?? []
            loaded = true
        }
        .task {
            #if DEBUG
            if InventoryImportDemo.show == "importOffer" {
                await host.importOffer.showDemo()
                return
            }
            #endif
            await host.importOffer.offerOnce()
        }
        .sheet(isPresented: Binding(
            get: { host.importOffer.isPresented },
            set: { if !$0 { host.importOffer.dismissed() } }
        )) {
            InventoryImportOfferSheet(model: host.importOffer)
        }
    }
}

extension InventoryHomeCard {
    /// The Inventory tab, its Home section, with the item on top.
    private func open(_ row: ItemWithContext) {
        container.router.selectedTab = .module(.inventory)
        let router = host.app.router
        router.selectTab(.home)
        router.push(.item(id: row.item.id, filing: false))
    }
}

/// Inventory's rows in Account: its settings, and the import offer while it is open.
struct InventoryAccountRows: View {
    let host: InventoryTabHost
    @State private var showsOffer = false
    /// `-inventoryShow settings` (Debug screenshots): core owns Account's path, so the screen
    /// opens in a sheet there.
    @State private var showsSettings = false

    var body: some View {
        NavigationLink {
            InventorySettingsScreen(host: host)
        } label: {
            Label(L10n.Inventory.settingsRow, systemImage: "shippingbox")
        }
        .accessibilityIdentifier("account-inventory-settings")
        #if DEBUG
        .task { showsSettings = InventoryImportDemo.show == "settings" }
        .sheet(isPresented: $showsSettings) {
            NavigationStack { InventorySettingsScreen(host: host) }
        }
        #endif
        if host.importOffer.isOpen {
            Button {
                host.importOffer.prepare()
                showsOffer = true
            } label: {
                Label(L10n.Inventory.ImportOffer.accountRow, systemImage: "square.and.arrow.down")
            }
            .accessibilityIdentifier("account-inventory-import")
            .sheet(isPresented: $showsOffer) {
                InventoryImportOfferSheet(model: host.importOffer)
            }
        }
    }
}
