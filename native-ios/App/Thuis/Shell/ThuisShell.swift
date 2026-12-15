import AppCore
import InventoryStrings
import SwiftUI

/// The outer tab bar (core.md, "Tab bar"): Home, then one tab per `/me` module this build has, in
/// the server's order, with the server's icon and the app's own title. Account is a sheet from
/// the toolbar's account button on every tab.
struct ThuisShell: View {
    let scope: SignedInScope
    @Environment(ThuisContainer.self) private var container

    var body: some View {
        @Bindable var router = container.router
        let tabs = scope.tabs
        TabView(selection: $router.selectedTab) {
            Tab(L10n.Thuis.Tabs.home, systemImage: "house", value: ThuisTab.home) {
                NavigationStack {
                    ThuisHomeScreen()
                }
            }
            .badge(scope.notifications.unread)
            .accessibilityIdentifier("tab-thuis-home")

            ForEach(tabs, id: \.module.key) { tab in
                Tab(Self.title(for: tab.module.key), systemImage: tab.module.icon, value: ThuisTab.module(tab.module.key)) {
                    tab.views.tabRoot()
                }
                .accessibilityIdentifier("tab-thuis-\(tab.module.key.rawValue)")
            }
        }
        .tabViewStyle(.sidebarAdaptable)
        .modifier(ThuisBottomAccessory(accessory: accessory(tabs: tabs), anyAccessory: hasAnyAccessory(tabs: tabs)))
        .sheet(isPresented: $router.showsAccount) {
            AccountSheet()
                .environment(scope)
        }
        .sheet(item: $router.labelImport, onDismiss: { container.router.labelImportDismissed() }) { request in
            labelImport(request)
        }
        .overlay(alignment: .top) {
            ThuisNoticeBanner(scope: scope)
        }
        .onChange(of: tabs.map(\.module.key)) { _, keys in
            // A module that left `/me` takes its tab with it: back to Home.
            if case .module(let key) = router.selectedTab, !keys.contains(key) { router.selectedTab = .home }
        }
    }

    /// The app's own words for a module (`/me`'s title follows the account's language setting).
    static func title(for key: ThuisModuleKey) -> String {
        switch key {
        case .inventory: L10n.Inventory.tabTitle
        case .returns: L10n.Returns.tabTitle
        }
    }

    private func accessory(tabs: [(module: ThuisModule, views: any ThuisFeatureViews)]) -> AnyView? {
        guard case .module(let key) = container.router.selectedTab else { return nil }
        return tabs.first { $0.module.key == key }?.views.bottomAccessory()
    }

    private func hasAnyAccessory(tabs: [(module: ThuisModule, views: any ThuisFeatureViews)]) -> Bool {
        tabs.contains { $0.views.bottomAccessory() != nil }
    }

    @ViewBuilder
    private func labelImport(_ request: LabelImportRequest) -> some View {
        let finished: @MainActor () -> Void = { container.router.labelImportFinished() }
        if let flow = scope.feature(.returns)?.views.importLabel(request.file, finished: finished) {
            flow
        }
    }
}

/// The selected tab's accessory under the tab bar (inventory's Quick Snap). On iOS 26.0, where it
/// cannot be turned off, it is only attached when some feature has one.
private struct ThuisBottomAccessory: ViewModifier {
    let accessory: AnyView?
    let anyAccessory: Bool

    func body(content: Content) -> some View {
        if #available(iOS 26.1, *) {
            content.tabViewBottomAccessory(isEnabled: accessory != nil) { accessory }
        } else if anyAccessory {
            content.tabViewBottomAccessory { accessory }
        } else {
            content
        }
    }
}

/// The space switcher and the account button, on every tab's root (core.md, "Toolbar on every
/// tab"). Areas put it in their tab root's toolbar: `.toolbar { ThuisShellToolbar() }`.
struct ThuisShellToolbar: ToolbarContent {
    var body: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            SpaceSwitcherMenu()
        }
        ToolbarItem(placement: .topBarTrailing) {
            AccountButton()
        }
    }
}

/// "My spaces", each space (personal first, "View only" where they may only look), "All spaces"
/// for the admin; a check on the current choice.
struct SpaceSwitcherMenu: View {
    @Environment(SignedInScope.self) private var scope

