import Foundation
import ThuisAPI

/// What core needs from each feature area (docs/thuis/README.md, "How the areas meet").
/// The composition root makes one per area with ``make(_:)`` and hands them to the shell; the
/// area's views (tab root, Home card, bottom accessory, Account rows) come from the app target's
/// `ThuisFeatureViews` (App/Thuis/ThuisFeatureViews.swift), which the area also implements.
@MainActor
public protocol ThuisFeature: EventSubscriber {
    /// The `/me` module key this feature serves.
    var key: ThuisModuleKey { get }
    /// Builds the feature from what core provides. Core calls it once per signed-in person.
    static func make(_ dependencies: ThuisDependencies) -> Self
    /// Called after sign-in, at launch when signed in, and when the app returns to the foreground.
    func start() async
    /// Called on sign-out and when a different person signs in: drop in-memory state, stop work.
    /// The cache rows are erased by core through the area's ``CacheSchema``. Data that exists only
    /// on this phone (inventory's unsent drafts) is not cache and is never erased here.
    func stop()
    /// A link the area owns (`inventory://c/<token>`, `thuis://returns/case/<id>`). Returns false
    /// for anything else; core then tries the next area.
    func open(_ url: URL) -> Bool
    /// An in-app notification (later a push) of a kind the area owns, tapped in core's list.
    /// Returns' feature handles `returns.*` and `printing.*` (a print job finds its case through
    /// `returns_print_find`). Returns false when it does not know the kind.
    func open(notification: ThuisNotificationRef) -> Bool
    /// A Home Screen quick action (`UIApplicationShortcutItem.type`), e.g. inventory's Quick Snap.
    /// Core selects the feature's tab first when this returns true.
    func handleQuickAction(_ type: String) -> Bool
    /// How many things the person made on this phone that have not reached the server yet
    /// (inventory's drafts). Core asks before signing out ("3 items haven't been sent yet").
    func unsentCount() -> Int
}

extension ThuisFeature {
    public func open(_ url: URL) -> Bool { false }
    public func open(notification: ThuisNotificationRef) -> Bool { false }
    public func handleQuickAction(_ type: String) -> Bool { false }
    public func unsentCount() -> Int { 0 }
}

/// An in-app notification as core's list has it (`events_notifications_list`): what a feature
/// needs to open it.
public struct ThuisNotificationRef: Sendable, Hashable {
    public var id: String
    /// `returns.drop_off_due`, `printing.job_printed`, `system.backup_failed`, ...
    public var kind: String
    /// The notification's `data` as JSON (`{"case_id", "space_id"}`, `{"job_id", "space_id"}`).
    public var data: Data

    public init(id: String, kind: String, data: Data = Data("{}".utf8)) {
        self.id = id
        self.kind = kind
        self.data = data
    }

    /// A string member of `data` (`case_id`, `job_id`, `space_id`), nil when absent.
    public func string(_ key: String) -> String? {
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        return object[key] as? String
    }
}

/// Everything a feature is built from (README, "How the areas meet"). One struct, so adding a
/// piece later changes core's composition root only, never each area's factory signature.
@MainActor
public struct ThuisDependencies {
    public let config: ThuisConfig
    /// The one configured client (api-client.md).
    public let client: Client
    /// The cache file (cache-and-sync.md); each area reads and writes only its own tables.
    public let cache: ThuisCache
    /// The registry the area registers its ``ProblemTextProvider`` with, and shows texts from.
    public let problemTexts: ProblemTexts
    /// Who is signed in, `/me`, the switcher's selection and whether the phone is online.
    public let account: any ThuisAccount
    /// A folder for data that exists only on this phone and must survive any cache erase
    /// (`Library/Application Support/Thuis/local/<user id>/`; inventory keeps its drafts there).
    /// Nil when the folder could not be made: nothing that exists only on this phone can be kept
    /// then (inventory refuses new items instead of losing them).
    public let localDataDirectory: URL?

    public init(config: ThuisConfig, client: Client, cache: ThuisCache, problemTexts: ProblemTexts, account: any ThuisAccount, localDataDirectory: URL?) {
        self.config = config
        self.client = client
        self.cache = cache
        self.problemTexts = problemTexts
        self.account = account
        self.localDataDirectory = localDataDirectory
    }
}

/// The signed-in person as features see them. Core's models implement it and are `@Observable`,
/// so a view that reads these through the protocol still updates when they change.
@MainActor
public protocol ThuisAccount: AnyObject {
    /// The signed-in person's id.
    var userID: String { get }
    /// The last `/me` (cached at launch, refreshed by core); nil only before the very first one.
    var me: Components.Schemas.Me? { get }
    /// The space switcher's choice.
    var selection: SpaceSelection { get }
    /// Whether the phone can reach the server right now (path monitor and recent transport errors).
    var isOnline: Bool { get }
    /// Fetches `/me` again (after a 403: a role or permission may have changed).
    func refreshMe() async
}
