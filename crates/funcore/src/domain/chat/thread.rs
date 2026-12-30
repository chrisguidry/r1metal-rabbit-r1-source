//! The conversation's stored seed, switches and thread of items.

use super::onboarding::{Plan, SEED_BYTES};
use crate::base::code::{hex, unhex};
use crate::base::json::{text_at, value_at};
use crate::openai::chat::answer::{COMPACTION, REASONING, answered_call_id, call_id, is_thought_encrypted, item_type};
use crate::openai::chat::request::function_output;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

const WORD_ONBOARDED: &str = "onboarded";
const WORD_MUTED: &str = "muted";
/// The log line of a thread whose oldest turns were let go of.
pub const TRIMMED_LINE: &str =
    "chat: the thread's oldest turns are let go of, for it had grown past what the model is sent";
// The line of the thread's file behind the items that stood when something was last forgotten.
const FORGOTTEN: &str = "forgotten";
// The line of the thread's file that tells that the thread holds what transom told, and how the functions that tell it are named.
const TRANSOM: &str = "transom";
const TRANSOM_CALL: &str = "_transom";
const CUT_OFF: &str = "Cut off before its answer was kept: whether it was carried out is not known.";

/// The conversation's stored switches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RobotState {
    seed: [u8; SEED_BYTES],
    pub is_onboarded: bool,
    pub is_muted: bool,
}

impl RobotState {
    /// A conversation never held, its plan drawn from those random bytes.
    pub const fn new(seed: [u8; SEED_BYTES]) -> RobotState {
        RobotState { seed, is_onboarded: false, is_muted: false }
    }

    /// The state's file text.
    pub fn to_text(&self) -> String {
        let mut text = format!("{}\n", hex(&self.seed));
        for (is_on, word) in [(self.is_onboarded, WORD_ONBOARDED), (self.is_muted, WORD_MUTED)] {
            if is_on {
                text.push_str(word);
                text.push('\n');
            }
        }
        text
    }

    /// Parses the file text; none without a whole seed.
    pub fn parse(text: &str) -> Option<RobotState> {
        let mut lines = text.lines().map(str::trim);
        let seed = unhex(lines.next()?)?.try_into().ok()?;
        let words: Vec<&str> = lines.collect();
        Some(RobotState { seed, is_onboarded: words.contains(&WORD_ONBOARDED), is_muted: words.contains(&WORD_MUTED) })
    }

    /// The first conversation's plan while it goes on.
    pub fn plan(&self) -> Option<Plan> {
        (!self.is_onboarded).then(|| Plan::draw(&self.seed))
    }
}

/// The items sent to the service every turn: from the newest compaction item on.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Thread {
    // The items, oldest first, one line each.
    pub(crate) items: Vec<String>,
    // How many of them stood when a fact or a day was last forgotten, which no summary may bring back.
    pub(super) forgotten: usize,
    // The file does not tell that yet: the next item's line brings it.
    pub(super) is_mark_due: bool,
    // One of them is a thought of another service's models, which OpenAI cannot read.
    pub(super) has_foreign_thought: bool,
    // A function told of transom's inbox, other people's words, which a fold of the thread may keep: so until the thread is cleared.
    pub(super) holds_transom: bool,
}

/// The change of the thread's file after a new item.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FileChange {
    // The whole file: the item folded all before it.
    Rewrite(String),
    // The item's line for the file's end.
    Line(String),
}

impl FileChange {
    /// True where the item folded all before it.
    pub fn is_folded(&self) -> bool {
        matches!(self, FileChange::Rewrite(_))
    }
}

/// A message of a turn that goes with a photo: its place in the thread, which keeps it without, and as the turn's requests send it.
pub struct Shown {
    at: usize,
    kept: String,
    sent: String,
}

fn is_item(line: &str) -> bool {
    line.starts_with('{') && value_at(line, &[]).is_some_and(|value| value.len() == line.len())
}

