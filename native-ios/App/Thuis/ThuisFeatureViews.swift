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
    /// The tab's root view, with its own navigation.
    func tabRoot() -> AnyView
    /// The card on Home (`/me` module `home_card`), nil when the area has none.
    func homeCard() -> AnyView?
    /// The view under the tab bar while this tab is selected (`tabViewBottomAccessory`): inventory's
    /// Quick Snap. Nil for none.
    func bottomAccessory() -> AnyView?
    /// Rows the area adds to Account, in one section under its module's title: "Inventory
    /// settings", returns' "Shops". Nil for none.
    func accountRows() -> AnyView?
}
