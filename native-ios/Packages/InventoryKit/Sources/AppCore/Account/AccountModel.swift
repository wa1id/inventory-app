import Foundation
import Observation
import ThuisAPI

/// The signed-in person as the features see them (``ThuisAccount``): `/me`, the switcher's choice
/// and whether the phone is online, in one object. One per signed-in person.
@MainActor
@Observable
public final class AccountModel: ThuisAccount {
    public let userID: String
    public let meModel: MeModel
    public let switcher: SpaceSwitcherModel
    public let connectivity: Connectivity
    /// A space the switcher fell back from, for the shell's toast; the shell clears it.
    public var goneSpace: String?

    public init(userID: String, meModel: MeModel, switcher: SpaceSwitcherModel, connectivity: Connectivity) {
        self.userID = userID
        self.meModel = meModel
        self.switcher = switcher
        self.connectivity = connectivity
    }

    public var me: Components.Schemas.Me? { meModel.me }
    public var selection: SpaceSelection { switcher.selection }
    public var isOnline: Bool { connectivity.isOnline }

    public func refreshMe() async {
        await meModel.refresh()
        reconcile()
    }

    /// Checks the switcher against the current `/me` (after the cached one loads, after a refresh).
    public func reconcile() {
        guard let me = meModel.me, let gone = switcher.reconcile(with: me) else { return }
        goneSpace = gone
    }

    /// The modules this build shows as tabs, in the server's order (core.md, "Tab bar").
    public var modules: [ThuisModule] {
        guard let me else { return [] }
        return ThuisModule.tabs(from: me)
    }
}

/// A `/me` module this build has screens for.
public struct ThuisModule: Sendable, Hashable, Identifiable {
    public var key: ThuisModuleKey
    /// An SF Symbol, from `/me`.
    public var icon: String
    public var order: Int
    public var homeCard: Bool

    public var id: ThuisModuleKey { key }

    public init(key: ThuisModuleKey, icon: String, order: Int, homeCard: Bool) {
        self.key = key
        self.icon = icon
        self.order = order
        self.homeCard = homeCard
    }

    /// `/me.modules` this build knows, in the server's order (ties: the server's list order);
    /// unknown keys and repeats are left out.
    public static func tabs(from me: Components.Schemas.Me) -> [ThuisModule] {
        var seen = Set<ThuisModuleKey>()
        return me.modules.enumerated()
            .sorted { ($0.element.order, $0.offset) < ($1.element.order, $1.offset) }
            .compactMap { entry -> ThuisModule? in
                guard let key = ThuisModuleKey(rawValue: entry.element.key), seen.insert(key).inserted else { return nil }
                return ThuisModule(key: key, icon: entry.element.icon, order: Int(entry.element.order), homeCard: entry.element.homeCard)
            }
    }
}
