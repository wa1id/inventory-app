import InventoryAppModels
import InventoryStrings
import SwiftUI

/// The Inventory tab's insides in Thuis (docs/thuis/inventory.md, "The tab"): build 18's tabs
/// become sections of one tab. The selected section's stack fills the tab; the section bar sits
/// in the tab bar's accessory (``InventorySectionBar``), so there is never a tab bar inside the
/// tab bar. The router is build 18's: each section keeps its own path, Add presents the Add sheet
/// and its long press opens Quick Snap, links and quick actions land as before.
struct InventorySectionsShell: View {
    @Environment(AppContainer.self) private var app
    /// Whether the Inventory tab shows (core's tab view keeps it while another tab is in front).
    @State private var shown = false

    var body: some View {
        let router = app.router
        let dropZone = app.dropZone
        ZStack {
            switch router.selectedTab {
            case .home, .add:
                ShellTabStack(tab: .home) { HomeScreen() }
            case .spaces:
                ShellTabStack(tab: .spaces) { SpacesScreen() }
            case .scan:
                ShellTabStack(tab: .scan) { ScanScreen() }
            case .dropZone:
                ShellTabStack(tab: .dropZone) { DropZoneScreen() }
            }
        }
        // The Scan section's root draws on black (the camera): an iPad's top bar and sidebar go
        // dark over it, so the selected tab's ink stays readable.
        .background {
            InventoryCameraChrome(dark: shown && router.selectedTab == .scan && router.path(.scan).isEmpty)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
        .modifier(ShellModalPresentation(level: 0))
        .onChange(of: router.isTabShellFocused, initial: true) { _, focused in
            dropZone.focusChanged(focused, revision: app.database.revision)
        }
        .onChange(of: router.isFocused(.tabRoot(.home)), initial: true) { _, focused in
            router.searchFocus.homeFocusChanged(focused)
        }
        .onChange(of: app.database.revision) { _, revision in
            dropZone.revisionChanged(revision)
        }
        .onDisappear {
            shown = false
            dropZone.focusChanged(false)
        }
        .onAppear {
            shown = true
            dropZone.focusChanged(router.isTabShellFocused, revision: app.database.revision)
        }
    }
}

/// Build 18's tab bar as the Inventory tab's accessory: Home, Locations, Add (touch and hold:
/// Quick Snap), Scan and the drop zone with what waits there. Add is left out for a person who
/// may not add anywhere.
struct InventorySectionBar: View {
    let app: AppContainer
    let mayWrite: Bool
    @Environment(\.tabViewBottomAccessoryPlacement) private var placement

    var body: some View {
        let router = app.router
        let waiting = app.dropZone.loading ? 0 : app.dropZone.count
        HStack(spacing: 0) {
            section(.home, router: router)
            section(.spaces, router: router)
            if mayWrite {
                // A tap adds, a 350 ms press opens Quick Snap (never both, as build 18's tab).
                item(.add, selected: false)
                    .onTapGesture { router.selectTab(.add) }
                    .onLongPressGesture(minimumDuration: 0.35) { router.addLongPressed() }
                    .accessibilityElement(children: .ignore)
                    .accessibilityAddTraits(.isButton)
                    .accessibilityAction { router.selectTab(.add) }
                    .accessibilityLabel(AppTab.add.accessibilityLabel())
                .accessibilityHint(L10n.Inventory.Sections.addHint)
                .accessibilityAction(named: L10n.Tabs.quickSnapAction) { router.addLongPressed() }
                .accessibilityIdentifier(AppTab.add.accessibilityIdentifier)
            }
            section(.scan, router: router)
            section(.dropZone, router: router, waiting: waiting)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(L10n.Inventory.Sections.label)
    }

    private func section(_ tab: AppTab, router: Router, waiting: Int = 0) -> some View {
        let selected = router.selectedTab == tab || (tab == .home && router.selectedTab == .add)
        return Button {
            router.selectTab(tab)
        } label: {
            item(tab, selected: selected, waiting: waiting)
        }
        .accessibilityLabel(tab.accessibilityLabel(waiting: waiting))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier(tab.accessibilityIdentifier)
    }

    private func item(_ tab: AppTab, selected: Bool, waiting: Int = 0) -> some View {
        VStack(spacing: 1) {
            Image(systemName: tab.systemImage)
                .font(.system(size: 17, weight: selected ? .semibold : .regular))
                .overlay(alignment: .topTrailing) {
                    if let badge = AppTab.badgeText(waiting: waiting) {
                        Text(badge)
                            .font(.caption2.weight(.semibold).monospacedDigit())
                            .padding(.horizontal, 4)
                            .background(Capsule().fill(Color.yellow))
                            .foregroundStyle(.black)
                            .offset(x: 12, y: -6)
                            .dynamicTypeSize(...DynamicTypeSize.xLarge)
                    }
                }
            if placement != .inline {
                Text(tab.title)
                    .font(.caption2.weight(selected ? .semibold : .regular))
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
                    .dynamicTypeSize(...DynamicTypeSize.xxLarge)
            }
        }
        .foregroundStyle(selected ? Color.accentColor : Color.primary)
        .frame(maxWidth: .infinity, minHeight: 44)
        .contentShape(Rectangle())
    }
}
