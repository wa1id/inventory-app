import SwiftUI

/// Thuis: one composition root for the process (``ThuisContainer``), the session's root view as
/// the window's content, the scene phase routed to the session's features, every URL to core's
/// router and Home Screen quick actions through the scene delegate (docs/thuis/core.md).
@main
struct InventoryApp: App {
    @UIApplicationDelegateAdaptor(ShellAppDelegate.self) private var appDelegate
    @Environment(\.scenePhase) private var scenePhase
    @State private var container: ThuisContainer

    init() {
        // No I/O here: the Keychain and the cache are read from the root view's task.
        let container = ThuisContainer.live()
        _container = State(initialValue: container)
        let router = container.router
        #if DEBUG
        if LegacyShellLaunch.isRequested {
            LegacyShellLaunch.attachQuickActions()
            return
        }
        #endif
        ShellQuickActionInbox.shared.attach { router.quickAction($0) }
    }

    var body: some Scene {
        WindowGroup {
            #if DEBUG
            if let gallery = DebugGallery.requested {
                DebugGallery.view(named: gallery)
            } else if LegacyShellLaunch.isRequested {
                LegacyShellLaunch.root
            } else {
                root
            }
            #else
            root
            #endif
        }
        .onChange(of: scenePhase, initial: true) { _, phase in
            container.activityChanged(phase)
        }
    }

    private var root: some View {
        ThuisRootView()
            .environment(container)
            .onOpenURL { url in container.router.open(url) }
    }
}
