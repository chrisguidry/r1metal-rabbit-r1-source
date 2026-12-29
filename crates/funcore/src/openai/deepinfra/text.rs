//! A text written at DeepInfra: its requests, one for each round of looking things up on the web, whose streams are read to their end.

use super::choices::{Chosen, Slot};
use super::failure::{Chances, Failure, Next};
use super::price::Price;
use super::turn::NO_CALLS;
use crate::base::json::{escape, text_at, unescape};
use crate::base::text::has_words;
use crate::base::time::Moment;
use crate::codec::http::{OK, Target};
use crate::openai::background::{Cost, Request, Text};
use crate::openai::brave::{self, Found};
use crate::openai::chat::answer::{Answer, Call, End, Event, parse_event};
use crate::openai::chat::request::{Location, function_output, user_message};
use crate::openai::fault::Fault;
use crate::openai::models::Effort;
use crate::openai::page::{self, Known, MOST_PAGES, NONE_LEFT, NOT_GIVEN, Opened, UNREAD};
use crate::openai::tokens::Usage;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

const MOST_SEARCHES: usize = 6;
// The calls answered at most, whatever they ask for, so that they come to an end.
const MOST_CALLS: usize = MOST_SEARCHES + MOST_PAGES;
const SEARCH_NOTE: &str = "The web is searched with the function search_web, and a page is opened with open_page, each a few times at most: where your task says to search, call them, open the pages that hold what you need, then write your answer.";
const NO_SEARCH_NOTE: &str = "The web cannot be searched now: the device has no key for a web search. Where your task says to search, work from what you are given and what you know for certain, and make nothing up.";
const NO_SEARCH_LEFT: &str = "Nothing was searched: no search is left.";
const SPENT: &str = "Nothing more can be looked up. Write your answer from what you have.";
const NO_QUERY: &str = "Nothing was done: only search_web can be called, with a query, and open_page, with an address.";
const SEARCH_FAILED: &str = "The web search failed.";

/// The end of an answer's stream, once it has come.
#[derive(Default)]
pub struct Stream {
    end: Option<End>,
}

impl Stream {
    /// Takes the data of an event.
    pub fn take(&mut self, data: &str) {
        if let Event::End(end) = parse_event(data) {
            self.end = Some(end);
        }
    }

    /// What the request came to, whose `result` is the status and the body of an answer that did not stream, or why the connection failed; an answer whose end came stands.
    pub fn finish<E: ToString>(self, result: Result<(u16, Vec<u8>), E>) -> Reply {
        let failed = |failure| Reply { usage: Usage::default(), outcome: Err(failure) };
        // An answer that began and broke off is the service's own failure, whatever word it has for it.
        let broken = |reason: String| Failure::Passing(Fault::Temporary(reason));
        match (self.end, result) {
            (Some(End::Done(answer)), _) => Reply { usage: answer.usage, outcome: Ok(answer) },
            (Some(End::Fault(refusal, answer)), _) => {
                Reply { usage: answer.usage, outcome: Err(broken(refusal.to_log_line(None))) }
            }
            (Some(End::Refused(refusal, _)), _) => failed(broken(refusal.to_log_line(None))),
            (None, Ok((OK, _))) => failed(broken("the answer ended before it was whole".into())),
            (None, Ok((status, body))) => failed(Failure::from_answer(status, &body)),
            (None, Err(error)) => failed(broken(error.to_string())),
        }
    }
}

/// What a request came to, and the tokens the service counted for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Reply {
    usage: Usage,
    outcome: Result<Answer, Failure>,
}

/// What the model asks to have looked up.
#[derive(Clone, PartialEq, Eq)]
pub enum Wish {
    // The web is searched for the words, and what is found handed to `Writing::add_found`.
    Search(String),
    // The page there is opened, and handed to `Writing::add_page`.
    Open(Target),
}

// Without its words, which are the owner's.
impl core::fmt::Debug for Wish {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Wish::Search(_) => "Search",
            Wish::Open(_) => "Open",
        })
    }
}

/// A call of the model's, by its id, with what it asks for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Lookup {
    call: String,
    pub wish: Wish,
}

