import Foundation

/// A row version as the server's `ETag` and `If-Match` carry it: `"3"` (with the quotes)
/// (docs/thuis/api-client.md, "Versions").
public struct RowVersion: Sendable, Hashable, Comparable, CustomStringConvertible {
    public let value: Int64

    public init(_ value: Int64) {
        self.value = value
    }

    /// Parses an `ETag` header (`"3"` or `W/"3"`); nil for anything else.
    public init?(etag: String?) {
        guard var text = etag?.trimmingCharacters(in: .whitespaces) else { return nil }
        if text.hasPrefix("W/") { text.removeFirst(2) }
        guard text.count >= 3, text.first == "\"", text.last == "\"", let value = Int64(text.dropFirst().dropLast()) else {
            return nil
        }
        self.value = value
    }

    /// The `If-Match` value for an edit made on this version.
    public var ifMatch: String { "\"\(value)\"" }
    public var description: String { ifMatch }

    public static func < (lhs: RowVersion, rhs: RowVersion) -> Bool { lhs.value < rhs.value }
}

/// An `Idempotency-Key`: one per tap, reused only when retrying that same tap after a network
/// failure (docs/thuis/api-client.md, "Idempotency"). Returns' print and the inventory import use it.
public struct IdempotencyKey: Sendable, Hashable, CustomStringConvertible {
    public let value: String

    public init(_ value: String) {
        self.value = value
    }

    /// A fresh key.
    public static func make() -> IdempotencyKey { IdempotencyKey(UUID().uuidString.lowercased()) }

    public var description: String { value }
}
