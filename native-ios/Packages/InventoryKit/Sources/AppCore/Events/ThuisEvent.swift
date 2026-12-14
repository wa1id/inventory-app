import Foundation

/// One message of `GET /api/v1/events` (docs/thuis/core.md, "Live updates").
public enum EventStreamMessage: Sendable, Hashable {
    /// Something changed (`event: <type>`).
    case event(ThuisEvent)
    /// Too much was missed since `Last-Event-ID`: every area reloads what it shows, and inventory syncs.
    case reset
    /// The server ended the stream (`event: closed`).
    case closed(StreamClosedReason)
}

/// `event: closed`'s `reason`.
public enum StreamClosedReason: String, Sendable, Hashable {
    /// A sixth stream for the same person replaced this one: do not reconnect while in the foreground.
    case replaced
    /// The session no longer has access: treat as signed out (sign-in.md, "Lifecycle").
    case accessLost = "access_lost"
    /// The server is restarting: reconnect with backoff.
    case shutdown
    /// A reason this build does not know: reconnect with backoff.
    case unknown
}

/// The parts of the server's `Event` an area routes on. `payload` stays JSON: each area decodes
/// its own types' payloads (backend contracts README, "Events").
public struct ThuisEvent: Sendable, Hashable, Identifiable {
    /// The event's id, also the SSE `id:` used for `Last-Event-ID`.
    public var id: String
    /// `<module>.<entity>.<verb>` (`returns.case.updated`), or a kernel type (`space.member_removed`).
    public var type: String
    public var at: Date
    public var spaceID: String?
    /// `<module>.<entity>` (`returns.case`).
    public var entity: String?
    public var entityID: String?
    /// The event's `payload` as JSON bytes.
    public var payload: Data

    public init(id: String, type: String, at: Date, spaceID: String? = nil, entity: String? = nil, entityID: String? = nil, payload: Data = Data("{}".utf8)) {
        self.id = id
        self.type = type
        self.at = at
        self.spaceID = spaceID
        self.entity = entity
        self.entityID = entityID
        self.payload = payload
    }

    /// The module the type starts with (`returns`), or `space`/`identity`/`printing` for kernel events.
    public var module: String { String(type.split(separator: ".", maxSplits: 1).first ?? "") }
}

/// An area that reacts to live updates. Core's event stream calls every subscriber for every
/// message, on the main actor, in arrival order; a subscriber filters by ``ThuisEvent/module``
/// and must return quickly (start work in a task, debounce inventory syncs).
@MainActor
public protocol EventSubscriber: AnyObject {
    func receive(_ message: EventStreamMessage)
}
