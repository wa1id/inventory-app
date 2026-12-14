//! A small server-sent events reader (the agent stream sends `hello`, `job`
//! and keep-alive comments).

/// Longest line accepted (events are small; a `job` is about 200 bytes).
const MAX_LINE: usize = 64 * 1024;

/// One event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// `event:` (`message` when absent).
    pub event: String,
    /// `id:`.
    pub id: Option<String>,
    /// `data:` lines joined with `\n`.
    pub data: String,
}

/// Turns chunks of the response body into events.
#[derive(Debug, Default)]
pub struct Parser {
    buffer: Vec<u8>,
    event: Option<String>,
    id: Option<String>,
    data: Vec<String>,
}

impl Parser {
    /// Adds a chunk and returns the events it completed. Errors when a line
    /// grows past 64 KiB (not an event stream).
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<Event>, String> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.buffer.drain(..=end).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line);
            if line.is_empty() {
                if let Some(event) = self.dispatch() {
                    events.push(event);
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((&line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.event = Some(value.to_owned()),
                "id" => self.id = Some(value.to_owned()),
                "data" => self.data.push(value.to_owned()),
                _ => {}
            }
        }
        if self.buffer.len() > MAX_LINE {
            return Err("the server sent a line longer than 64 KiB".to_owned());
        }
        Ok(events)
    }

    fn dispatch(&mut self) -> Option<Event> {
        let event = self.event.take();
        let id = self.id.take();
        if self.data.is_empty() {
            return None;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        Some(Event {
            event: event.unwrap_or_else(|| "message".to_owned()),
            id,
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_split_anywhere_are_put_back_together() {
        let stream = b": keep-alive\n\nevent: hello\ndata: {\"printer_ids\":[]}\n\nevent: job\r\nid: 7\r\ndata: {\"id\":\r\ndata: 1}\r\n\r\ndata: plain\n\n";
        for split in 0..stream.len() {
            let mut parser = Parser::default();
            let mut events = parser.feed(&stream[..split]).unwrap();
            events.extend(parser.feed(&stream[split..]).unwrap());
            assert_eq!(
                events,
                [
                    Event {
                        event: "hello".into(),
                        id: None,
                        data: "{\"printer_ids\":[]}".into()
                    },
                    Event {
                        event: "job".into(),
                        id: Some("7".into()),
                        data: "{\"id\":\n1}".into()
                    },
                    Event {
                        event: "message".into(),
                        id: None,
                        data: "plain".into()
                    },
                ],
                "split at {split}"
            );
        }
    }

    #[test]
    fn endless_lines_are_refused() {
        let mut parser = Parser::default();
        assert!(parser.feed(&vec![b'x'; MAX_LINE + 1]).is_err());
    }
}
