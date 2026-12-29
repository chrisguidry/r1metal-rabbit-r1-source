//! A turn's reply across its rounds with the model.

use super::passage::Passages;
use super::tools::{Act, ToolCall};
use super::transcript::{Entry, EntryKind, to_source_line};
use crate::base::text::{has_words, to_one_line};
use crate::domain::voice::Phase;
use crate::openai::brave::Found;
use crate::openai::chat::answer::{Answer, Call, Event};
use crate::openai::chat::turn::Round;
use crate::openai::fault::Fault;
use crate::openai::output::strip_citations;
use crate::openai::page::{MOST_PAGES, NONE_LEFT, Opened, UNREAD};
use crate::openai::provider::Provider;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const NO_SEARCH_KEY: &str = "Not searched: the device holds no key to Brave. Tell the user so.";
const SEARCH_FAILED: &str = "Not searched: the web search failed. Tell the user so, and give no guess as an answer.";

const NO_SEARCH_LEFT: &str =
    "Not searched: no search is left in this turn. Answer from what you have, and say what you could not find out.";
// The most searches the device makes in one turn: Brave gives the owner a fixed number a month.
const MOST_SEARCHES: usize = 8;
// The most rounds of a turn at DeepInfra, whose models may call without end, each round paid for with the whole thread.
const MOST_ROUNDS: usize = 24;
const ANSWER_NOW: &str =
    "No function can be called any more in this turn: answer the user now from what you have, and say what stays open.";
const NOT_CALLED: &str = "Not called.";
const WORDLESS: &str = "the model wrote no answer, nor when asked once more";

/// The entries an answer writes into the day's file, in order.
pub fn to_entries(answer: &Answer) -> Vec<(EntryKind, String)> {
    let (terms, text) = (answer.search_terms(), answer.text());
    let sources: Vec<String> =
        answer.sources().iter().map(|source| to_source_line(&source.title, &source.url)).collect();
    let mut entries = Vec::new();
    if !terms.is_empty() {
        entries.push((EntryKind::Searches, terms.join("\n")));
    }
    if !text.is_empty() {
        entries.push((EntryKind::Robot, text));
    }
    if !sources.is_empty() {
        entries.push((EntryKind::Sources, sources.join("\n")));
    }
    entries
}

/// The entries a search the device made for the model writes into the day's file: what was searched for, and the pages found.
pub fn to_search_entries(query: &str, found: &Found) -> Vec<(EntryKind, String)> {
    let sources: Vec<String> = found.sources.iter().map(|(title, url)| to_source_line(title, url)).collect();
    let sources = (!sources.is_empty()).then(|| (EntryKind::Sources, sources.join("\n")));
    core::iter::once((EntryKind::Searches, to_one_line(query))).chain(sources).collect()
}

/// The model's answer to its search: what was found, or that nothing was searched and why.
pub fn to_search_answer(result: Result<Found, Fault>) -> String {
    match result {
        Ok(found) => found.text,
        Err(Fault::NoKey(_)) => NO_SEARCH_KEY.into(),
        Err(_) => SEARCH_FAILED.into(),
    }
}

/// The entries a page the device opened for the model writes into the day's file, as a search does: the site `host` it was asked for at, and the page.
pub fn to_page_entries(host: &str, page: &Opened) -> [(EntryKind, String); 2] {
    [(EntryKind::Searches, to_one_line(host)), (EntryKind::Sources, to_source_line(&page.title, &page.address))]
}

/// The model's answer to a page it asked for: its words, or that it could not be read.
pub fn to_page_answer(opened: Option<Opened>) -> String {
    opened.map_or_else(|| UNREAD.into(), |page| page.text)
}

/// The log line of an answer the model did not finish.
pub fn to_cut_line(answer: &Answer) -> Option<String> {
    answer.cut_reason().map(|reason| format!("chat: the answer was cut short: {reason}"))
}

/// The effect of an event of the model's answer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Update {
    // The entry of the round's text so far.
    Text(Entry),
    Search,
    Nothing,
}

impl Update {
    /// The phase the screen shows from this update on; none where it changes none.
    pub const fn phase(&self) -> Option<Phase> {
        match self {
            Update::Text(_) => Some(Phase::Thinking),
            Update::Search => Some(Phase::Searching),
            Update::Nothing => None,
        }
    }
}

