import Foundation
import OpenAPIRuntime
import Synchronization
import ThuisAPI

/// Live updates: one `GET /api/v1/events` stream while the app is in the foreground and signed in
/// (docs/thuis/cache-and-sync.md, "Live updates").
///
/// - Every message goes to ``deliver`` on the main actor, in arrival order (core hands it on to
///   every `EventSubscriber`).
/// - Resumes with `Last-Event-ID` (the last `id:` seen, in memory only). A 422 for an id the server
///   no longer knows drops it and delivers `.reset`.
/// - Nothing at all for 45 s (the server comments `: keep-alive` every 20 s): the connection is
///   dead, reconnect.
/// - `event: closed`: `replaced` stays closed until the next ``start()`` (the next foreground);
///   `access_lost` is delivered and the stream stops: core makes one `GET /me`, whose 401 signs out
///   and anything else calls ``start()`` again; `shutdown` and unknown reasons reconnect.
/// - Transport errors and a stream that just ends reconnect after 1, 2, 5, 10, then 30 s.
/// - A 401 stops it (the client's middleware has already told the session). A 403 (an agent
///   credential) stops it too.
/// - Never more than one connection from this process (the server keeps at most 5 per person).
public actor EventStream {
    /// The waits between reconnects, the last one repeating.
    public static let backoff: [Duration] = [.seconds(1), .seconds(2), .seconds(5), .seconds(10), .seconds(30)]
    /// No bytes for this long means the connection is dead.
    public static let silenceLimit: Duration = .seconds(45)

    private let client: Client
    private let clock: any Clock<Duration>
    private let deliver: @MainActor @Sendable (EventStreamMessage) -> Void
    private var task: Task<Void, Never>?
    private var lastEventID: String?
    private var generation = 0

    public init(client: Client, clock: any Clock<Duration> = ContinuousClock(), deliver: @escaping @MainActor @Sendable (EventStreamMessage) -> Void) {
        self.client = client
        self.clock = clock
        self.deliver = deliver
    }

    /// Whether a connection loop is running (connected, or waiting to reconnect).
    public var isRunning: Bool { task != nil }

    /// Opens the stream unless it is already running.
    public func start() {
        guard task == nil else { return }
        generation += 1
        let generation = generation
        task = Task { await self.run(generation: generation) }
    }

    /// Closes the stream (background, sign-out). ``start()`` opens it again.
    public func stop() {
        task?.cancel()
        task = nil
    }

    /// The id the next connection resumes after (tests).
    public var resumeID: String? { lastEventID }

    private func finished(generation: Int) {
        if generation == self.generation { task = nil }
    }

    private enum End {
        /// Reconnect after the next backoff step.
        case reconnect
        /// Reconnect at once (a dead connection after a good run, an unknown resume id).
        case reconnectNow
        /// Stop until `start()`.
        case stop
    }

    private func run(generation: Int) async {
        var attempt = 0
        while !Task.isCancelled {
            let end = await connectOnce(onConnected: { attempt = 0 })
            if Task.isCancelled { break }
            switch end {
            case .stop:
                finished(generation: generation)
                return
            case .reconnectNow:
                continue
            case .reconnect:
                let wait = Self.backoff[min(attempt, Self.backoff.count - 1)]
                attempt += 1
                do { try await clock.sleep(for: wait) } catch { break }
            }
        }
        finished(generation: generation)
    }

    private func connectOnce(onConnected: () -> Void) async -> End {
        let output: Operations.EventsStreamOpen.Output
        do {
            output = try await client.eventsStreamOpen(headers: .init(lastEventID: lastEventID))
        } catch {
            return .reconnect
        }
        switch output {
        case .ok(let ok):
            guard case .textEventStream(let body) = ok.body else { return .reconnect }
            onConnected()
            return await read(body)
        case .unauthorized, .forbidden:
            return .stop
        case .unprocessableContent:
            // The resume id is not one the server knows: start fresh and let everyone reload.
            lastEventID = nil
            await deliver(.reset)
            return .reconnectNow
        default:
            return .reconnect
        }
    }

    private func record(id: String?) {
        if let id, !id.isEmpty { lastEventID = id }
    }

    private enum ReadEnd: Sendable {
        case ended
        case silent
        case closed(StreamClosedReason)
    }

    private func read(_ body: HTTPBody) async -> End {
        let activity = Mutex(0)
        let deliver = deliver
        let clock = clock
        let end: ReadEnd = await withTaskGroup(of: ReadEnd?.self) { group in
            group.addTask {
                var parser = ServerSentEventParser()
                do {
                    for try await chunk in body {
                        activity.withLock { $0 += 1 }
                        for message in parser.feed(chunk) {
                            await self.record(id: message.id)
                            guard let mapped = Self.map(message) else { continue }
                            await deliver(mapped)
                            if case .closed(let reason) = mapped { return .closed(reason) }
                        }
                    }
                    return .ended
                } catch {
                    return .ended
                }
            }
            group.addTask {
                var seen = activity.withLock { $0 }
                while true {
                    do { try await clock.sleep(for: Self.silenceLimit) } catch { return nil }
                    let now = activity.withLock { $0 }
                    if now == seen { return .silent }
                    seen = now
                }
            }
            var first: ReadEnd?
            while first == nil, let next = await group.next() {
                first = next
            }
            group.cancelAll()
            return first ?? .ended
        }
        switch end {
        case .ended: return .reconnect
        case .silent: return .reconnectNow
        case .closed(.replaced), .closed(.accessLost): return .stop
        case .closed(.shutdown), .closed(.unknown): return .reconnect
        }
    }

    /// One SSE message as the app sees it; nil for messages that carry nothing for it.
    static func map(_ message: ServerSentEventParser.Message) -> EventStreamMessage? {
        switch message.event {
        case "reset":
            return .reset
        case "closed":
            let reason = (try? JSONDecoder().decode([String: String].self, from: Data(message.data.utf8)))?["reason"]
            return .closed(reason.flatMap(StreamClosedReason.init(rawValue:)) ?? .unknown)
        default:
            guard let event = ThuisEvent(json: Data(message.data.utf8)) else { return nil }
            return .event(event)
        }
    }
}

extension ThuisEvent {
    /// From one `data:` line: the server's `Event` as JSON. Nil when it is not one.
    public init?(json: Data) {
        let decoder = JSONDecoder()
        let transcoder = ThuisDateTranscoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            let text = try decoder.singleValueContainer().decode(String.self)
            return try transcoder.decode(text)
        }
        guard let event = try? decoder.decode(Components.Schemas.Event.self, from: json) else { return nil }
        let payload = (try? JSONEncoder().encode(event.payload)) ?? Data("{}".utf8)
        self.init(
            id: event.id,
            type: event._type,
            at: event.at,
            spaceID: event.spaceId,
            entity: event.entity,
            entityID: event.entityId,
            payload: payload
        )
    }
}
