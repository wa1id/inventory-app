import Foundation
import InventoryStrings
import Observation
import ThuisAPI

/// The space switcher's choice (docs/thuis/core.md, "Space switcher"), kept per person in
/// UserDefaults. A space that leaves `/me` falls back to My spaces, and ``reconcile(with:)`` says
/// which one so the shell can tell the person.
@MainActor
@Observable
public final class SpaceSwitcherModel {
    public private(set) var selection: SpaceSelection

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let key: String
    /// The chosen space's name, kept so the toast can name a space `/me` no longer lists.
    @ObservationIgnored private var chosenName: String?

    public init(userID: String, defaults: UserDefaults) {
        self.defaults = defaults
        key = "thuis.spaceSelection." + userID
        let stored = defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(Stored.self, from: $0) }
        selection = stored?.selection ?? .mySpaces
        chosenName = stored?.name
    }

    /// The person picked an option.
    public func choose(_ option: SpaceOption) {
        selection = option.selection
        chosenName = option.selection.spaceID == nil ? nil : option.title
        persist()
    }

    /// After every `/me`: a chosen space that is gone, or All without the `all` scope, falls back
    /// to My spaces. Returns the gone space's name for the toast (nil when nothing changed).
    @discardableResult
    public func reconcile(with me: Components.Schemas.Me) -> String? {
        switch selection {
        case .mySpaces:
            return nil
        case .all:
            guard !me.scopes.contains(.all) else { return nil }
            selection = .mySpaces
            chosenName = nil
            persist()
            return L10n.Thuis.Spaces.allSpaces
        case .space(let id):
            if let space = me.spaces.first(where: { $0.id == id }) {
                if chosenName != space.name {
                    chosenName = space.name
                    persist()
                }
                return nil
            }
            let gone = chosenName ?? L10n.Thuis.Spaces.mySpaces
            selection = .mySpaces
            chosenName = nil
            persist()
            return gone
        }
    }

    /// The switcher's menu: My spaces, each space (personal first), All for the admin.
    public static func options(for me: Components.Schemas.Me) -> [SpaceOption] {
        var options = [SpaceOption(selection: .mySpaces, title: L10n.Thuis.Spaces.mySpaces, detail: nil)]
        let ordered = me.spaces.filter { $0.kind == .personal } + me.spaces.filter { $0.kind != .personal }
        for space in ordered {
            let viewOnly = space.role == .viewer && !me.user.isAdmin
            options.append(SpaceOption(
                selection: .space(id: space.id),
                title: space.name,
                detail: viewOnly ? L10n.Thuis.Spaces.viewOnly : nil
            ))
        }
        if me.scopes.contains(.all) {
            options.append(SpaceOption(selection: .all, title: L10n.Thuis.Spaces.allSpaces, detail: L10n.Thuis.Spaces.allSpacesHint))
        }
        return options
    }

    /// What the switcher's button says now.
    public func title(for me: Components.Schemas.Me?) -> String {
        switch selection {
        case .mySpaces: L10n.Thuis.Spaces.mySpaces
        case .all: L10n.Thuis.Spaces.allSpaces
        case .space(let id): me?.spaces.first { $0.id == id }?.name ?? chosenName ?? L10n.Thuis.Spaces.mySpaces
        }
    }

    private func persist() {
        let stored = Stored(selection: selection, name: chosenName)
        defaults.set(try? JSONEncoder().encode(stored), forKey: key)
    }

    private struct Stored: Codable {
        var selection: SpaceSelection
        var name: String?
    }
}

/// One line of the switcher's menu.
public struct SpaceOption: Sendable, Hashable, Identifiable {
    public var selection: SpaceSelection
    public var title: String
    /// "View only", or All's "Includes other people's personal spaces."
    public var detail: String?

    public var id: SpaceSelection { selection }

    public init(selection: SpaceSelection, title: String, detail: String?) {
        self.selection = selection
        self.title = title
        self.detail = detail
    }
}