// True for the first item of a turn, before which a thread may be cut: a call and its output stand between two of them.
pub(super) fn is_user_message(item: &str) -> bool {
    text_at(item, &["type"]) == Some("message") && text_at(item, &["role"]) == Some("user")
}

fn to_line(item: &str) -> String {
    format!("{item}\n")
}

impl Thread {
    /// Parses the file, skipping a line a cut write left, so it costs its own item and no later turn: the service refuses a thread with an output of no call, which is skipped too, or a call of no output, which is answered as cut off.
    pub fn parse(file: &str) -> Thread {
        let mut thread = Thread::default();
        for line in file.lines().map(str::trim).filter(|line| is_item(line) || [FORGOTTEN, TRANSOM].contains(line)) {
            if line == FORGOTTEN {
                thread.forgotten = thread.items.len();
            } else if line == TRANSOM {
                thread.holds_transom = true;
            } else if answered_call_id(line).is_none_or(|call| thread.has_call(call)) {
                thread.push(line.into());
            }
        }
        thread.answer_cut_calls();
        thread
    }

    fn call(&self, id: &str) -> Option<&String> {
        self.items.iter().rev().find(|item| call_id(item) == Some(id))
    }

    fn has_call(&self, id: &str) -> bool {
        self.call(id).is_some()
    }

    fn answer_cut_calls(&mut self) {
        for at in (0..self.items.len()).rev() {
            let Some(call) = call_id(&self.items[at]) else { continue };
            if !self.items[at + 1..].iter().any(|item| answered_call_id(item) == Some(call)) {
                let output = function_output(call, CUT_OFF);
                self.items.insert(at + 1, output);
                self.forgotten += usize::from(at < self.forgotten);
            }
        }
    }

    /// Adds an item and returns the file's change.
    pub fn add(&mut self, item: String) -> FileChange {
        let has_mark = core::mem::take(&mut self.is_mark_due) && self.forgotten == self.items.len();
        let mark = if has_mark { to_line(FORGOTTEN) } else { String::new() };
        let line = mark + &to_line(&item);
        if self.push(item) { FileChange::Rewrite(self.to_text()) } else { FileChange::Line(line) }
    }

    fn push(&mut self, item: String) -> bool {
        let kind = item_type(&item);
        let is_fold = kind == COMPACTION;
        self.has_foreign_thought |= kind == REASONING && is_thought_encrypted(&item) == Some(false);
        if is_fold {
            self.replace(0..self.items.len(), None);
        }
        self.items.push(item);
        is_fold
    }

    /// Adds the output of the call of that id and returns the file's change; none where the thread was forgotten since the call.
    pub fn add_output(&mut self, call: &str, output: &str) -> Option<FileChange> {
        let is_transom = text_at(self.call(call)?, &["name"]).is_some_and(|name| name.ends_with(TRANSOM_CALL));
        let is_first = is_transom && !self.holds_transom;
        self.holds_transom |= is_transom;
        let change = self.add(function_output(call, output));
        // The mark stands first in the file.
        Some(if is_first { FileChange::Rewrite(self.to_text()) } else { change })
    }

    /// Adds a message as it is `kept`, without its photo; beside the file's change, how the turn's requests send it.
    pub fn add_shown(&mut self, kept: String, sent: String) -> (FileChange, Shown) {
        let change = self.add(kept.clone());
        (change, Shown { at: self.items.len() - 1, kept, sent })
    }

    /// The items as a request of the turn sends them: each of `shown` in the place of the item it is kept as, while that item stands. Items before it may have gone since it was added, and none come there, so it is the last of its words up to where it was added.
    pub fn to_sent<'a>(&'a self, shown: &'a [Shown]) -> Vec<&'a str> {
        let mut sent: Vec<&str> = self.items.iter().map(String::as_str).collect();
        let mut end = sent.len();
        for shown in shown.iter().rev() {
            end = end.min(shown.at + 1);
            if let Some(at) = self.items[..end].iter().rposition(|item| *item == shown.kept) {
                (sent[at], end) = (&shown.sent, at);
            }
        }
        sent
    }

