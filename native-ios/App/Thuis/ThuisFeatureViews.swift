import AppCore
import SwiftUI

// Owner: core (docs/thuis/core.md, "How a feature plugs in"). The views each feature area gives
// the shell. Each area implements this once in its own folder (inventory in
// App/Screens/Inventory/, returns in App/Screens/Returns/) for the ThuisFeature object it makes;
// core's composition root lists the features once and never needs another edit for them.

/// The views of one feature, beside its `ThuisFeature` (AppCore).
@MainActor
protocol ThuisFeatureViews {
    /// The module key, the same as the feature's.
    var key: ThuisModuleKey { get }
    /// The tab's root view, with its own navigation. Put ``ThuisShellToolbar`` in the root
    /// screen's toolbar: the space switcher and the account button belong on every tab.
    func tabRoot() -> AnyView
    /// The card on Home (`/me` module `home_card`), nil when the area has none.
    func homeCard() -> AnyView?
    /// The view under the tab bar while this tab is selected (`tabViewBottomAccessory`): inventory's
    /// Quick Snap. Nil for none.
    func bottomAccessory() -> AnyView?
    /// Rows the area adds to Account, in one section under its module's title: "Inventory
    /// settings", returns' "Shops". Nil for none.
    func accountRows() -> AnyView?
    /// The label import for a file opened in Thuis (core.md, "Routing"): returns builds
    /// label editor's `LabelImportFlow` with its printer. Core presents it over this tab and calls
    /// nothing else; the flow deletes the file from `Documents/Inbox` and calls `finished` when it
    /// is done or cancelled. Nil: this feature takes no files (the default).
    func importLabel(_ file: URL, finished: @escaping @MainActor () -> Void) -> AnyView?
}

extension ThuisFeatureViews {
    func importLabel(_ file: URL, finished: @escaping @MainActor () -> Void) -> AnyView? { nil }
}

/// One feature of this build, as the composition root makes it for each signed-in person.
@MainActor
struct ThuisFeatureEntry {
    let key: ThuisModuleKey
    /// The area's cache tables (`InventoryCacheSchema`, `ReturnsCacheSchema`).
    let schemas: [any CacheSchema.Type]
    /// Builds the feature and its views from what core provides (`Feature.make(dependencies)`).
    let make: @MainActor (ThuisDependencies) -> ThuisFeatureParts
    /// Deletes the area's files of the signed-out person that are not in the cache (inventory's
    /// downloaded photos); run at sign-out with the cache erase.
    var eraseFiles: (@MainActor () -> Void)?
    #if DEBUG
    /// The area's answers in demo mode (`-demo YES`, dev-loop.md "Demo mode"); Debug only.
    var demoResponder: (any DemoResponder)?
    #endif
}

/// A feature object and its views.
@MainActor
struct ThuisFeatureParts {
    let feature: any ThuisFeature
    let views: any ThuisFeatureViews
}

/// The features of this build: core's one list. Each area defines its entry in its own folder
/// (`InventoryFeatureEntry.entry`, `ReturnsFeatureEntry.entry`); until it does, core's stand-ins
/// (`LegacyInventoryTab.swift`, `ReturnsFeaturePending.swift`) define them, and the area deletes
/// the stand-in in the commit that adds its own (README, "Today's shell").
@MainActor
enum ThuisFeatureCatalog {
    static var entries: [ThuisFeatureEntry] {
        [InventoryFeatureEntry.entry, ReturnsFeatureEntry.entry].compactMap { $0 }
    }
}
