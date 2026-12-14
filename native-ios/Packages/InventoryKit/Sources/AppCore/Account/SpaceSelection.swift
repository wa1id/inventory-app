import Foundation
import ThuisAPI

/// Which spaces the screens show (docs/thuis/core.md, "Space switcher"). The switcher sets it;
/// every area reads it from ``ThuisAccount`` and filters what it shows.
///
/// Not the server's `?scope=` words: the server's `mine` means the personal space **only**, which
/// no screen of build 19 shows. Use ``listScope``/``spaceID`` for list endpoints and
/// ``inventorySyncScope`` for the inventory sync; never map a case to a scope by hand.
public enum SpaceSelection: Sendable, Hashable, Codable {
    /// The person's personal space and every shared space they belong to: the default, and what
    /// the switcher calls "My spaces". The server's default when `?scope=` is absent.
    case mySpaces
    /// One space.
    case space(id: String)
    /// Every space in the household, other people's personal spaces too: the admin only (`/me`
    /// lists `all` in `scopes`).
    case all

    /// `?scope=` for list endpoints that take one: absent for "My spaces" (the server's default,
    /// personal + shared) and for one space (``spaceID`` filters instead), `all` for All.
    public var listScope: Components.Schemas.SpaceScope? {
        switch self {
        case .mySpaces, .space: nil
        case .all: .all
        }
    }

    /// `?space_id=` for list endpoints, when one space is chosen.
    public var spaceID: String? {
        if case .space(let id) = self { id } else { nil }
    }

    /// `?scope=` of `GET /inventory/sync` (docs/thuis/cache-and-sync.md, "Scope"): `all` while the
    /// admin has All chosen, else absent (personal + shared). Choosing one space does not narrow
    /// the sync: the cache keeps every space the person sees and the screens filter it. One cursor
    /// serves both values; the server drops and sends whole spaces when the scope changes.
    public var inventorySyncScope: Components.Schemas.SpaceScope? {
        self == .all ? .all : nil
    }

    /// Whether a row of `spaceID` is shown under this selection. `mySpaces` shows the person's
    /// memberships (`/me.spaces`); `all` shows everything cached.
    public func shows(spaceID: String, memberOf memberships: Set<String>) -> Bool {
        switch self {
        case .mySpaces: memberships.contains(spaceID)
        case .space(let id): id == spaceID
        case .all: true
        }
    }
}

/// A module the server lists in `/me` that this build has screens for (docs/thuis/core.md, "Tab bar").
/// Unknown keys are left out of the tab bar. Tab titles are the app's own words for these keys
/// (`/me`'s `title` follows the account's language, not the phone's).
public enum ThuisModuleKey: String, Sendable, Hashable, CaseIterable {
    case inventory
    case returns
}
