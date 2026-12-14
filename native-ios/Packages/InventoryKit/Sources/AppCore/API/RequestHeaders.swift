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

/// `X-File-Name` for raw uploads (labels, receipts, photos): the server reads it as percent-encoded
/// UTF-8 and refuses anything else (422 `returns.file_name_invalid`). Every byte outside the
/// unreserved set is encoded, so "Retour é.pdf" is sent as `Retour%20%C3%A9.pdf`.
public enum FileNameHeader {
    private static let unreserved: CharacterSet = {
        var set = CharacterSet()
        set.insert(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        return set
    }()

    /// The header value for `name` (a file's last path component), at most 255 characters of the
    /// name itself, without directories.
    public static func value(for name: String) -> String {
        let base = String((name as NSString).lastPathComponent.prefix(255))
        return base.addingPercentEncoding(withAllowedCharacters: unreserved) ?? "upload"
    }
}

/// A PATCH body helper's rule, shared by every edit form (docs/thuis/api-client.md, "Edits"):
/// send a field only when the person changed it, and put a field they emptied in `clear`. Sending
/// an unchanged value is not harmless (returns' `drop_off_by` sent unchanged pins the deadline).
public enum FieldChange<Value: Equatable & Sendable>: Sendable, Equatable {
    /// Not changed: leave it out of the body.
    case unchanged
    /// Changed to this value: send it.
    case set(Value)
    /// Emptied: name it in the body's `clear` list.
    case cleared

    /// Compares the form's value with the row's.
    public init(original: Value?, edited: Value?) {
        switch (original, edited) {
        case let (a, b) where a == b: self = .unchanged
        case (_, nil): self = .cleared
        case let (_, value?): self = .set(value)
        }
    }

    /// The value to put in the body, nil when it is left out.
    public var value: Value? {
        if case .set(let value) = self { value } else { nil }
    }

    /// Whether the field goes into `clear`.
    public var isCleared: Bool { self == .cleared }
}
