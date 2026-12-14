import AppCore
import Foundation
import GRDB
import ThuisAPI

/// What the person sees and may change right now: the switcher's selection over `/me`
/// (docs/thuis/inventory.md, "Spaces, drop zones and rights"). Every cache read filters by it.
public struct InventoryVisibility: Sendable, Hashable {
    /// The Thuis spaces whose rows the screens show; nil shows everything cached (All).
    public var visibleSpaces: Set<String>?
    /// The spaces where `inventory.write` holds (the drop zone covers only these).
    public var writableSpaces: Set<String>
    /// Each known space's name, for the drop zone's sections and the space pickers.
    public var spaceNames: [String: String]
    /// The person's personal space, listed first in pickers.
    public var personalSpaceID: String?
    /// Whether the person may read inventory at all.
    public var mayRead: Bool

    public init(
        visibleSpaces: Set<String>?,
        writableSpaces: Set<String>,
        spaceNames: [String: String] = [:],
        personalSpaceID: String? = nil,
        mayRead: Bool = true
    ) {
        self.visibleSpaces = visibleSpaces
        self.writableSpaces = writableSpaces
        self.spaceNames = spaceNames
        self.personalSpaceID = personalSpaceID
        self.mayRead = mayRead
    }

    /// Nothing visible (signed out, or `/me` not loaded yet).
    public static let none = InventoryVisibility(visibleSpaces: [], writableSpaces: [], mayRead: false)

    /// The permission every inventory write checks.
    public static let writePermission = "inventory.write"

    /// From `/me` and the switcher (core.md, "Space switcher").
    public init(me: Components.Schemas.Me?, selection: SpaceSelection) {
        guard let me else {
            self = .none
            return
        }
        let memberships = Set(me.spaces.map(\.id))
        let visible: Set<String>? = switch selection {
        case .mySpaces: memberships
        case .space(let id): [id]
        case .all: nil
        }
        let writable = Set(me.writableSpaces(for: Self.writePermission).map(\.id))
        self.init(
            visibleSpaces: visible,
            writableSpaces: visible.map { writable.intersection($0) } ?? writable,
            spaceNames: Dictionary(me.spaces.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first }),
            personalSpaceID: me.personalSpace?.id,
            mayRead: me.holds("inventory.read")
        )
    }

    public func shows(_ spaceID: String) -> Bool {
        mayRead && (visibleSpaces?.contains(spaceID) ?? true)
    }

    public func mayWrite(in spaceID: String?) -> Bool {
        guard let spaceID else { return false }
        return writableSpaces.contains(spaceID)
    }

    /// The writable spaces, the personal one first, then by name.
    public var writableSpacesInOrder: [String] {
        writableSpaces.sorted { lhs, rhs in
            if lhs == personalSpaceID { return true }
            if rhs == personalSpaceID { return false }
            let left = spaceNames[lhs] ?? lhs
            let right = spaceNames[rhs] ?? rhs
            return left.localizedStandardCompare(right) == .orderedAscending
        }
    }

    /// `alias.space_id IN (...)` with its arguments, or `1` when everything cached shows.
    func clause(_ alias: String) -> (sql: String, arguments: [String]) {
        guard mayRead else { return ("0", []) }
        guard let visibleSpaces else { return ("1", []) }
        return Self.inList("\(alias).space_id", visibleSpaces)
    }

    /// `alias.space_id IN (...)` over the writable spaces.
    func writableClause(_ alias: String) -> (sql: String, arguments: [String]) {
        Self.inList("\(alias).space_id", writableSpaces)
    }

    static func inList(_ column: String, _ values: Set<String>) -> (sql: String, arguments: [String]) {
        guard !values.isEmpty else { return ("0", []) }
        let sorted = values.sorted()
        return ("\(column) IN (\(Array(repeating: "?", count: sorted.count).joined(separator: ", ")))", sorted)
    }
}
