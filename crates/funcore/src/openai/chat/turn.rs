//! A turn over the WebSocket: the thread state the socket holds, and its retry.

use super::answer::{Answer, is_thought_encrypted};
use super::request::response_create;
use crate::base::checksum::crc32_from;
use crate::openai::fault::Fault;
use crate::openai::models::Thinking;
use crate::openai::refusal::Refusal;
use alloc::string::String;
use alloc::vec::Vec;

pub(super) const PREVIOUS_NOT_FOUND: &str = "previous_response_not_found";
const CONNECTION_LIMIT: &str = "websocket_connection_limit_reached";

// The instructions and items an answer the socket holds stands on, by the items' count and a checksum of them all: a thread that differs in any of them, as where a message is kept without the photo it was sent with or the instructions were rebuilt, goes whole.
#[derive(Clone, PartialEq, Eq, Debug)]
struct ThreadMark {
    count: usize,
    sum: u32,
}

// The checksum of items in their order, each ended by a line break, on from `sum`.
fn sum_of<'a>(sum: u32, items: impl IntoIterator<Item = &'a str>) -> u32 {
    items.into_iter().fold(sum, |sum, item| crc32_from(crc32_from(sum, item.as_bytes()), b"\n"))
}

impl ThreadMark {
    fn new(instructions: &str, items: &[&str], output: &[String]) -> ThreadMark {
        let held = sum_of(0, core::iter::once(instructions).chain(items.iter().copied()));
        ThreadMark { count: items.len() + output.len(), sum: sum_of(held, output.iter().map(String::as_str)) }
    }

    fn is_prefix_of(&self, instructions: &str, items: &[&str]) -> bool {
        items
            .get(..self.count)
            .is_some_and(|held| sum_of(0, core::iter::once(instructions).chain(held.iter().copied())) == self.sum)
    }
}

/// What a turn over the WebSocket does after the service refused its request.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Retry {
    // The service no longer holds the answer the request went on from: the thread goes again in full.
    FullThread,
    // The socket has stood as long as it may: the turn fails this time, and the next goes over a new one.
    NewSocket(Fault),
    Fail(Fault),
}

/// The retry of a refused request; `is_continued` where it went on from an answer the socket holds.
pub fn decide_retry(refusal: &Refusal, status: Option<u16>, is_continued: bool) -> Retry {
    if refusal.code == PREVIOUS_NOT_FOUND && is_continued {
        Retry::FullThread
    } else if refusal.code == CONNECTION_LIMIT {
        Retry::NewSocket(Fault::Temporary(refusal.to_log_line(status)))
    } else {
        Retry::Fail(Fault::from_refusal(status, refusal))
    }
}

/// The items of a thread that OpenAI reads: all but the thoughts of another service's models, which are not encrypted as its own are.
pub fn readable<'a>(items: &[&'a str]) -> Vec<&'a str> {
    items.iter().copied().filter(|item| is_thought_encrypted(item) != Some(false)).collect()
}

/// Where a request stands among those of a turn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Round {
    pub is_first: bool,
    // No function can be called any more: DeepInfra's models alone are held to a last round.
    pub is_last: bool,
}

/// The thread state of the conversation's WebSocket between turns: the id of the answer the service holds, with the items it holds with it.
#[derive(Default)]
pub struct SocketThread {
    previous: Option<(String, ThreadMark)>,
}

impl SocketThread {
    /// The request of a turn of the thread `items` to `thinking`, whether it goes on from the answer the socket holds, and the item it starts at: those new to that answer where the thread goes on from it and `is_full` is false, else all; that answer is let go of, since a failed request has the service let go of it.
    pub fn next_turn(
        &mut self,
        (instructions, items, tools): (&str, &[&str], &str),
        thinking: Thinking,
        is_full: bool,
    ) -> (String, bool, usize) {
        let previous = self.previous.take().filter(|(_, mark)| !is_full && mark.is_prefix_of(instructions, items));
        let (id, start) = previous.map_or((None, 0), |(id, mark)| (Some(id), mark.count));
        let request = response_create(thinking, instructions, &items[start..], tools, id.as_deref());
        (request, id.is_some(), start)
    }