/// A turn's text, passages and acts so far.
pub struct Reply {
    has_voice: bool,
    text: String,
    round_text: String,
    time: String,
    passages: Passages,
    acts: Vec<Act>,
    is_first: bool,
    needs_answer: bool,
    is_folded: bool,
    searches: usize,
    pages: usize,
    rounds: usize,
    // Whose model the round asks.
    provider: Provider,
    // True in the round in which no function can be called any more.
    is_last: bool,
    // True once a round was asked for again, for an answer without words.
    is_repeated: bool,
}

impl Reply {
    /// An empty reply, read by the voice where `has_voice`.
    pub fn new(has_voice: bool) -> Reply {
        Reply {
            has_voice,
            text: String::new(),
            round_text: String::new(),
            time: String::new(),
            passages: Passages::default(),
            acts: Vec::new(),
            is_first: true,
            needs_answer: false,
            is_folded: false,
            searches: 0,
            pages: 0,
            rounds: 0,
            provider: Provider::default(),
            is_last: false,
            is_repeated: false,
        }
    }

    /// Begins a round of that provider's model at the time of day `time`.
    pub fn begin_round(&mut self, time: String, provider: Provider) {
        self.round_text.clear();
        self.time = time;
        self.rounds += 1;
        self.provider = provider;
        self.is_last = provider == Provider::DeepInfra && self.rounds >= MOST_ROUNDS;
    }

    /// The round as the provider is asked for it.
    pub const fn round(&self) -> Round {
        Round { is_first: self.is_first, is_last: self.is_last }
    }

    // True for an answer with neither words nor calls, which DeepInfra's models give now and then.
    fn is_empty(&self, answer: &Answer, calls: &[Call]) -> bool {
        self.provider == Provider::DeepInfra && calls.is_empty() && !has_words(&answer.text())
    }

    /// True where the thread keeps the answer: not an empty one, for which the same is asked again.
    pub fn is_kept(&self, answer: &Answer, calls: &[Call]) -> bool {
        !self.is_empty(answer, calls)
    }

    /// The answer to a call of the last round, which nothing is done for: the thread holds no call without one.
    pub fn refuse_call(&self) -> Option<String> {
        self.is_last.then(|| format!("{NOT_CALLED} {ANSWER_NOW}"))
    }

    /// The output of a call as the thread takes it, `left` more following in the round: the last one before the turn's last round tells the model to answer, for the instructions stay as the service has them cached.
    pub fn to_output(&self, output: String, left: usize) -> String {
        let is_next_last = self.provider == Provider::DeepInfra && self.rounds + 1 == MOST_ROUNDS;
        if is_next_last && left == 0 { format!("{output}\n\n{ANSWER_NOW}") } else { output }
    }

    pub fn take_event(&mut self, event: Event) -> Update {
        match event {
            Event::Text(delta) => {
                self.round_text.push_str(&delta);
                self.text.push_str(&delta);
                let text = strip_citations(&self.round_text);
                Update::Text(Entry { kind: EntryKind::Robot, time: self.time.clone(), text })
            }
            Event::Searching => Update::Search,
            _ => Update::Nothing,
        }
    }

    /// The voice's passages since the last call, through the reply's end where `is_last`.
    pub fn take_passages(&mut self, is_last: bool) -> Vec<String> {
        if !self.has_voice {
            return Vec::new();
        }
        let text = strip_citations(&self.text);
        core::iter::from_fn(|| self.passages.next(&text, is_last)).collect()
    }

    /// Adds an act for the end of the turn.
    pub fn add_act(&mut self, act: Act) {
        self.acts.push(act);
    }

    /// Notes an answered call: the model answers the output of one it waits for, and of one that was none of its functions.
    pub fn note_call(&mut self, call: Option<&ToolCall>) {
        self.needs_answer |= call.is_none_or(ToolCall::needs_answer);
    }

    /// Notes whether a call was refused, which the model tells the user in another round.
    pub fn note_refusal(&mut self, is_refused: bool) {
        self.needs_answer |= is_refused;
    }