    var body: some View {
        let switcher = scope.account.switcher
        let me = scope.account.me
        let title = switcher.title(for: me)
        Menu {
            if let me {
                let options = SpaceSwitcherModel.options(for: me)
                Picker(L10n.Thuis.Spaces.switcher, selection: Binding(
                    get: { switcher.selection },
                    set: { selection in
                        if let option = options.first(where: { $0.selection == selection }) { switcher.choose(option) }
                    }
                )) {
                    ForEach(options) { option in
                        // A second text is the menu item's subtitle ("View only", All's hint).
                        VStack(alignment: .leading) {
                            Text(option.title)
                            if let detail = option.detail { Text(detail) }
                        }
                        .tag(option.selection)
                        .accessibilityIdentifier("space-option-\(option.id.identifier)")
                    }
                }
                .pickerStyle(.inline)
            }
        } label: {
            HStack(spacing: 4) {
                Text(title)
                    .lineLimit(1)
                Image(systemName: "chevron.down")
                    .font(.caption.weight(.semibold))
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 4)
        }
        .accessibilityLabel(L10n.Thuis.Spaces.switcher)
        .accessibilityValue(L10n.Thuis.Spaces.showing(name: title))
        // A bar item stops growing at the bar's cap: at accessibility sizes a long press shows
        // it large, as the system's own bar items do.
        .accessibilityShowsLargeContentViewer {
            Image(systemName: "square.stack")
            Text(title)
        }
        .accessibilityIdentifier("space-switcher")
        .disabled(me == nil)
    }
}

/// The person's initials; opens Account.
struct AccountButton: View {
    @Environment(SignedInScope.self) private var scope
    @Environment(ThuisContainer.self) private var container

    var body: some View {
        let name = scope.account.me?.user.displayName ?? ""
        Button {
            container.router.showsAccount = true
        } label: {
            Initials(name: name, size: 30)
        }
        .accessibilityLabel(L10n.Thuis.Account.button(name: name))
        // The initials stop at 1.6 times their size in the bar; the Large Content Viewer shows
        // the name at accessibility sizes.
        .accessibilityShowsLargeContentViewer {
            Image(systemName: "person.crop.circle")
            Text(name)
        }
        .accessibilityIdentifier("account-button")
    }
}

/// A name's initials in a circle (no photos in build 19).
struct Initials: View {
    let name: String
    var size: CGFloat
    @ScaledMetric private var scale: CGFloat = 1

    var body: some View {
        Text(Self.initials(of: name))
            .font(.system(size: size * 0.42 * min(scale, 1.6), weight: .semibold, design: .rounded))
            // The accent is ink in light and pale in dark: the letters take the background's colour.
            .foregroundStyle(Color(uiColor: .systemBackground))
            .frame(width: size * min(scale, 1.6), height: size * min(scale, 1.6))
            .background(Circle().fill(Color.accentColor))
            .accessibilityHidden(true)
    }

    static func initials(of name: String) -> String {
        let words = name.split(whereSeparator: { $0.isWhitespace }).prefix(2)
        let letters = words.compactMap(\.first).map { String($0).uppercased() }.joined()
        return letters.isEmpty ? "?" : letters
    }
}

/// A one-line notice over the top of the shell (a space that went away), gone after 5 s.
private struct ThuisNoticeBanner: View {
    let scope: SignedInScope
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        if let notice = scope.notice {
            Text(notice)
                .font(.subheadline)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .glassEffect(.regular, in: .capsule)
                .padding(.horizontal, 24)
                .padding(.top, 8)
                .transition(.move(edge: .top).combined(with: .opacity))
                .accessibilityAddTraits(.isStaticText)
                .task(id: notice) {
                    AccessibilityNotification.Announcement(notice).post()
                    try? await Task.sleep(for: .seconds(voiceOver ? 8 : 5))
                    withAnimation { scope.notice = nil }
                }
                .onTapGesture { withAnimation { scope.notice = nil } }
                .accessibilityIdentifier("thuis-notice")
        }
    }
}

private extension SpaceSelection {
    /// A stable name for UI tests: `mine`, `all`, or the space's id.
    var identifier: String {
        switch self {
        case .mySpaces: "mine"
        case .all: "all"
        case .space(let id): id
        }
    }
}