    /// Takes the end of a turn's answer to the thread `items` under `instructions`: the socket holds it by its id, with them and the items it added.
    pub fn note_answer(&mut self, instructions: &str, items: &[&str], answer: &Answer) {
        self.previous = answer.id.clone().map(|id| (id, ThreadMark::new(instructions, items, &answer.output)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::output::COMPLETED;
    use alloc::vec;

    #[test]
    fn thread_mark_prefix() {
        let (a, b, c) = ("{\"n\":1}", "{\"n\":2}", "{\"n\":3}");
        let mark = ThreadMark::new("x", &[a], &[b.into()]);
        assert_eq!(mark.count, 2);
        assert!(
            mark.is_prefix_of("x", &[a, b]) && mark.is_prefix_of("x", &[a, b, c]),
            "the thread as it was kept, and grown"
        );
        assert!(
            !mark.is_prefix_of("x", &[a]) && !mark.is_prefix_of("x", &[a, c, b]),
            "a shorter thread, or another one"
        );
        assert!(!mark.is_prefix_of("x", &[c, b]), "nor one whose earlier item is another, its last the same");
        assert!(!mark.is_prefix_of("x", &["{\"type\":\"compaction\"}", c]), "nor one that was folded");
        assert!(!mark.is_prefix_of("y", &[a, b]), "nor the same under instructions rebuilt");
        let empty = ThreadMark::new("x", &[], &[]);
        assert!(
            empty.is_prefix_of("x", &[]) && empty.is_prefix_of("x", &[a]),
            "what went ahead of a thread with nothing in it"
        );
    }

    fn done(id: &str) -> Answer {
        Answer { id: Some(id.into()), status: COMPLETED.into(), ..Answer::default() }
    }

    #[test]
    fn new_items_only() {
        let (a, b, c) = ("{\"n\":1}", "{\"n\":2}", "{\"n\":3}");
        let mut thread = SocketThread::default();
        let chat = Thinking::STANDARD;
        let next_turn =
            |thread: &mut SocketThread, items: &[&str], is_full| thread.next_turn(("x", items, "[]"), chat, is_full);
        let (request, is_continued, start) = next_turn(&mut thread, &[a], false);
        assert_eq!((is_continued, start), (false, 0), "a socket that keeps nothing is sent the thread whole");
        assert!(
            request.contains("\"input\":[{\"type\":\"message\",\"role\":\"developer\",\"content\":[{\"type\":\"input_text\",\"text\":\"x\"}]},{\"n\":1}]")
                && !request.contains("previous_response_id"),
            "the instructions ahead of it: {request}"
        );
        let answer = Answer { output: vec![b.into()], ..done("resp_1") };
        thread.note_answer("x", &[a], &answer);
        let (request, is_continued, start) = next_turn(&mut thread, &[a, b, c], false);
        assert_eq!((is_continued, start), (true, 2), "the next carries what is new to the answer and its items");
        assert!(request.contains("\"previous_response_id\":\"resp_1\"") && request.contains("\"input\":[{\"n\":3}]"));
        assert!(!next_turn(&mut thread, &[a, b, c], false).1, "the answer a request went on from is kept no more");
        thread.note_answer("x", &[a], &answer);
        assert!(!next_turn(&mut thread, &[a, b, c], true).1, "a thread that goes whole");
        thread.note_answer("x", &[a], &answer);
        assert!(!next_turn(&mut thread, &[a], false).1, "and one that does not begin with what is kept");
        thread.note_answer("y", &[a], &answer);
        assert!(!next_turn(&mut thread, &[a, b, c], false).1, "and one under instructions rebuilt since");
        thread.note_answer("x", &[c], &answer);
        assert!(next_turn(&mut thread, &[c, b], false).1, "a round of the turn a photo went in goes on with it");
        thread.note_answer("x", &[c], &answer);
        assert!(
            !next_turn(&mut thread, &[a, b, c], false).1,
            "the turn after, whose thread keeps that message without its photo, goes whole"
        );
    }

    #[test]
    fn openai_turn_unchanged() {
        let own = [
            r#"{"type":"message","role":"user","content":[]}"#,
            r#"{"type":"reasoning","encrypted_content":"gAAA","summary":[]}"#,
            r#"{"type":"web_search_call","action":{"type":"search","query":"x"}}"#,
            r#"{"type":"function_call","name":"x","call_id":"1","arguments":"{}"}"#,
            r#"{"type":"compaction","encrypted_content":"gAAA"}"#,
        ];
        assert_eq!(readable(&own), own, "a thread OpenAI's models alone wrote goes as it is");
        let foreign = r#"{"type":"reasoning","summary":[],"content":[{"type":"reasoning_text","text":"Hm."}]}"#;
        assert_eq!(readable(&[own[0], foreign, own[3]]), [own[0], own[3]]);
    }

    #[test]
    fn retries() {
        let with_code = |code: &str| Refusal { code: code.into(), message: "x".into() };
        assert_eq!(
            [
                decide_retry(&with_code(PREVIOUS_NOT_FOUND), Some(400), true),
                decide_retry(&with_code(PREVIOUS_NOT_FOUND), Some(400), false),
                decide_retry(&with_code(CONNECTION_LIMIT), Some(400), false),
                decide_retry(&with_code("x"), Some(503), true)
            ],
            [
                Retry::FullThread,
                Retry::Fail(Fault::Refused("status 400, previous_response_not_found: x".into())),
                Retry::NewSocket(Fault::Temporary("status 400, websocket_connection_limit_reached: x".into())),
                Retry::Fail(Fault::Temporary("status 503, x: x".into()))
            ],
            "an answer the service holds no more has the thread go whole, a socket that has stood as long as it may is spent this time, and any other refusal fails the turn as its status says"
        );
        assert_eq!(
            Fault::from_refusal(None, &with_code("server_error")),
            Fault::Refused("server_error: x".into()),
            "an answer that failed comes with no status, and is refused"
        );
    }
}