    /// Those of a request's items that OpenAI reads: all, but where another service's models wrote thoughts, which are not encrypted as its own are.
    pub fn to_openai<'a>(&self, mut items: Vec<&'a str>) -> Vec<&'a str> {
        if self.has_foreign_thought {
            items.retain(|item| is_thought_encrypted(item) != Some(false));
        }
        items
    }

    /// Lets every item go and returns the file's change.
    pub fn clear(&mut self) -> FileChange {
        self.replace(0..self.items.len(), None);
        self.holds_transom = false;
        FileChange::Rewrite(self.to_text())
    }

    /// Lets the oldest turns go where the items hold more than `most` bytes, until they hold half or less or the newest turn alone stands, and returns the file's change; none where they fit or none can go. A service's fold of what came before stays, uncounted: it alone reads it; so does the device's own summary, which is short.
    pub fn trim(&mut self, most: usize) -> Option<FileChange> {
        let first = self.head_count();
        if self.size_from(first) <= most {
            return None;
        }
        let newest = self.items.iter().rposition(|item| is_user_message(item)).unwrap_or(first);
        let end = self.start_of_newest(first, most / 2).min(newest);
        if end <= first {
            return None;
        }
        self.replace(first..end, None);
        Some(FileChange::Rewrite(self.to_text()))
    }

    // The bytes of the items from that one on, each with its line's end.
    pub(super) fn size_from(&self, first: usize) -> usize {
        self.items.iter().skip(first).map(|item| item.len() + 1).sum()
    }

    // Where the newest whole turns begin that hold `most` bytes or less, behind the first items; the thread's end where the last one holds more.
    pub(super) fn start_of_newest(&self, first: usize, most: usize) -> usize {
        let (mut held, mut start) = (0, self.items.len());
        for (at, item) in self.items.iter().enumerate().skip(first).rev() {
            held += item.len() + 1;
            if held > most {
                break;
            }
            if is_user_message(item) {
                start = at;
            }
        }
        start
    }

    // Puts `item`, or none, in the place of those items; what was forgotten is still told by the items that stay.
    pub(super) fn replace(&mut self, range: Range<usize>, item: Option<String>) {
        let gone = self.forgotten.clamp(range.start, range.end) - range.start;
        let has_later = self.forgotten > range.end;
        self.forgotten = self.forgotten - gone + usize::from(has_later && item.is_some());
        self.items.splice(range, item);
        self.has_foreign_thought &= self.items.iter().any(|item| is_thought_encrypted(item) == Some(false));
    }

    /// The text of the thread's file.
    pub fn to_text(&self) -> String {
        let (before, since) = self.items.split_at(self.forgotten.min(self.items.len()));
        let mark = (!before.is_empty()).then(|| to_line(FORGOTTEN));
        let transom = self.holds_transom.then(|| to_line(TRANSOM));
        let items = before.iter().map(|item| to_line(item)).chain(mark).chain(since.iter().map(|item| to_line(item)));
        transom.into_iter().chain(items).collect()
    }

    /// True where the file it was parsed from holds more than items.
    pub fn needs_rewrite(&self, file: &str) -> bool {
        self.to_text() != file
    }
}

/// True for a conversation never held.
pub fn is_never_held(state: Option<&RobotState>, thread: &Thread) -> bool {
    state.is_some_and(|state| state.plan().is_some()) && thread.items.is_empty()
}

