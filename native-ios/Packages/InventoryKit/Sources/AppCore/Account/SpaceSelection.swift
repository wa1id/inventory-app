import Foundation

/// Which spaces the screens show (docs/thuis/core.md, "Spaces"). The space switcher sets it;
/// every area reads it from the shell and filters its cache, and passes it as `?scope=`/`space_id`.
public enum SpaceSelection: Sendable, Hashable, Codable {
    /// One space.
    case space(id: String)
    /// The person's personal space and every shared space they belong to (the default).
    case mine
    /// Every space in the household: the admin only (`/me` lists `all` in `scopes`).
    case all

    /// `?scope=` for list endpoints that take one, nil when a `space_id` filter is used instead.
    public var scope: String? {
        switch self {
        case .space: nil
        case .mine: nil
        case .all: "all"
        }
    }

    /// `?space_id=` for list endpoints, when one space is chosen.
    public var spaceID: String? {
        if case .space(let id) = self { id } else { nil }
    }
}

/// A module the server lists in `/me` that this build has screens for (docs/thuis/core.md, "Tab bar").
/// Unknown keys are left out of the tab bar.
public enum ThuisModuleKey: String, Sendable, Hashable, CaseIterable {
    case inventory
    case returns
}
