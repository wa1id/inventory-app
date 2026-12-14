@testable import AppCore
import Foundation
import InventoryTestSupport
import Synchronization
import Testing

@Suite struct AppCoreServerSentEventParserTests {
    @Test("messages, ids, comments, multi-line data and CRLF, split anywhere")
    func parses() {
        let text = ": connected\r\nretry: 3000\r\n\r\nid: e1\nevent: returns.case.updated\ndata: {\"a\":1}\n\n: keep-alive\n\nevent: closed\ndata: {\"reason\":\ndata: \"shutdown\"}\n\n"
        var parser = ServerSentEventParser()
        var messages: [ServerSentEventParser.Message] = []
        for chunk in text.utf8.map({ [$0] }) {
            messages += parser.feed(ArraySlice(chunk))
        }
        #expect(messages.count == 2)
        #expect(messages[0].id == "e1")
        #expect(messages[0].event == "returns.case.updated")
        #expect(messages[0].data == #"{"a":1}"#)
        #expect(messages[1].event == "closed")
        #expect(messages[1].data == "{\"reason\":\n\"shutdown\"}")
    }

    @Test("closed reasons, reset and events map to what the areas see")
    func maps() {
        func message(_ event: String, _ data: String) -> ServerSentEventParser.Message {
            ServerSentEventParser.Message(event: event, data: data, id: nil)
        }
        #expect(EventStream.map(message("reset", "{}")) == .reset)
        #expect(EventStream.map(message("closed", #"{"reason":"replaced"}"#)) == .closed(.replaced))
        #expect(EventStream.map(message("closed", #"{"reason":"access_lost"}"#)) == .closed(.accessLost))
        #expect(EventStream.map(message("closed", #"{"reason":"later"}"#)) == .closed(.unknown))
        let json = #"{"id":"e1","type":"space.member_removed","at":"2026-12-14T10:00:00.123Z","space_id":"sp1","entity":"space.member","entity_id":"m1","actor_id":null,"recipient_id":null,"payload":{"user_id":"u1"}}"#
        guard case .event(let event) = EventStream.map(message("space.member_removed", json)) else {
            Issue.record("not an event")
            return
        }
        #expect(event.type == "space.member_removed")
        #expect(event.module == "space")
        #expect(event.spaceID == "sp1")
        #expect(event.entityID == "m1")
        #expect(EventStream.map(message("x", "not json")) == nil)
    }
}

/// Collects what the stream delivers.
@MainActor
private final class AppCoreDelivered {
    var messages: [EventStreamMessage] = []
}

@Suite struct AppCoreEventStreamTests {
    private static let event = #"{"id":"%@","type":"notification.created","at":"2026-12-14T10:00:00Z","space_id":null,"entity":"notification","entity_id":"n1","actor_id":null,"recipient_id":"u1","payload":{}}"#

    private static func eventLines(_ id: String) -> String {
        "id: \(id)\nevent: notification.created\ndata: \(event.replacingOccurrences(of: "%@", with: id))\n\n"
    }

    /// A stream that sends `lines` and then stays open until cancelled (or ends when `ends`).
    private static func stream(_ lines: [String], ends: Bool = false) -> AppCoreAnswer {
        .stream(AsyncStream { continuation in
            for line in lines { continuation.yield(line) }
            if ends { continuation.finish() }
        })
    }

    private func make(_ transport: AppCoreScriptedTransport, clock: ManualClock) async -> (EventStream, AppCoreDelivered) {
        let delivered = await AppCoreDelivered()
        let stream = EventStream(client: AppCoreFixtures.client(transport), clock: clock) { message in
            delivered.messages.append(message)
        }
        return (stream, delivered)
    }