/// What follows an answer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Step {
    // Each is looked up and handed to the writing; then the model is asked again.
    LookUp(Vec<Lookup>),
    // The same is asked again, as the log line says.
    Again(String),
    // The model is gone: it is let go of, and the one in its place is asked.
    Withdraw,
    Done(Text),
    GiveUp(Fault),
}

/// A text on its way: the request, what the model asked for and was given since, and what it has cost.
pub struct Writing {
    request: Request,
    has_search: bool,
    items: Vec<String>,
    search_count: usize,
    page_count: usize,
    call_count: usize,
    known: Known,
    usage: Usage,
    chances: Chances,
}

fn to_place_note(place: &Location) -> String {
    let parts = [&place.city, &place.region, &place.country].map(|part| part.trim());
    let mut names: Vec<&str> = parts.into_iter().filter(|part| has_words(part)).collect();
    names.dedup();
    match (names.is_empty(), has_words(&place.zone)) {
        (true, false) => String::new(),
        (true, true) => format!(" The device's time zone is {}.", place.zone.trim()),
        (false, false) => format!(" The device is in {}, which the search is told.", names.join(", ")),
        (false, true) => format!(
            " The device is in {}, which the search is told, in the time zone {}.",
            names.join(", "),
            place.zone.trim()
        ),
    }
}

fn add(total: Usage, usage: Usage) -> Usage {
    Usage {
        input: total.input.saturating_add(usage.input),
        cache_reads: total.cache_reads.saturating_add(usage.cache_reads),
        output: total.output.saturating_add(usage.output),
        ..usage
    }
}

fn to_query(call: &Call) -> Option<String> {
    let is_search = text_at(brave::FUNCTION, &["name"]) == Some(call.name.as_str());
    let query = text_at(&call.arguments, &["query"]).filter(|_| is_search).map(unescape);
    query.filter(|query| has_words(query))
}

// How a request offers the web.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Offer {
    Nothing,
    Search,
    // Nothing is left: the functions are told of as before, so that the cache of what precedes serves the request too, and may not be called.
    Spent,
}

// The body of a request that has `chosen` answer: the instructions, the input, the items exchanged since, and the web as offered.
fn body(chosen: &Chosen, effort: Effort, texts: (&str, &str), items: &[String], offer: Offer) -> String {
    let (instructions, input) = texts;
    let reasoning = chosen
        .effort(effort)
        .map_or_else(String::new, |effort| format!(",\"reasoning\":{{\"effort\":\"{}\"}}", effort.to_word()));
    let tools = match offer {
        Offer::Nothing => String::new(),
        Offer::Search => format!(",\"tools\":[{},{}]", brave::FUNCTION, page::FUNCTION),
        Offer::Spent => format!(",\"tools\":[{},{}]{NO_CALLS}", brave::FUNCTION, page::FUNCTION),
    };
    let mut list = user_message(input, &[]);
    for item in items {
        list.push(',');
        list += item;
    }
    format!(
        "{{\"model\":\"{}\"{reasoning},\"instructions\":\"{}\",\"input\":[{list}]{tools},\"stream\":true,\"store\":false}}",
        escape(&chosen.name),
        escape(instructions)
    )
}

impl Writing {
    /// The writing `request` asks of the slot's model, the web searched where it may be and the device can: `can_search` tells that it has a key for that. The model is told the day at `now`, in seconds of local time, by which it knows old results from new ones.
    pub fn new(slot: Slot, mut request: Request, can_search: bool, now: u64) -> Writing {
        if let Some(place) = &request.search {
            let note = if can_search { SEARCH_NOTE } else { NO_SEARCH_NOTE };
            let place = place.as_ref().filter(|_| can_search).map(to_place_note).unwrap_or_default();
            let day = Moment::from_seconds(now).to_iso_date();
            request.instructions = format!("{}\n\nToday is {day}. {note}{place}", request.instructions);
        }
        let has_search = can_search && request.search.is_some();
        let (known, usage, chances) = (Known::of_input(&request.input), Usage::default(), Chances::new(slot));
        let (search_count, page_count, call_count) = (0, 0, 0);
        Writing { request, has_search, items: Vec::new(), search_count, page_count, call_count, known, usage, chances }
    }

