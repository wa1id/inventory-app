import Foundation
import ThuisAPI

// What the person may do where, from `/me` (docs/thuis/core.md, "Rights"). Every area asks these
// before it offers a write (Add, Edit, Quick Snap, Import a label, Print), so a viewer or a
// house-sitter is never offered a button that ends in 403.

extension Components.Schemas.Me {
    /// Their role in `spaceID`, nil when they are not a member (the admin's All shows such spaces).
    public func role(in spaceID: String) -> Components.Schemas.SpaceRole? {
        spaces.first { $0.id == spaceID }?.role
    }

    /// Whether they hold `permission` (`inventory.write`, `returns.print`): the admin holds all.
    public func holds(_ permission: String) -> Bool {
        user.isAdmin || permissions.contains(permission)
    }

    /// Whether they may change things of `permission`'s module in `spaceID`: the permission and
    /// an editor or owner role there. The admin may write everywhere (the server's rule).
    public func mayWrite(_ permission: String, in spaceID: String) -> Bool {
        guard holds(permission) else { return false }
        if user.isAdmin { return true }
        switch role(in: spaceID) {
        case .editor, .owner: return true
        case .viewer, nil: return false
        }
    }

    /// The spaces they may write `permission` in, in `/me`'s order (personal first).
    public func writableSpaces(for permission: String) -> [Components.Schemas.MeSpace] {
        spaces.filter { mayWrite(permission, in: $0.id) }
    }

    /// Their personal space, when `/me` lists one.
    public var personalSpace: Components.Schemas.MeSpace? {
        spaces.first { $0.kind == .personal }
    }
}

extension Components.Schemas.Me {
    /// The identity provider's account page, where they add and remove passkeys (`account_url`,
    /// Pocket ID's `<issuer>/settings/account`): Account's Passkeys row opens it (sign-in.md,
    /// "Passkeys"). Nil when the server signs in without Pocket ID (`null`), and for anything
    /// that is not a web address, which a browser session cannot open.
    public var accountPage: URL? {
        guard let accountUrl, let url = URL(string: accountUrl), url.host() != nil,
              let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http" else { return nil }
        return url
    }
}

/// Where a new thing goes (an item, a place, an imported label, a return without a label), the
/// one rule every area uses (docs/thuis/core.md, "Where new things go").
public enum NewThingSpace: Sendable, Hashable {
    /// Put it here without asking.
    case space(id: String)
    /// Ask: several spaces are possible and none is implied. Offer these, in this order.
    case ask([String])
    /// They may not add this anywhere: hide the button.
    case none

    /// 1. The switcher's one space, when they may write there.
    /// 2. Otherwise the space they last chose for this kind of thing (`remembered`, kept per person
    ///    and per area by the caller), when still writable.
    /// 3. Otherwise the only writable space; with several, ask (personal first), and the caller
    ///    remembers the answer for next time.
    public static func resolve(
        permission: String,
        me: Components.Schemas.Me,
        selection: SpaceSelection,
        remembered: String?
    ) -> NewThingSpace {
        let writable = me.writableSpaces(for: permission).map(\.id)
        if let chosen = selection.spaceID, me.mayWrite(permission, in: chosen) { return .space(id: chosen) }
        if let remembered, writable.contains(remembered) { return .space(id: remembered) }
        switch writable.count {
        case 0: return .none
        case 1: return .space(id: writable[0])
        default: return .ask(writable)
        }
    }
}
