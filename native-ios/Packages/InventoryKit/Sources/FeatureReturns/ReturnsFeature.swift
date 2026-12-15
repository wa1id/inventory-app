import AppCore
import Foundation
import LabelEditor
import Observation
import ThuisAPI

/// Where the Returns tab should go next: a case to open, set by links and notifications and
/// taken by the tab's navigation.
@MainActor
@Observable
public final class ReturnsNavigation {
    /// A case to show; the tab root pushes it and clears this.
    public var caseToOpen: String?
    /// Increases with each request, so the same case can be asked for twice.
    public private(set) var requests = 0

    /// The return just deleted from its screen: the list offers Undo for it until it is
    /// dismissed or the list goes to another space.
    public var lastDeleted: ReturnsCase?

    public init() {}

    public func open(caseID: String) {
        caseToOpen = caseID
        requests += 1
    }
}

/// The returns area for core (README, "How the areas meet"): its store, actions, printer and
/// shops, the event refresh, and links and notifications to a case.
@MainActor
public final class ReturnsFeature: ThuisFeature {
    public let key: ThuisModuleKey = .returns
    public let dependencies: ThuisDependencies
    public let store: ReturnsStore
    public let actions: ReturnsActions
    public let printer: ReturnsPrinter
    public let shops: ReturnsShopsModel
    public let navigation = ReturnsNavigation()

    init(dependencies: ThuisDependencies, store: ReturnsStore, printer: ReturnsPrinter) {
        self.dependencies = dependencies
        self.store = store
        self.actions = ReturnsActions(store: store, texts: dependencies.problemTexts, account: dependencies.account)
        self.printer = printer
        self.shops = ReturnsShopsModel(api: store.api, texts: dependencies.problemTexts, account: dependencies.account)
        printer.onSent = { [weak store] caseID in store?.changed(caseIDs: [caseID]) }
    }

    public static func make(_ dependencies: ThuisDependencies) -> ReturnsFeature {
        ReturnsProblemTextProvider.register(in: dependencies.problemTexts)
        LabelEditorProblems.register(in: dependencies.problemTexts)
        let store = ReturnsStore(client: dependencies.client, cache: dependencies.cache, account: dependencies.account)
        let printer = ReturnsPrinter(client: dependencies.client, texts: dependencies.problemTexts)
        return ReturnsFeature(dependencies: dependencies, store: store, printer: printer)
    }

    /// A feature built from parts (tests, demo).
    public static func make(_ dependencies: ThuisDependencies, store: ReturnsStore, printer: ReturnsPrinter) -> ReturnsFeature {
        ReturnsProblemTextProvider.register(in: dependencies.problemTexts)
        LabelEditorProblems.register(in: dependencies.problemTexts)
        return ReturnsFeature(dependencies: dependencies, store: store, printer: printer)
    }

    /// Launch, sign-in and foreground: what was shown is loaded again.
    public func start() async {
        if store.listSelection != nil || store.summary != nil { store.changed() }
    }

    public func stop() {
        store.reset()
        navigation.caseToOpen = nil
        navigation.lastDeleted = nil
    }

    // MARK: Events

    public func receive(_ message: EventStreamMessage) {
        switch message {
        case .event(let event):
            if event.module == "returns" {
                var ids: Set<String> = []
                if event.entity == "returns.case", let id = event.entityID { ids.insert(id) }
                if let id = Self.caseID(inPayload: event.payload) { ids.insert(id) }
                store.changed(caseIDs: ids)
                if event.entity == "returns.shop" || event.entity == "returns.template", shops.state != .idle {
                    Task { await shops.load() }
                }
            } else if event.type == "printing.job_updated" {
                store.changed()
            }
        case .reset:
            store.changed()
            if shops.state != .idle { Task { await shops.load() } }
        case .closed:
            break
        }
    }

    /// A `case_id` in an event's payload (labels and prints name their case).
    nonisolated static func caseID(inPayload payload: Data) -> String? {
        guard let object = try? JSONSerialization.jsonObject(with: payload) as? [String: Any] else { return nil }
        return object["case_id"] as? String
    }

    // MARK: Links and notifications

    /// `thuis://returns/case/<id>`.
    public func open(_ url: URL) -> Bool {
        guard let id = Self.caseID(in: url) else { return false }
        navigation.open(caseID: id)
        return true
    }

    nonisolated public static func caseID(in url: URL) -> String? {
        guard url.scheme?.lowercased() == "thuis", url.host()?.lowercased() == "returns" else { return nil }
        let parts = url.pathComponents.filter { $0 != "/" }
        guard parts.count == 2, parts[0] == "case", !parts[1].isEmpty else { return nil }
        return parts[1]
    }

    /// A reminder (`returns.*`, data `case_id`) opens its case; a print outcome (`printing.*`,
    /// data `job_id`) finds its case through `returns_print_find` first.
    public func open(notification: ThuisNotificationRef) -> Bool {
        if notification.kind.hasPrefix("returns.") {
            guard let id = notification.string("case_id") else { return true }
            navigation.open(caseID: id)
            return true
        }
        if notification.kind.hasPrefix("printing.") {
            guard let job = notification.string("job_id") else { return true }
            openTask = Task { await self.openPrintJob(job) }
            return true
        }
        return false
    }

    var openTask: Task<Void, Never>?

    func openPrintJob(_ jobID: String) async {
        guard let print = try? await store.api.printFind(jobID: jobID) else { return }
        navigation.open(caseID: print.caseId)
    }
}
