import XCTest

extension XCUIApplication {
    /// An Inventory section (build 18's tabs: `tab-home` … `tab-drop-zone`) by its identifier. In
    /// Thuis they are buttons of the section bar in the Inventory tab's bottom accessory, on an
    /// iPhone (above the tab bar) and on an iPad (along the bottom, beside the sidebar when it
    /// shows) alike; build 18's own tab bar, where a view still shows it, drew them as buttons of
    /// the bottom tab bar, of the iPad's top bar or as cells of its sidebar.
    func shellTab(_ identifier: String) -> XCUIElement {
        let inTabBar = tabBars.buttons[identifier]
        if tabBars.firstMatch.exists, inTabBar.exists { return inTabBar }
        let sidebarRow = cells.matching(identifier: identifier).firstMatch
        if sidebarRow.exists, sidebarRow.isHittable { return sidebarRow }
        return buttons.matching(identifier: identifier).firstMatch
    }

    /// A tab of Thuis's own bar (Home, then one per `/me` module) by its title, wherever the system
    /// draws it: a button of the bottom tab bar on an iPhone; on an iPad (iOS 26) a button of the
    /// floating bar at the top, or a row of the sidebar, which shows by default in landscape and
    /// adds the tab's badge to its label ("Home, 2"). Neither iPad bar is a tab bar to XCUITest;
    /// their items carry the tabs' `tab-thuis-<key>` identifiers.
    func thuisTab(_ title: String) -> XCUIElement {
        if tabBars.firstMatch.exists { return tabBars.buttons[title] }
        let named = NSPredicate(
            format: "identifier BEGINSWITH 'tab-thuis-' AND (label == %@ OR label BEGINSWITH %@)",
            title, "\(title), "
        )
        let sidebarRow = cells.matching(named).firstMatch
        if sidebarRow.exists, sidebarRow.isHittable { return sidebarRow }
        return buttons.matching(named).firstMatch
    }

    /// The top of the bar along the window's bottom edge, above which a screen's content shows:
    /// the tab bar on an iPhone; on an iPad, whose tab bar sits at the top or is a sidebar, the
    /// Inventory tab's section bar.
    var shellBottomBarTop: CGFloat {
        if tabBars.firstMatch.exists { return tabBars.firstMatch.frame.minY }
        return buttons.matching(identifier: "tab-home").firstMatch.frame.minY
    }

    /// Whether this runs on an iPad.
    var shellIsPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }
}

extension XCTestCase {
    /// Waits until `element` is gone.
    func shellWaitForAbsence(_ element: XCUIElement, timeout: TimeInterval = 5) -> Bool {
        let gone = expectation(for: NSPredicate(format: "exists == false"), evaluatedWith: element)
        return XCTWaiter().wait(for: [gone], timeout: timeout) == .completed
    }
}