    /// Waits until the earliest sleeper on `clock` is due at `offset` (the backoff, not the watchdog).
    private func waitForDeadline(_ clock: ManualClock, _ offset: Duration) async throws {
        for _ in 0..<2000 where clock.nextDeadline?.offset != offset {
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(clock.nextDeadline?.offset == offset)
    }

    private func waitFor(_ count: Int, _ transport: AppCoreScriptedTransport) async throws {
        for _ in 0..<2000 where transport.sent("events_stream_open").count < count {
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(transport.sent("events_stream_open").count >= count)
    }

    @Test("transport errors reconnect after 1, 2, 5 s")
    func backoff() async throws {
        let clock = ManualClock()
        let transport = AppCoreScriptedTransport(["events_stream_open": [.failure]])
        let (stream, _) = await make(transport, clock: clock)
        await stream.start()
        try await waitFor(1, transport)
        try await clock.waitForSleepers()
        #expect(clock.nextDeadline?.offset == .seconds(1))
        await clock.advance(by: .seconds(1))
        try await waitFor(2, transport)
        try await clock.waitForSleepers()
        #expect(clock.nextDeadline?.offset == .seconds(3))
        await clock.advance(by: .seconds(2))
        try await waitFor(3, transport)
        try await clock.waitForSleepers()
        #expect(clock.nextDeadline?.offset == .seconds(8))
        await stream.stop()
    }

    @Test("events are delivered in order and the next connection resumes after the last id")
    func resumes() async throws {
        let clock = ManualClock()
        let transport = AppCoreScriptedTransport(["events_stream_open": [
            Self.stream([": connected\n\n", Self.eventLines("e1"), Self.eventLines("e2")], ends: true),
            Self.stream([": connected\n\n"]),
        ]])
        let (stream, delivered) = await make(transport, clock: clock)
        await stream.start()
        try await waitForDeadline(clock, .seconds(1))
        let messages = await delivered.messages
        #expect(messages.count == 2)
        #expect(await stream.resumeID == "e2")
        await clock.advance(by: .seconds(1))
        try await waitFor(2, transport)
        #expect(transport.sent("events_stream_open").last?.headerFields[.init("Last-Event-ID")!] == "e2")
        await stream.stop()
    }

    @Test("an id the server no longer knows (422) delivers reset and reconnects fresh")
    func unknownResumeID() async throws {
        let clock = ManualClock()
        let transport = AppCoreScriptedTransport(["events_stream_open": [
            Self.stream([Self.eventLines("e1")], ends: true),
            .problem(.unprocessableContent, AppCoreFixtures.problem(status: 422, code: "invalid")),
            Self.stream([": connected\n\n"]),
        ]])
        let (stream, delivered) = await make(transport, clock: clock)
        await stream.start()
        try await waitForDeadline(clock, .seconds(1))
        await clock.advance(by: .seconds(1))
        try await waitFor(3, transport)
        #expect(await delivered.messages.last == .reset)
        #expect(transport.sent("events_stream_open").last?.headerFields[.init("Last-Event-ID")!] == nil)
        await stream.stop()
    }

    @Test("45 s of silence is a dead connection: reconnect at once")
    func silence() async throws {
        let clock = ManualClock()
        let transport = AppCoreScriptedTransport(["events_stream_open": [Self.stream([": connected\n\n"])]])
        let (stream, _) = await make(transport, clock: clock)
        await stream.start()
        try await waitFor(1, transport)
        // The first watch may have started before the first bytes arrived: it then watches again.
        for _ in 0..<2 where transport.sent("events_stream_open").count < 2 {
            try await clock.waitForSleepers()
            await clock.advance(by: .seconds(45))
            for _ in 0..<200 where transport.sent("events_stream_open").count < 2 { try await Task.sleep(for: .milliseconds(5)) }
        }
        try await waitFor(2, transport)
        await stream.stop()
    }

    @Test("closed with replaced or access_lost stops; shutdown reconnects; 401 stops")
    func closedReasons() async throws {
        for (reason, reconnects) in [("replaced", false), ("access_lost", false), ("shutdown", true)] {
            let clock = ManualClock()
            let transport = AppCoreScriptedTransport(["events_stream_open": [
                Self.stream(["event: closed\ndata: {\"reason\":\"\(reason)\"}\n\n"]),
                Self.stream([": connected\n\n"]),
            ]])
            let (stream, delivered) = await make(transport, clock: clock)
            await stream.start()
            for _ in 0..<2000 where await delivered.messages.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
            if reconnects {
                try await waitForDeadline(clock, .seconds(1))
                await clock.advance(by: .seconds(1))
                try await waitFor(2, transport)
            } else {
                for _ in 0..<200 where await stream.isRunning { try await Task.sleep(for: .milliseconds(5)) }
                #expect(await stream.isRunning == false, "\(reason)")
                #expect(transport.sent("events_stream_open").count == 1)
            }
            await stream.stop()
        }
        let clock = ManualClock()
        let transport = AppCoreScriptedTransport(["events_stream_open": [.problem(.unauthorized, AppCoreFixtures.problem(status: 401, code: "unauthenticated"))]])
        let (stream, _) = await make(transport, clock: clock)
        await stream.start()
        for _ in 0..<200 where await stream.isRunning { try await Task.sleep(for: .milliseconds(5)) }
        #expect(await stream.isRunning == false)
    }
}
