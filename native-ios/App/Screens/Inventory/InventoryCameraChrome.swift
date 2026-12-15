import SwiftUI
import UIKit

/// Thuis's tab bar over the Scan section's camera, on an iPad (UI-KIT §7.1, "Over the camera").
/// The floating bar's glass turns dark over the black camera by itself, but its selected item
/// ("Inventory") keeps the light appearance's ink and vanishes. While `dark` (the Scan section
/// shows its root) and the Inventory tab is in front, the top bar and the sidebar take the dark
/// appearance and its ink, as build 18's own bar did (``ShellTabBarCoordinator``), and get their
/// own style back as soon as either ends. The section bar along the bottom edge sits on the
/// screen's own background, not the camera, and keeps its look; so does a compact width's bottom
/// bar (an iPhone, a narrow window). The controller is found through the window, as the bridge
/// finds it; no private API is called.
struct InventoryCameraChrome: UIViewRepresentable {
    let dark: Bool

    func makeUIView(context: Context) -> InventoryCameraChromeProbe {
        InventoryCameraChromeProbe()
    }

    func updateUIView(_ probe: InventoryCameraChromeProbe, context: Context) {
        probe.dark = dark
    }

    static func dismantleUIView(_ probe: InventoryCameraChromeProbe, coordinator: ()) {
        probe.detach()
    }
}

/// A view in the Inventory tab's content that darkens the tab bar controller's chrome around it.
final class InventoryCameraChromeProbe: UIView {
    var dark = false {
        didSet { if dark != oldValue { changed() } }
    }

    private weak var controller: UITabBarController?
    /// The chrome views drawn dark, to give back to the system's style afterwards.
    private let darkened = NSHashTable<UIView>.weakObjects()
    private var sidebarObservation: NSKeyValueObservation?
    private var settle: Task<Void, Never>?

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        isAccessibilityElement = false
        registerForTraitChanges([UITraitHorizontalSizeClass.self]) { (probe: InventoryCameraChromeProbe, _) in
            probe.changed()
        }
    }

    required init?(coder: NSCoder) {
        nil
    }

    /// A tab that is not selected leaves the window: its chrome style goes with it.
    override func didMoveToWindow() {
        super.didMoveToWindow()
        changed()
    }

    /// A rotation, or the sidebar shown or hidden, resizes the content.
    override func layoutSubviews() {
        super.layoutSubviews()
        changed()
    }

    /// Applies the style now and every 100 ms for a second: the bars rebuild their views during
    /// their own animations (the sidebar's can appear a moment after it starts to open).
    private func changed() {
        apply()
        settle?.cancel()
        settle = Task { @MainActor [weak self] in
            for _ in 0..<10 {
                try? await Task.sleep(for: .milliseconds(100))
                guard !Task.isCancelled else { return }
                self?.apply()
            }
        }
    }

    private func apply() {
        guard let window else {
            release()
            return
        }
        if controller == nil, let found = ShellTabBarCoordinator.tabBarController(in: window.rootViewController) {
            controller = found
            sidebarObservation = found.sidebar.observe(\.isHidden, options: [.new]) { [weak self] _, _ in
                Task { @MainActor in self?.changed() }
            }
        }
        guard let controller else { return }
        // The probe sits in the Inventory tab's content: that tab is in front when the selected
        // tab's view holds it.
        let inFront = controller.selectedViewController?.viewIfLoaded.map { isDescendant(of: $0) } ?? false
        guard dark, inFront, controller.traitCollection.horizontalSizeClass == .regular else {
            release()
            return
        }
        let views = Self.barsAboveTheBottomEdge(in: controller)
        // A part that moved to the bottom edge (a new layout) gets its own style back.
        for view in darkened.allObjects where !views.contains(where: { $0 === view }) {
            darkened.remove(view)
            view.overrideUserInterfaceStyle = .unspecified
            view.tintColor = nil
        }
        for view in views where view.overrideUserInterfaceStyle != .dark {
            darkened.add(view)
            view.overrideUserInterfaceStyle = .dark
            view.tintColor = ShellTabBarCoordinator.darkInk
        }
    }

    /// The tab bar controller's chrome but what lies along the window's bottom edge: the top bar
    /// and the sidebar, not the bottom accessory's group (the section bar). The chrome is one
    /// container the size of the window holding all of them; its parts are taken one by one.
    static func barsAboveTheBottomEdge(in controller: UITabBarController) -> [UIView] {
        let bounds = controller.view.bounds
        func alongTheBottom(_ view: UIView) -> Bool {
            view.convert(view.bounds, to: controller.view).minY >= bounds.midY
        }
        return ShellTabBarCoordinator.tabChromeViews(in: controller).flatMap { chrome -> [UIView] in
            if alongTheBottom(chrome) { return [] }
            if chrome.subviews.contains(where: alongTheBottom) { return chrome.subviews.filter { !alongTheBottom($0) } }
            return [chrome]
        }
    }

    /// Stops following the chrome and gives it its own style back.
    func detach() {
        settle?.cancel()
        settle = nil
        sidebarObservation?.invalidate()
        sidebarObservation = nil
        release()
    }

    /// Gives the chrome its own style back.
    private func release() {
        guard darkened.count > 0 else { return }
        for view in darkened.allObjects {
            view.overrideUserInterfaceStyle = .unspecified
            view.tintColor = nil
        }
        darkened.removeAllObjects()
    }
}
