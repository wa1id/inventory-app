import Foundation

/// The `text/event-stream` framing of `GET /api/v1/events` (the WHATWG rules the server's axum
/// `Sse` writes): lines `field: value`, a blank line ends a message, `:` lines are comments (the
/// server's `: keep-alive` and `: connected`). Bytes go in as they arrive; complete messages come
/// out. Our own parser rather than OpenAPIRuntime's `asDecodedServerSentEvents()`, because the
/// stream's watchdog must see the comments too (a keep-alive every 20 s; nothing for 45 s means
/// the connection is dead) and that sequence drops them.
public struct ServerSentEventParser: Sendable {
    /// One dispatched message.
    public struct Message: Sendable, Hashable {
        /// `event:`; "message" when the server sent none.
        public var event: String
        /// Every `data:` line, joined with `\n`.
        public var data: String
        /// `id:` of this message, when it had one.
        public var id: String?
    }

    private var buffer = [UInt8]()
    private var event = ""
    private var data = [String]()
    private var hasData = false
    private var id: String?

    public init() {}

    /// Feeds the next bytes. Returns the messages they completed, in order.
    public mutating func feed(_ bytes: some Sequence<UInt8>) -> [Message] {
        var out = [Message]()
        for byte in bytes {
            if byte == UInt8(ascii: "\n") {
                if buffer.last == UInt8(ascii: "\r") { buffer.removeLast() }
                if let message = line(String(decoding: buffer, as: UTF8.self)) { out.append(message) }
                buffer.removeAll(keepingCapacity: true)
            } else {
                buffer.append(byte)
            }
        }
        return out
    }

    private mutating func line(_ line: String) -> Message? {
        if line.isEmpty {
            defer { event = ""; data = []; hasData = false; id = nil }
            guard hasData || !event.isEmpty else { return nil }
            return Message(event: event.isEmpty ? "message" : event, data: data.joined(separator: "\n"), id: id)
        }
        if line.hasPrefix(":") { return nil }
        let field: Substring
        var value: Substring
        if let colon = line.firstIndex(of: ":") {
            field = line[..<colon]
            value = line[line.index(after: colon)...]
            if value.first == " " { value = value.dropFirst() }
        } else {
            field = Substring(line)
            value = ""
        }
        switch field {
        case "event": event = String(value)
        case "data": data.append(String(value)); hasData = true
        case "id": if !value.contains("\0") { id = String(value) }
        default: break // `retry:` and unknown fields
        }
        return nil
    }
}
