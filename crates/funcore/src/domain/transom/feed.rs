//! transom's live feed: Server-Sent Events that tell each exchange anew as it changes.

use super::exchange::Exchange;
use super::service::is_id;
use crate::base::json::{is_object, text_at};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// How long the feed may be silent before its connection counts as lost: three of the server's keepalives.
pub const SILENCE: core::time::Duration = core::time::Duration::from_secs(45);
/// Why a feed is given up whose event has no end.
pub const TOO_LONG: &str = "an event with no end";
// The most of one event that is held: a view of a message with every character of it escaped.
const MAX_EVENT: usize = 1 << 20;

/// What the feed tells.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Event {
    Changed(Box<Exchange>),
    // The server keeps the exchange of that id no more.
    Gone(String),
}

/// An event that grew past what is held of one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TooLong;

/// The feed's text as it comes, cut anywhere.
#[derive(Default)]
pub struct Feed {
    // The line that has no end yet.
    line: Vec<u8>,
    // True behind a carriage return, which a line feed may follow as the same end.
    is_return: bool,
    name: String,
    data: Vec<u8>,
}

fn to_event(name: &str, data: &[u8]) -> Option<Event> {
    let data = core::str::from_utf8(data).ok()?;
    match name {
        "exchange" => Exchange::parse(data).map(|exchange| Event::Changed(exchange.into())),
        "gone" => {
            let id = Some(data).filter(|data| is_object(data)).and_then(|data| text_at(data, &["id"]));
            id.filter(|id| is_id(id)).map(|id| Event::Gone(id.into()))
        }
        // The server's word of a failure, behind which it closes, and what a server to come may tell.
        _ => None,
    }
}

impl Feed {
    /// Takes the next of the feed's bytes, and gives the events they complete; those that do not read are left out.
    pub fn take(&mut self, bytes: &[u8]) -> Result<Vec<Event>, TooLong> {
        let mut events = Vec::new();
        for &byte in bytes {
            let was_return = core::mem::replace(&mut self.is_return, byte == b'\r');
            match byte {
                b'\n' if was_return => {}
                b'\n' | b'\r' => events.extend(self.end_line()),
                _ if self.line.len() + self.data.len() >= MAX_EVENT => return Err(TooLong),
                _ => self.line.push(byte),
            }
        }
        Ok(events)
    }

    // A blank line ends an event; any other is a field of it, or a comment, as a keepalive is.
    fn end_line(&mut self) -> Option<Event> {
        let line = core::mem::take(&mut self.line);
        if line.is_empty() {
            let (name, data) = (core::mem::take(&mut self.name), core::mem::take(&mut self.data));
            return to_event(&name, &data);
        }
        let end = line.iter().position(|byte| *byte == b':').unwrap_or(line.len());
        let value = line.get(end + 1..).unwrap_or_default();
        let value = value.strip_prefix(b" ").unwrap_or(value);
        match &line[..end] {
            b"event" => self.name = String::from_utf8_lossy(value).into_owned(),
            b"data" => {
                if !self.data.is_empty() {
                    self.data.push(b'\n');
                }
                self.data.extend_from_slice(value);
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::transom::exchange::tests::exchange;
    use alloc::vec;

    const STREAM: &[u8] = b": hello\n\nevent: exchange\ndata: {\"id\":\"a\",\"from\":\"@deployer\",\ndata: \"to\":\"@sam\"}\n\n:\n\nevent:gone\r\ndata:{\"id\":\"b\"}\r\n\r\nid: 7\nevent: new\ndata: {}\n\nevent: exchange\ndata: {\"id\":";

    #[test]
    fn events_at_any_cut() {
        let expected = vec![Event::Changed(exchange("a", "").into()), Event::Gone("b".into())];
        assert_eq!(Feed::default().take(STREAM), Ok(expected.clone()));
        for cut in 1..STREAM.len() {
            let mut feed = Feed::default();
            let first = feed.take(&STREAM[..cut]).unwrap();
            let events: Vec<Event> = first.into_iter().chain(feed.take(&STREAM[cut..]).unwrap()).collect();
            assert_eq!(events, expected, "cut at {cut}");
        }
    }

    #[test]
    fn unreadable_events_passed_over() {
        let stream = b"event: exchange\ndata: not JSON\n\nevent: gone\ndata: {\"id\":\"../x\"}\n\nevent: exchange\ndata: \xFF\n\nevent: error\ndata: the store is away\n\ndata: {\"id\":\"a\"}\n\nevent: gone\ndata: {\"id\":\"c\"}\n\n";
        assert_eq!(Feed::default().take(stream), Ok(vec![Event::Gone("c".into())]), "and the next is read");
    }

    #[test]
    fn endless_event_refused() {
        let mut feed = Feed::default();
        assert_eq!(feed.take(&vec![b'x'; MAX_EVENT]), Ok(vec![]));
        assert_eq!(feed.take(b"x"), Err(TooLong), "a line with no end");
        let mut feed = Feed::default();
        let line = [&b"data: "[..], &vec![b'x'; 1 << 10], b"\n"].concat();
        assert!((0..=MAX_EVENT >> 10).any(|_| feed.take(&line).is_err()), "lines without an event's end");
    }
}