pub(super) fn to_log_line(thread: &Thread, fact_count: usize, state: Option<&RobotState>) -> String {
    let has_met = !thread.items.is_empty() || state.is_some_and(|state| state.is_onboarded);
    let status = if has_met { "met before" } else { "never met" };
    format!("{} items of the thread, {fact_count} facts learned, {status}", thread.items.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::chat::request::user_message;
    use alloc::vec;

    #[test]
    fn state_round_trip() {
        let mut state = RobotState::new([7; SEED_BYTES]);
        assert_eq!(state.to_text(), "07070707070707070707070707070707\n");
        assert_eq!(RobotState::parse(&state.to_text()), Some(state));
        state.is_onboarded = true;
        state.is_muted = true;
        assert_eq!(state.to_text(), "07070707070707070707070707070707\nonboarded\nmuted\n");
        assert_eq!(RobotState::parse(&state.to_text()), Some(state));
        assert!(state.plan().is_none());
        assert_eq!((RobotState::parse(""), RobotState::parse("0707\n")), (None, None));
    }

    #[test]
    fn compaction_and_cut_line() {
        let mut thread = Thread::default();
        assert_eq!(thread.add(r#"{"type":"message"}"#.into()), FileChange::Line("{\"type\":\"message\"}\n".into()));
        let change = thread.add(r#"{"type":"compaction"}"#.into());
        assert!(change.is_folded());
        assert_eq!(thread.items, vec![r#"{"type":"compaction"}"#]);
        let file = format!("{}{{\"type\":\"mess", thread.to_text());
        let parsed = Thread::parse(&file);
        assert_eq!(parsed.items.len(), 1);
        assert!(parsed.needs_rewrite(&file) && !parsed.needs_rewrite(&thread.to_text()));
    }

    #[test]
    fn calls_and_outputs_paired() {
        let call = |id: &str| format!(r#"{{"type":"function_call","name":"x","call_id":"{id}","arguments":"{{}}"}}"#);
        let mut thread = Thread::default();
        thread.add(call("1"));
        assert_eq!(thread.add_output("1", "saved"), Some(FileChange::Line(to_line(&function_output("1", "saved")))));
        let file = thread.to_text();
        assert_eq!(Thread::parse(&file), thread, "a call with its output stays as it is");
        thread.add(call("2"));
        thread.add(call("3"));
        thread.add_output("3", "done");
        let file = thread.to_text();
        let parsed = Thread::parse(&file);
        assert_eq!(
            parsed.items[2..],
            [call("2"), function_output("2", CUT_OFF), call("3"), function_output("3", "done")],
            "a call whose output was never written is answered as cut off"
        );
        let marked = Thread::parse(&format!("{file}{FORGOTTEN}\n{}\n", user_message("a", &[])));
        assert_eq!((marked.forgotten, marked.items.len()), (6, 7), "the mark stays behind what stood before it");
        assert!(parsed.needs_rewrite(&file) && Thread::parse(&parsed.to_text()) == parsed, "once");
        assert_eq!(Thread::parse(&function_output("1", "saved")), Thread::default(), "an output of no call goes");
        thread.clear();
        assert_eq!(
            (thread.add_output("3", "done"), thread.items.len()),
            (None, 0),
            "a thread forgotten during a turn takes no output of a call it let go of"
        );
    }

    #[test]
    fn transom_marks_its_thread_until_it_is_cleared() {
        let call = |id: &str, name: &str| {
            format!(r#"{{"type":"function_call","name":"{name}","call_id":"{id}","arguments":"{{}}"}}"#)
        };
        let mut thread = Thread::default();
        thread.add(call("1", "read_signal"));
        thread.add_output("1", "Lunch?");
        assert!(!thread.holds_transom && !thread.to_text().contains(TRANSOM));
        thread.add(call("2", "read_transom"));
        let change = thread.add_output("2", "Deploy?");
        assert!(thread.to_text().starts_with("transom\n"));
        assert_eq!(change, Some(FileChange::Rewrite(thread.to_text())));
        thread.add(call("3", "read_transom"));
        assert!(matches!(thread.add_output("3", "Deploy?"), Some(FileChange::Line(_))));
        let kept = thread.to_text();
        assert_eq!(Thread::parse(&kept), thread, "a restart keeps it");
        assert!(!thread.needs_rewrite(&kept));
        assert_eq!(thread.to_text().lines().filter(|line| *line == TRANSOM).count(), 1);
        thread.add(r#"{"type":"compaction"}"#.into());
        assert!(thread.holds_transom && Thread::parse(&thread.to_text()).holds_transom, "a fold may still tell it");
        thread.clear();
        assert!(!thread.holds_transom && thread.to_text().is_empty());
    }

    #[test]
    fn shown_by_place() {
        let mut thread = Thread::default();
        thread.add(r#"{"kept":1}"#.into());
        let (change, first) = thread.add_shown(r#"{"kept":1}"#.into(), r#"{"photo":1}"#.into());
        assert_eq!(change, FileChange::Line("{\"kept\":1}\n".into()), "the file keeps it without its photo");
        let (_, second) = thread.add_shown(r#"{"kept":1}"#.into(), r#"{"photo":2}"#.into());
        let shown = [first, second];
        assert_eq!(
            thread.to_sent(&shown),
            [r#"{"kept":1}"#, r#"{"photo":1}"#, r#"{"photo":2}"#],
            "messages of the same words go each with its own photo, an earlier one of those words with none"
        );
        thread.replace(0..1, None);
        assert_eq!(
            thread.to_sent(&shown),
            [r#"{"photo":1}"#, r#"{"photo":2}"#],
            "nor is one lost as an older item goes"
        );
        thread.add(r#"{"type":"compaction"}"#.into());
        thread.add(r#"{"type":"message"}"#.into());
        assert_eq!(
            thread.to_sent(&shown),
            [r#"{"type":"compaction"}"#, r#"{"type":"message"}"#],
            "folded away, they are sent no more"
        );
        assert_eq!((thread.clear(), thread.items.len()), (FileChange::Rewrite(String::new()), 0), "an empty file");
    }

    #[test]
    fn openai_sent_what_it_reads() {
        let own = [
            r#"{"type":"message","role":"user","content":[]}"#,
            r#"{"type":"reasoning","encrypted_content":"gAAA","summary":[]}"#,
            r#"{"type":"function_call","name":"x","call_id":"1","arguments":"{}"}"#,
        ];
        let foreign = r#"{"type":"reasoning","summary":[],"content":[{"type":"reasoning_text","text":"Hm."}]}"#;
        let mut thread = Thread::default();
        own.iter().for_each(|item| drop(thread.add((*item).into())));
        assert_eq!(thread.to_openai(vec![foreign]), [foreign], "OpenAI's own thread is not looked at item by item");
        thread.add(foreign.into());
        assert_eq!(thread.to_openai(thread.to_sent(&[])), own, "nor is a thought sent that it cannot read");
        let file = own.iter().copied().chain([foreign]).fold(String::new(), |file, item| file + item + "\n");
        assert!(Thread::parse(&file).has_foreign_thought, "known from the file on");
        thread.clear();
        assert_eq!(thread.to_openai(vec![foreign]), [foreign], "until it is gone");
    }

    fn turn(words: &str) -> Vec<String> {
        let answer =
            format!(r#"{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"{words}"}}]}}"#);
        vec![user_message(words, &[]), answer]
    }

    fn size(items: &[String]) -> usize {
        items.iter().map(|item| item.len() + 1).sum()
    }

    #[test]
    fn short_thread_left_whole() {
        let mut thread = Thread { items: [turn("a"), turn("b")].concat(), ..Thread::default() };
        let (whole, most) = (thread.clone(), size(&thread.items));
        assert_eq!((thread.trim(most), &thread), (None, &whole), "as much as may be is not too much");
        assert_eq!(Thread::default().trim(0), None);
    }

    #[test]
    fn oldest_turns_go_first() {
        let turns: Vec<Vec<String>> = ["a", "b", "c", "d"].map(turn).into();
        let mut thread = Thread { items: turns.concat(), ..Thread::default() };
        let most = size(&thread.items) - 1;
        let change = thread.trim(most);
        assert_eq!(thread.items, turns[3], "the longest run of whole turns that holds half of it at most");
        assert_eq!(change, Some(FileChange::Rewrite(thread.to_text())));
        assert!(size(&thread.items) <= most / 2);
    }

    #[test]
    fn calls_stay_with_their_outputs() {
        let calls = ["1", "2", "3"].map(|id| {
            [
                format!(r#"{{"type":"function_call","name":"x","call_id":"{id}","arguments":"{{}}"}}"#),
                function_output(id, "done"),
            ]
        });
        let called = [turn("b"), calls.concat()].concat();
        let last = turn("c");
        let whole = Thread { items: [turn("a"), called.clone(), last.clone()].concat(), ..Thread::default() };
        // Every place the cut may fall at, within the calls among them.
        for most in 0..size(&whole.items) {
            let mut thread = whole.clone();
            assert!(thread.trim(most).is_some(), "too long");
            let file = thread.to_text();
            let parsed = Thread::parse(&file);
            assert!(parsed == thread && !parsed.needs_rewrite(&file), "{most}: {file}");
            assert_eq!(thread.items, last, "{most}: whole turns alone, the newest whatever it holds");
        }
        let mut thread =
            Thread { items: [turn("a"), turn("a"), called.clone(), last.clone()].concat(), ..Thread::default() };
        thread.items.splice(0..0, turn(&"a".repeat(size(&[called.clone(), last.clone()].concat()))));
        thread.trim(size(&thread.items) - 1);
        assert_eq!(thread.items[thread.items.len() - called.len() - last.len()..], [called, last].concat());
    }

    #[test]
    fn newest_turn_stays_however_large() {
        let newest = turn(&"b".repeat(1_000));
        let mut thread = Thread { items: [turn("a"), newest.clone()].concat(), ..Thread::default() };
        assert!(thread.trim(1_000).is_some());
        assert_eq!(thread.items, newest);
        assert_eq!(thread.trim(1_000), None, "there is no older one to let go of");
    }

    #[test]
    fn folded_item_survives_the_cut() {
        let fold = format!(r#"{{"type":"compaction","encrypted_content":"{}"}}"#, "x".repeat(5_000));
        let mut thread = Thread { items: [vec![fold.clone()], turn("a"), turn("b")].concat(), ..Thread::default() };
        let most = size(&thread.items[1..]);
        assert_eq!(thread.trim(most), None, "what the service folded is not counted");
        thread.trim(most - 1);
        assert_eq!(thread.items[0], fold, "the service that wrote it reads it again");
        assert!(size(&thread.items[1..]) <= most / 2);
    }

    #[test]
    fn cut_thread_stays_cut() {
        let mut thread = Thread { items: ["a", "b", "c", "d", "e"].map(turn).concat(), ..Thread::default() };
        let most = size(&thread.items) - 1;
        assert!(thread.trim(most).is_some() && thread.trim(most).is_none());
    }

    #[test]
    fn growing_thread_stays_bounded() {
        let (most, mut thread, mut longest) = (20_000, Thread::default(), 0);
        for at in 0..1_000usize {
            thread.trim(most);
            let next = turn(&"x".repeat(at * 7_919 % 3_000));
            longest = longest.max(size(&next));
            next.into_iter().for_each(|item| {
                thread.add(item);
            });
            assert!(size(&thread.items) <= most + longest, "{at}: {}", size(&thread.items));
            assert!(is_user_message(&thread.items[0]));
        }
    }

    #[test]
    fn never_held_and_log_text() {
        let thread = Thread { items: vec!["{}".into()], ..Thread::default() };
        let state = RobotState::new([1; SEED_BYTES]);
        assert!(is_never_held(Some(&state), &Thread::default()));
        assert!(!is_never_held(Some(&state), &thread) && !is_never_held(None, &Thread::default()));
        assert_eq!(to_log_line(&thread, 2, None), "1 items of the thread, 2 facts learned, met before");
        assert_eq!(
            to_log_line(&Thread::default(), 0, Some(&state)),
            "0 items of the thread, 0 facts learned, never met"
        );
    }
}