    const fn may_look_up(&self) -> bool {
        self.has_search && self.call_count < MOST_CALLS
    }

    /// The body of the next request, to `chosen`.
    pub fn to_body(&self, chosen: &Chosen) -> String {
        let Request { thinking, instructions, input, .. } = &self.request;
        let offer = match self.may_look_up() {
            true => Offer::Search,
            false if self.has_search => Offer::Spent,
            false => Offer::Nothing,
        };
        body(chosen, thinking.effort(), (instructions, input), &self.items, offer)
    }

    /// Takes the reply of `chosen` to that request; returns what it cost and what follows.
    pub fn take(&mut self, chosen: &Chosen, reply: Reply) -> (Cost, Step) {
        let usage = match chosen.price {
            Price::Tokens(price) => reply.usage.priced(price),
            Price::Second(_) | Price::Character(_) | Price::Image(_) => reply.usage,
        };
        self.usage = add(self.usage, usage);
        match reply.outcome {
            Ok(answer) => self.take_answer(chosen, usage, &answer),
            Err(failure) => self.take_failure(chosen, usage, failure),
        }
    }

    fn take_failure(&mut self, chosen: &Chosen, usage: Usage, failure: Failure) -> (Cost, Step) {
        match self.chances.take(&chosen.name, failure) {
            Next::Again(line) => (Cost::Part(usage), Step::Again(line)),
            Next::Withdraw => (Cost::Part(usage), Step::Withdraw),
            Next::GiveUp(fault) => (Cost::Failed(usage, 0), Step::GiveUp(fault)),
        }
    }

    fn take_answer(&mut self, chosen: &Chosen, usage: Usage, answer: &Answer) -> (Cost, Step) {
        if let Some(reason) = answer.cut_reason() {
            let fault = Fault::Refused(format!("the model's work ended before it was whole: {reason}"));
            return (Cost::Failed(usage, 0), Step::GiveUp(fault));
        }
        let calls = answer.calls();
        if self.may_look_up() && !calls.is_empty() {
            self.items.extend(answer.output.iter().cloned());
            return (Cost::Part(usage), Step::LookUp(self.take_calls(&calls)));
        }
        let text = answer.text();
        if text.is_empty() {
            // It happens now and then once the searches are at their end, and the same asked again is answered.
            let fault = Fault::Temporary("nothing written in the answer".into());
            return self.take_failure(chosen, usage, Failure::Passing(fault));
        }
        let text = Text { text, usage: self.usage, writer: chosen.name.clone() };
        (Cost::Done(usage.micros()), Step::Done(text))
    }

    // Every call is answered: one that looks nothing up at once, the others by what is found.
    fn take_calls(&mut self, calls: &[Call]) -> Vec<Lookup> {
        let mut lookups = Vec::new();
        for call in calls {
            let wish = if self.may_look_up() { self.take_call(call) } else { Err(SPENT) };
            self.call_count += 1;
            match wish {
                Ok(wish) => lookups.push(Lookup { call: call.id.clone(), wish }),
                Err(answer) => self.add_answer(&call.id, answer),
            }
        }
        lookups
    }

    // What a call has looked up, or its answer where that is nothing.
    fn take_call(&mut self, call: &Call) -> Result<Wish, &'static str> {
        if let Some(query) = to_query(call) {
            self.search_count += 1;
            return if self.search_count > MOST_SEARCHES { Err(NO_SEARCH_LEFT) } else { Ok(Wish::Search(query)) };
        }
        let address = page::asked_address(&call.name, &call.arguments).ok_or(NO_QUERY)?;
        self.page_count += 1;
        if self.page_count > MOST_PAGES {
            return Err(NONE_LEFT);
        }
        self.known.target(&address).map(Wish::Open).ok_or(NOT_GIVEN)
    }

    // The answer to a call, which tells where nothing more can be looked up.
    fn add_answer(&mut self, call: &str, text: &str) {
        let output = if self.may_look_up() || text == SPENT { text.into() } else { format!("{text}\n\n{SPENT}") };
        self.items.push(function_output(call, &output));
    }

    /// Hands the model what one of its searches found; one that failed is no end of the text.
    pub fn add_found(&mut self, lookup: &Lookup, found: &Result<Found, Fault>) {
        found.iter().for_each(|found| self.known.add_found(found));
        self.add_answer(&lookup.call, found.as_ref().map_or(SEARCH_FAILED, |found| &found.text));
    }

    /// Hands the model a page it asked for, or that it could not be read.
    pub fn add_page(&mut self, lookup: &Lookup, page: Option<&Opened>) {
        page.iter().for_each(|page| self.known.add_links(&page.text));
        self.add_answer(&lookup.call, page.map_or(UNREAD, |page| &page.text));
    }
}