    /// Counts a search the model asks the device for, whatever comes of it; the model's answer in its place once the turn has none left.
    pub fn take_search(&mut self) -> Option<&'static str> {
        self.searches += 1;
        (self.searches > MOST_SEARCHES).then_some(NO_SEARCH_LEFT)
    }

    /// Counts a page the model asks the device for, as `take_search` counts a search.
    pub fn take_page(&mut self) -> Option<&'static str> {
        self.pages += 1;
        (self.pages > MOST_PAGES).then_some(NONE_LEFT)
    }

    /// Notes a stored item, which folded the thread where `is_folded`.
    pub fn note_item(&mut self, is_folded: bool) {
        self.is_folded |= is_folded;
    }

    /// True once after a fold.
    pub const fn take_folded(&mut self) -> bool {
        core::mem::replace(&mut self.is_folded, false)
    }

    /// Takes an answer and its handled calls; true where the model is asked again, which it is once a turn for an empty answer or a last round without words.
    pub fn next_round(&mut self, answer: &Answer, calls: &[Call]) -> bool {
        let is_wordless = self.is_last && !has_words(&answer.text());
        let is_continued = if is_wordless || self.is_empty(answer, calls) {
            !core::mem::replace(&mut self.is_repeated, true)
        } else if self.is_last {
            false
        } else {
            self.needs_answer || (!calls.is_empty() && answer.text().is_empty())
        };
        (self.is_first, self.needs_answer) = (false, false);
        if is_continued {
            self.text.push('\n');
        }
        is_continued
    }

    /// How the turn ended whose last answer that was: a fault where its last round wrote no words, or where an empty answer ends a turn that has neither said nor done anything.
    pub fn to_ending(&self, answer: &Answer) -> Result<(), Fault> {
        let has_nothing = !has_words(&self.text) && self.acts.is_empty();
        let is_fruitless = has_nothing && self.is_empty(answer, &answer.calls());
        if is_fruitless || (self.is_last && !has_words(&answer.text())) {
            return Err(Fault::Temporary(WORDLESS.into()));
        }
        Ok(())
    }

    /// The acts of the ended turn.
    pub fn into_acts(self) -> Vec<Act> {
        self.acts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::chat::tools::MemoryCall;
    use crate::openai::provider::KeyKind;
    use alloc::vec;

    fn answer() -> Answer {
        Answer::default()
    }

    fn call() -> Call {
        Call { name: "x".into(), id: "1".into(), arguments: "{}".into() }
    }

    #[test]
    fn rounds_and_passages() {
        let mut reply = Reply::new(true);
        reply.begin_round("12:00".into(), Provider::OpenAi);
        let entry = |text: &str| Entry { kind: EntryKind::Robot, time: "12:00".into(), text: text.into() };
        assert_eq!(reply.take_event(Event::Text("Ja. ".into())), Update::Text(entry("Ja. ")));
        assert_eq!(reply.take_event(Event::Text("Gut".into())), Update::Text(entry("Ja. Gut")));
        assert_eq!(reply.take_event(Event::Searching), Update::Search);
        assert_eq!(reply.take_event(Event::Other), Update::Nothing);
        assert_eq!(reply.take_passages(false), ["Ja."]);
        assert!(reply.next_round(&answer(), &[call()]), "calls and no text: the model is asked again");
        reply.begin_round("12:01".into(), Provider::OpenAi);
        let Update::Text(shown) = reply.take_event(Event::Text("Mehr".into())) else { panic!() };
        assert_eq!(shown.text, "Mehr", "the entry shows its round alone");
        assert_eq!(reply.take_passages(true), ["Gut", "Mehr"], "the voice says the rounds apart");
    }

    #[test]
    fn update_phases() {
        let words = Update::Text(Entry { kind: EntryKind::Robot, time: "12:00".into(), text: "Ja.".into() });
        assert_eq!(
            [words.phase(), Update::Search.phase(), Update::Nothing.phase()],
            [Some(Phase::Thinking), Some(Phase::Searching), None],
            "the words show it thinking, a search searching, anything else as it was"
        );
    }

    #[test]
    fn call_continues_turn() {
        let mut reply = Reply::new(false);
        assert!(reply.round().is_first);
        assert!(!reply.next_round(&answer(), &[]) && !reply.round().is_first);
        reply.note_call(Some(&ToolCall::Memory(MemoryCall::Tone(Vec::new()))));
        reply.note_refusal(false);
        assert!(!reply.next_round(&answer(), &[]), "a call the model waits for no answer of");
        reply.note_refusal(true);
        reply.note_call(Some(&ToolCall::Memory(MemoryCall::Name(Some("R2\u{1F916}".into())))));
        assert!(reply.next_round(&answer(), &[]), "but where it is refused, which the user is to hear");
        reply.note_call(Some(&ToolCall::Search(String::new())));
        assert!(reply.next_round(&answer(), &[]));
        assert!(!reply.next_round(&answer(), &[]), "each round counts its own calls");
        reply.note_call(None);
        assert!(reply.next_round(&answer(), &[]), "a call of no function of its own is answered so");
        assert!(reply.take_passages(true).is_empty(), "a reply without its voice");
    }

    #[test]
    fn answer_entries() {
        let search = r#"{"type":"web_search_call","status":"completed","action":{"type":"search","query":"Wetter Wien","sources":[{"type":"url","url":"https://wetter.at/wien"}]}}"#;
        let message = r#"{"type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"Regen.","annotations":[]}]}"#;
        let answer = |output: &[&str]| Answer {
            output: output.iter().map(|item| (*item).into()).collect(),
            ..Answer::default()
        };
        assert_eq!(
            to_entries(&answer(&[search, message])),
            [
                (EntryKind::Searches, "Wetter Wien".into()),
                (EntryKind::Robot, "Regen.".into()),
                (EntryKind::Sources, to_source_line("", "https://wetter.at/wien")),
            ],
            "what was searched for, the words, then the pages they rest on"
        );
        assert_eq!(to_entries(&answer(&[message])), [(EntryKind::Robot, "Regen.".into())], "words alone");
        assert!(to_entries(&Answer::default()).is_empty(), "an answer of calls alone writes nothing");
    }

    #[test]
    fn eight_searches_a_turn() {
        let mut reply = Reply::new(false);
        let mut answers = Vec::new();
        for round in 0..3 {
            reply.begin_round(format!("10:0{round}"), Provider::DeepInfra);
            answers.extend([reply.take_search(), reply.take_search(), reply.take_search()]);
        }
        assert_eq!(answers[..8], [None; 8], "the eighth is made");
        assert_eq!(answers[8..], [Some(NO_SEARCH_LEFT)], "the ninth is not, whichever round it comes in");
        assert_eq!(Reply::new(false).take_search(), None, "the next turn starts anew");
    }

    #[test]
    fn pages_of_a_turn_bounded() {
        let mut reply = Reply::new(false);
        let answers: Vec<Option<&str>> = (0..MOST_PAGES + 2).map(|_| reply.take_page()).collect();
        assert!(answers[..MOST_PAGES].iter().all(Option::is_none), "four are opened");
        assert_eq!(answers[MOST_PAGES..], [Some(NONE_LEFT); 2]);
        assert_eq!(reply.take_search(), None, "a page is no search");
    }

    #[test]
    fn opened_page_kept_and_answered() {
        let page = Opened::new(("High\ntide", "https://a.example/x"), "Noon.", &[]);
        assert_eq!(
            to_page_entries("a.example", &page),
            [
                (EntryKind::Searches, "a.example".into()),
                (EntryKind::Sources, to_source_line("High\ntide", "https://a.example/x"))
            ]
        );
        assert_eq!(to_page_answer(Some(page.clone())), page.text);
        assert_eq!(to_page_answer(None), UNREAD);
    }

    fn answer_with(text: &str) -> Answer {
        let item = format!("{{\"type\":\"message\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}");
        Answer { output: vec![item], ..Answer::default() }
    }

    // A turn whose model calls in every round, up to its round of that number.
    fn calling(provider: Provider, rounds: usize) -> Reply {
        let mut reply = Reply::new(false);
        for _ in 1..rounds {
            reply.begin_round("10:00".into(), provider);
            assert_eq!(reply.refuse_call(), None);
            assert!(reply.next_round(&answer(), &[call()]));
        }
        reply.begin_round("10:00".into(), provider);
        reply
    }

    #[test]
    fn deepinfra_turn_has_a_last_round() {
        let mut reply = calling(Provider::DeepInfra, MOST_ROUNDS - 1);
        assert!(!reply.round().is_last);
        assert_eq!(reply.to_output("Noon.".into(), 1), "Noon.");
        assert_eq!(reply.to_output("Noon.".into(), 0), format!("Noon.\n\n{ANSWER_NOW}"), "the round's last output");
        assert!(reply.next_round(&answer(), &[call()]));
        reply.begin_round("10:00".into(), Provider::DeepInfra);
        assert_eq!(reply.round(), Round { is_first: false, is_last: true });
        assert!(reply.refuse_call().is_some_and(|told| told.ends_with(ANSWER_NOW)), "a call all the same is not made");
        reply.note_refusal(true);
        assert!(!reply.next_round(&answer_with("Tea."), &[call()]), "its words end the turn");
        assert_eq!(reply.to_ending(&answer_with("Tea.")), Ok(()));
    }

    #[test]
    fn wordless_last_round_has_one_repeat() {
        for wordless in [answer(), answer_with(" ")] {
            let mut reply = calling(Provider::DeepInfra, MOST_ROUNDS);
            assert!(!reply.is_kept(&wordless, &[]) && reply.is_kept(&wordless, &[call()]));
            assert!(reply.next_round(&wordless, &[]));
            reply.begin_round("10:01".into(), Provider::DeepInfra);
            assert!(reply.round().is_last && reply.is_kept(&answer_with("Tea."), &[]));
            assert_eq!(reply.to_output("Not called.".into(), 0), "Not called.", "which tells it by itself");
            assert!(!reply.next_round(&wordless, &[call()]));
            assert_eq!(reply.to_ending(&wordless), Err(Fault::Temporary(WORDLESS.into())));
        }
    }

    #[test]
    fn empty_answer_asked_once_more_in_any_round() {
        for empty in [answer(), answer_with(" ")] {
            let mut reply = calling(Provider::DeepInfra, 3);
            assert!(!reply.is_kept(&empty, &[]) && reply.next_round(&empty, &[]));
            reply.begin_round("10:01".into(), Provider::DeepInfra);
            assert!(!reply.round().is_last && !reply.next_round(&empty, &[]), "once a turn");
            assert_eq!(reply.to_ending(&empty), Err(Fault::Temporary(WORDLESS.into())), "the owner hears of it");
        }
    }

    #[test]
    fn empty_answer_after_words_or_an_act_is_no_failure() {
        let ended = |prepare: fn(&mut Reply)| {
            let mut reply = calling(Provider::DeepInfra, 2);
            prepare(&mut reply);
            assert!(reply.next_round(&answer(), &[]) && !reply.next_round(&answer(), &[]));
            reply.to_ending(&answer())
        };
        assert_eq!(ended(|reply| drop(reply.take_event(Event::Text("Tea.".into())))), Ok(()));
        assert_eq!(ended(|reply| reply.add_act(Act::Home)), Ok(()));
    }

    #[test]
    fn openai_turn_has_no_last_round() {
        let mut reply = calling(Provider::OpenAi, 5 * MOST_ROUNDS);
        assert_eq!(reply.round(), Round { is_first: false, is_last: false });
        assert!(
            reply.is_kept(&answer(), &[]) && !reply.next_round(&answer(), &[]),
            "nor is an empty answer asked again"
        );
        assert_eq!(reply.to_ending(&answer()), Ok(()));
        assert_eq!(calling(Provider::OpenAi, MOST_ROUNDS - 1).to_output("Noon.".into(), 0), "Noon.");
        assert!(reply.next_round(&answer(), &[call()]));
        reply.begin_round("10:00".into(), Provider::DeepInfra);
        assert!(reply.round().is_last, "switched in the midst of a long turn, DeepInfra is asked for its end");
    }

    #[test]
    fn search_of_the_device() {
        let page = |title: &str, url: &str| (title.into(), url.into());
        let sources = vec![page("Tides [now]", "https://a.example/1"), page("", "https://a.example/2")];
        let found = Found { text: "Results".into(), sources };
        assert_eq!(
            to_search_entries("high\ntide", &found),
            [
                (EntryKind::Searches, "high tide".into()),
                (EntryKind::Sources, "[Tides now](https://a.example/1)\nhttps://a.example/2".into())
            ]
        );
        let nothing = Found { text: "Nothing".into(), sources: Vec::new() };
        assert_eq!(to_search_entries("x", &nothing), [(EntryKind::Searches, "x".into())]);
        assert_eq!(to_search_answer(Ok(found)), "Results");
        assert_eq!(to_search_answer(Err(Fault::NoKey(KeyKind::Brave))), NO_SEARCH_KEY);
        assert_eq!(to_search_answer(Err(Fault::Temporary("reset".into()))), SEARCH_FAILED);
    }

    #[test]
    fn cut_line() {
        let cut = Answer { status: "incomplete".into(), reason: Some("max_output_tokens".into()), ..Answer::default() };
        assert_eq!(to_cut_line(&cut).as_deref(), Some("chat: the answer was cut short: max_output_tokens"));
    }

    #[test]
    fn fold_once_and_acts() {
        let mut reply = Reply::new(false);
        reply.note_item(true);
        reply.note_item(false);
        assert!(reply.take_folded() && !reply.take_folded());
        reply.add_act(Act::Home);
        assert_eq!(reply.into_acts(), vec![Act::Home]);
    }
}
