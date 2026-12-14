import AppCore
import InventoryAppModels
import SwiftUI

// TEMPORARY, owner: core. Today's whole inventory app inside the Inventory tab until inventory's
// own tab root lands (README, "Today's shell"). The one sanctioned cross-area edit: inventory
// deletes this file in the commit that adds `InventoryFeatureEntry` in App/Screens/Inventory/.
//
// The legacy app keeps running exactly as build 18 does, on its own database and its own
// navigation, with the same `AppContainer` for the whole process (signing out of Thuis never
// touches it). Links (`inventory://c/<token>`) and the Quick Snap quick action reach its router.

/// The inventory feature of this build: today's app.
@MainActor
enum InventoryFeatureEntry {
    static var entry: ThuisFeatureEntry? {
        ThuisFeatureEntry(key: .inventory, schemas: []) { _ in
            let host = LegacyInventoryHost.shared
            return ThuisFeatureParts(feature: LegacyInventoryFeature(host: host), views: LegacyInventoryViews(host: host))
        }
    }
}

/// Today's composition root, once per process (as build 18 made it in `InventoryApp`).
@MainActor
final class LegacyInventoryHost {
    static let shared = LegacyInventoryHost()

    let app: AppContainer

    private init() {
        let platform = ShellPlatform.live()
        #if DEBUG
        // `-demo YES`: the sample inventory in memory, for screenshots (see ShellDemo).
        if let demo = ShellDemo.makeContainer(platform: platform) {
            app = demo
            return
        }
        #endif
        app = AppContainer.live(platform: platform)
    }

    /// The scene's phase, as build 18 routed it.
    func activityChanged(_ phase: ScenePhase) {
        app.activityChanged(AppActivity(phase))
    }
}

/// The feature object for today's app: links and the quick action go to its router.
@MainActor
final class LegacyInventoryFeature: ThuisFeature {
    let key = ThuisModuleKey.inventory
    private let host: LegacyInventoryHost

    init(host: LegacyInventoryHost) {
        self.host = host
    }

    static func make(_ dependencies: ThuisDependencies) -> Self {
        Self(host: .shared)
    }

    func start() async {}
    func stop() {}
    func receive(_ message: EventStreamMessage) {}

    func open(_ url: URL) -> Bool {
        guard url.scheme?.lowercased() == "inventory" else { return false }
        return host.app.router.open(url)
    }

    func handleQuickAction(_ type: String) -> Bool {
        host.app.router.performQuickAction(type: type)
    }
}

/// The tab: today's boot gate and main shell, with its own tabs.
@MainActor
struct LegacyInventoryViews: ThuisFeatureViews {
    let key = ThuisModuleKey.inventory
    let host: LegacyInventoryHost

    func tabRoot() -> AnyView {
        AnyView(LegacyInventoryTab(app: host.app))
    }

    func homeCard() -> AnyView? { nil }
    func bottomAccessory() -> AnyView? { nil }
    func accountRows() -> AnyView? { nil }
}

private struct LegacyInventoryTab: View {
    let app: AppContainer

    var body: some View {
        RootView()
            .shellEnvironment(app)
            // Today's tab bar sits inside the Inventory tab: keep it clear of the outer one.
            .padding(.bottom, 16)
    }
}

#if DEBUG
/// `-legacyShell YES` (Debug only): today's app alone, as build 18 showed it, without the Thuis
/// shell around it. Today's UI tests (UITests/*.swift) launch with it so they keep testing the
/// screens they were written for; inventory removes it with this file when its tab root and its
/// own UI tests land.
@MainActor
enum LegacyShellLaunch {
    static var isRequested: Bool {
        UserDefaults.standard.bool(forKey: "legacyShell")
    }

    /// Home Screen quick actions go straight to today's router.
    static func attachQuickActions() {
        let router = LegacyInventoryHost.shared.app.router
        ShellQuickActionInbox.shared.attach { _ = router.performQuickAction(type: $0) }
    }

    static var root: some View {
        let app = LegacyInventoryHost.shared.app
        return RootView()
            .shellEnvironment(app)
            .onOpenURL { url in _ = app.router.open(url) }
    }
}
#endif

extension AppActivity {
    /// SwiftUI's scene phase as the models see it.
    init(_ phase: ScenePhase) {
        switch phase {
        case .active: self = .active
        case .background: self = .background
        case .inactive: self = .inactive
        @unknown default: self = .inactive
        }
    }
}