/// The fault of a text lost with the stay it was asked for in, which `is_stay_over` tells of: another stay may bring it.
pub fn to_lost(fault: Fault, is_stay_over: bool) -> Fault {
    match fault {
        Fault::Temporary(reason) if is_stay_over => Fault::Offline(reason),
        fault => fault,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::json::{items, value_at};
    use crate::openai::background::{request, search_request};
    use crate::openai::deepinfra::choices::Traits;
    use crate::openai::ledger::{Entry, Kind, Ledger};
    use crate::openai::models::{Model, Task, Thinking};
    use alloc::vec;

    const DROPPED: Result<(u16, Vec<u8>), &str> = Err("the connection broke");
    const STREAMED: Result<(u16, Vec<u8>), &str> = Ok((200, Vec::new()));

    // Noon of 28 December 2026.
    const NOW: u64 = 1_798_459_200;

    fn chosen() -> Chosen {
        Chosen::standard(Slot::Use(Task::Web))
    }

    fn thinking() -> Thinking {
        Thinking::new(Model::Luna, Effort::Medium)
    }

    fn place() -> Location {
        Location { country: "AT".into(), region: "Vienna".into(), city: "Vienna".into(), zone: "Europe/Vienna".into() }
    }

    fn searching(can_search: bool) -> Writing {
        Writing::new(
            Slot::Use(Task::Web),
            search_request(thinking(), "Write a page.", "tides", Some(&place())),
            can_search,
            NOW,
        )
    }

    fn reply(kind: &str, output: &str) -> Reply {
        let mut stream = Stream::default();
        stream.take("{\"type\":\"response.output_text.delta\",\"delta\":\"A\"}");
        stream.take(&format!(
            "{{\"type\":\"response.{kind}\",\"response\":{{\"id\":\"resp_1\",\"status\":\"{kind}\",\"model\":\"example/Successor\",\"output\":[{output}],\"usage\":{{\"input_tokens\":1000,\"input_tokens_details\":{{\"cached_tokens\":400}},\"output_tokens\":500}}}}}}"
        ));
        stream.finish(STREAMED)
    }

    fn written(text: &str) -> Reply {
        reply(
            "completed",
            &format!("{{\"type\":\"message\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}"),
        )
    }

    fn call(id: &str, name: &str, arguments: &str) -> String {
        format!(
            "{{\"type\":\"function_call\",\"name\":\"{name}\",\"call_id\":\"{id}\",\"arguments\":\"{}\"}}",
            escape(arguments)
        )
    }

    fn asked(id: &str) -> String {
        call(id, "search_web", "{\"query\":\"high \\\"tides\\\"\"}")
    }

    // 600 tokens in at the plain price, 400 from the cache and 500 out.
    const MICROS: u64 = 207;

    #[test]
    fn writing_body_of_deepinfra() {
        let writing =
            Writing::new(Slot::Use(Task::Web), request(thinking(), "Sum it \"up\".", "He said\nyes."), true, NOW);
        let body = writing.to_body(&chosen());
        assert!(
            body.starts_with("{\"model\":\"deepseek-ai/DeepSeek-V4.1-Flash-1214\",\"reasoning\":{\"effort\":\"medium\"},\"instructions\":\"Sum it \\\"up\\\"."),
            "{body}"
        );
        assert!(
            body.ends_with(
                ",\"input\":[{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"He said\\nyes.\"}]}],\"stream\":true,\"store\":false}"
            ),
            "{body}"
        );
        for refused in ["verbosity", "background", "web_search", "tools", "tool_choice", "previous_response_id", "ttl"]
        {
            assert!(!body.contains(&format!("\"{refused}\"")), "{refused}");
        }
        let plain = Chosen { traits: Traits::default(), ..chosen() };
        assert!(!writing.to_body(&plain).contains("reasoning\":"), "a model that does not reason is asked for none");
    }

    #[test]
    fn location_and_day_told_in_words() {
        let body = searching(true).to_body(&chosen());
        let instructions = text_at(&body, &["instructions"]).map(unescape).unwrap();
        assert!(
            instructions
                .ends_with(" The device is in Vienna, AT, which the search is told, in the time zone Europe/Vienna."),
            "{instructions}"
        );
        assert!(instructions.contains("\n\nToday is 2026-12-28. The web is searched"), "{instructions}");
        assert_eq!(items(&body, &["tools"]).collect::<Vec<_>>(), [brave::FUNCTION, page::FUNCTION]);
        let nowhere = Location { country: String::new(), region: " ".into(), city: String::new(), zone: String::new() };
        assert_eq!(to_place_note(&nowhere), "");
        let zone = Location { zone: "Europe/Vienna".into(), ..nowhere };
        assert_eq!(to_place_note(&zone), " The device's time zone is Europe/Vienna.");
    }

    #[test]
    fn missing_search_key_told() {
        let body = searching(false).to_body(&chosen());
        assert!(!body.contains("\"tools\"") && !body.contains("Vienna"));
        assert!(text_at(&body, &["instructions"]).unwrap().ends_with(NO_SEARCH_NOTE));
    }

    #[test]
    fn search_answered_in_the_next_request() {
        let mut writing = searching(true);
        let thought = "{\"type\":\"reasoning\",\"summary\":[]}";
        let output =
            [thought.into(), asked("call_1"), call("call_2", "web_search", "{\"query\":\"x\"}"), asked("call_3")];
        let (cost, step) = writing.take(&chosen(), reply("completed", &output.join(",")));
        assert!(matches!(cost, Cost::Part(_)));
        let Step::LookUp(searches) = step else { panic!("{step:?}") };
        let wish = Wish::Search("high \"tides\"".into());
        assert_eq!(searches.iter().map(|search| &search.wish).collect::<Vec<_>>(), [&wish, &wish]);
        writing.add_found(&searches[0], &Ok(Found { text: "Noon.".into(), sources: Vec::new() }));
        writing.add_found(&searches[1], &Err(Fault::Temporary("status 429".into())));
        let body = writing.to_body(&chosen());
        let sent: Vec<&str> = items(&body, &["input"]).skip(1).collect();
        assert_eq!(sent[..4], output.each_ref().map(String::as_str), "what the model said goes back as it was");
        assert_eq!(
            sent[4..],
            [
                function_output("call_2", NO_QUERY),
                function_output("call_1", "Noon."),
                function_output("call_3", SEARCH_FAILED)
            ],
            "every call has its answer"
        );
        let (_, step) = writing.take(&chosen(), written("Noon."));
        let Step::Done(text) = step else { panic!("{step:?}") };
        assert_eq!((text.text.as_str(), text.writer.as_str()), ("Noon.", "deepseek-ai/DeepSeek-V4.1-Flash-1214"));
        assert_eq!((text.usage.input, text.usage.cache_reads, text.usage.output), (2000, 800, 1000), "both answers'");
    }

    #[test]
    fn last_ask_takes_no_call() {
        let mut writing = searching(true);
        let head = |body: &str| ["instructions", "tools"].map(|name| value_at(body, &[name]).map(String::from));
        let first = writing.to_body(&chosen());
        for round in 0..MOST_CALLS {
            assert!(!writing.to_body(&chosen()).contains("tool_choice"), "round {round}");
            let (_, step) = writing.take(&chosen(), reply("completed", &asked("call_1")));
            assert!(matches!(step, Step::LookUp(searches) if searches.len() == usize::from(round < MOST_SEARCHES)));
        }
        let last = writing.to_body(&chosen());
        assert!(last.contains(",\"tool_choice\":\"none\""), "{last}");
        assert_eq!(head(&last), head(&first), "the function is still told of, which is cached");
        assert!(matches!(writing.take(&chosen(), written("What I have.")).1, Step::Done(_)));
    }

    #[test]
    fn searches_end() {
        let mut writing = searching(true);
        let many: Vec<String> = (0..MOST_CALLS + 1).map(|at| asked(&format!("call_{at}"))).collect();
        let (_, step) = writing.take(&chosen(), reply("completed", &many.join(",")));
        assert!(matches!(step, Step::LookUp(searches) if searches.len() == MOST_SEARCHES));
        assert_eq!(
            writing.items[many.len()..],
            [
                function_output("call_6", NO_SEARCH_LEFT),
                function_output("call_7", NO_SEARCH_LEFT),
                function_output("call_8", NO_SEARCH_LEFT),
                function_output("call_9", &format!("{NO_SEARCH_LEFT}\n\n{SPENT}")),
                function_output("call_10", SPENT)
            ]
        );
        let last = Lookup { call: "call_5".into(), wish: Wish::Search("tides".into()) };
        writing.add_found(&last, &Err(Fault::Limit));
        let told = format!("{SEARCH_FAILED}\n\n{SPENT}");
        assert_eq!(
            writing.items.last(),
            Some(&function_output("call_5", &told)),
            "the end is told with the last result"
        );
        let mut ask = || writing.take(&chosen(), reply("completed", &asked("call_9")));
        assert!(matches!(ask(), (Cost::Part(_), Step::Again(_))), "a call is no text, which is asked for once more");
        assert!(matches!(ask(), (Cost::Failed(..), Step::GiveUp(Fault::Temporary(_)))));
        let mut astray = searching(true);
        for _ in 0..MOST_CALLS {
            astray.take(&chosen(), reply("completed", &call("call_1", "web_search", "{}")));
        }
        assert!(!astray.may_look_up(), "calls that look nothing up come to an end too");
    }

    fn opening(address: &str) -> String {
        call("call_2", "open_page", &format!("{{\"address\":\"{address}\"}}"))
    }

    fn found(address: &str) -> Result<Found, Fault> {
        Ok(Found { text: "Noon.".into(), sources: vec![("Tides".into(), address.into())] })
    }

    #[test]
    fn only_given_pages_opened() {
        let mut writing = searching(true);
        let address = "https://a.example/tides";
        let (_, step) = writing.take(&chosen(), reply("completed", &opening(address)));
        assert_eq!(step, Step::LookUp(Vec::new()), "nobody gave it yet");
        assert_eq!(writing.items.last(), Some(&function_output("call_2", NOT_GIVEN)));
        let search = Lookup { call: "call_1".into(), wish: Wish::Search("tides".into()) };
        writing.add_found(&search, &found(address));
        let (_, step) = writing.take(&chosen(), reply("completed", &opening(&format!("{address}?place=Vienna"))));
        assert_eq!(step, Step::LookUp(Vec::new()), "an address of the model's own making");
        let (_, step) = writing.take(&chosen(), reply("completed", &opening(address)));
        let Step::LookUp(pages) = step else { panic!("{step:?}") };
        assert_eq!(pages[0].wish, Wish::Open(Target::parse(address).unwrap()));
        let page = Opened::new(("Tides", address), "Low **\\[1]**", &["https://b.example/low".into()]);
        writing.add_page(&pages[0], Some(&page));
        assert_eq!(writing.items.last(), Some(&function_output("call_2", &page.text)));
        let (_, step) = writing.take(&chosen(), reply("completed", &opening("https://b.example/low")));
        assert!(matches!(&step, Step::LookUp(pages) if pages.len() == 1), "a link of the page: {step:?}");
    }

    #[test]
    fn pages_end() {
        let (mut writing, address) = (searching(true), "https://a.example/tides");
        writing.known.add_words(address);
        let many = vec![opening(address); MOST_PAGES + 1];
        let (_, step) = writing.take(&chosen(), reply("completed", &many.join(",")));
        let Step::LookUp(pages) = step else { panic!("{step:?}") };
        assert_eq!(pages.len(), MOST_PAGES);
        assert_eq!(writing.items.last(), Some(&function_output("call_2", NONE_LEFT)));
        writing.add_page(&pages[0], None);
        assert_eq!(writing.items.last(), Some(&function_output("call_2", UNREAD)));
        assert!(writing.may_look_up(), "a search is still to be had");
    }

    #[test]
    fn replies_that_break() {
        let end = |result| Stream::default().finish(result).outcome;
        assert!(matches!(end(DROPPED), Err(Failure::Passing(_))));
        assert!(matches!(end(STREAMED), Err(Failure::Passing(_))), "a stream without its end");
        assert!(matches!(end(Ok((404, br#"{"error":{"code":"model_not_found"}}"#.to_vec()))), Err(Failure::Gone(_))));
        assert!(matches!(end(Ok((400, br#"{"error":{"code":"x"}}"#.to_vec()))), Err(Failure::Lasting(_))));
        let mut stream = Stream::default();
        stream.take("{\"type\":\"error\",\"code\":\"server_error\",\"message\":\"No.\"}");
        assert!(matches!(stream.finish(STREAMED).outcome, Err(Failure::Passing(Fault::Temporary(_)))));
        let mut whole = Stream::default();
        whole.take("{\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}");
        assert!(whole.finish(DROPPED).outcome.is_ok(), "an answer whose end came stands");
    }

    #[test]
    fn every_answer_booked_and_one_counted() {
        let (mut writing, mut ledger) = (searching(true), Ledger::default());
        let replies = [
            reply("failed", ""),
            Stream::default().finish(STREAMED),
            reply("completed", &asked("call_1")),
            written("Noon."),
        ];
        let mut steps = Vec::new();
        for reply in [replies[0].clone(), replies[2].clone(), replies[3].clone()] {
            let (cost, step) = writing.take(&chosen(), reply);
            assert!(cost.book(&mut ledger, 2026, 12, Entry::one(Kind::Web)));
            steps.push(step);
        }
        assert!(matches!(&steps[..], [Step::Again(_), Step::LookUp(_), Step::Done(_)]), "{steps:?}");
        let paid = ledger.months[0].paid[Kind::Web as usize];
        assert_eq!((paid.count, paid.micros), (1, 3 * MICROS), "one page, at the price of the model asked for");
        let (cost, step) = searching(true).take(&chosen(), replies[1].clone());
        assert!(matches!(step, Step::Again(_)) && !cost.book(&mut ledger, 2026, 12, Entry::one(Kind::Web)));
        let (cost, step) = searching(true).take(&chosen(), reply("incomplete", ""));
        assert_eq!(cost, Cost::Failed(Usage { model: Model::Luna, ..text_usage() }, 0));
        assert!(matches!(step, Step::GiveUp(Fault::Refused(_))));
    }

    fn text_usage() -> Usage {
        let Price::Tokens(price) = chosen().price else { panic!("a language model is paid by its tokens") };
        Usage { input: 1000, cache_reads: 400, output: 500, listed: Some(price), ..Usage::default() }
    }

    #[test]
    fn second_break_fails() {
        let mut writing = searching(true);
        assert!(matches!(writing.take(&chosen(), Stream::default().finish(DROPPED)).1, Step::Again(_)));
        writing.take(&chosen(), reply("completed", &asked("call_1")));
        assert!(
            matches!(writing.take(&chosen(), Stream::default().finish(DROPPED)).1, Step::GiveUp(Fault::Temporary(reason)) if reason == "the connection broke"),
            "once for a text, however many requests it takes"
        );
    }

    #[test]
    fn stay_over_loses_the_text() {
        let broken = || Fault::Temporary("broken".into());
        assert_eq!(to_lost(broken(), true), Fault::Offline("broken".into()));
        assert_eq!(to_lost(broken(), false), broken());
        assert_eq!(to_lost(Fault::Limit, true), Fault::Limit);
        assert_eq!(vec![to_lost(Fault::Refused("no".into()), true)], [Fault::Refused("no".into())]);
    }
}
