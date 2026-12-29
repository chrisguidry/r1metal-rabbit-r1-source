//! The conversation's turns at DeepInfra.

use super::choices::{Chosen, Slot};
use super::failure::has_stand_in;
use super::is_model_gone;
use super::price::Price;
use crate::base::json::{escape, is_object, items, members, text_at, unescape};
use crate::codec::http::OK;
use crate::openai::account::State;
use crate::openai::chat::answer::{Answer, End, call_id, is_compaction, is_thought_encrypted};
use crate::openai::chat::request::message;
use crate::openai::fault::Fault;
use crate::openai::models::{Task, Thinking};
use crate::openai::output::SEARCH_CALL;
use crate::openai::provider::{Job, Provider, provider_of};
use crate::openai::refusal::{Refusal, parse_refusal_bytes};
use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// What the conversation's model is chosen for.
pub const SLOT: Slot = Slot::Use(Task::Chat);
const BODY_SLACK: usize = 512;
const PHOTO: &str = "input_image";
const ARGUMENTS: &str = "arguments";
// What a request says that tells of tools the model may call no more.
pub(super) const NO_CALLS: &str = ",\"tool_choice\":\"none\"";
// What a model that sees none is told in a photo's place.
const UNSEEN_PHOTO: &str = "[The language model you run on sees no photos, so you do not see this one: tell the user so, and that the settings have models that do.]";
// The most tokens of a thread sent, however many the model holds: what the thread costs grows with it every turn.
const THREAD_TOKENS: usize = 200_000;
const BYTES_PER_TOKEN: usize = 3;
// The bytes of the instructions and the tools, which go with every thread.
const HEAD_BYTES: usize = 60_000;
const BROKEN_OFF: &str = "the answer broke off before its end";
const NO_WORDS: &str = "a refusal without words of the service's";

// The most bytes of a thread sent to a model that holds `context` tokens: half of them is left to a turn's own rounds.
const fn thread_bytes(context: u32) -> usize {
    let half = context as usize / 2;
    let tokens = if half < THREAD_TOKENS { half } else { THREAD_TOKENS };
    (tokens * BYTES_PER_TOKEN).saturating_sub(HEAD_BYTES)
}

impl State {
    /// The most bytes of the thread the conversation's provider is sent; none where that provider folds the thread itself.
    pub fn thread_bytes(&self) -> Option<usize> {
        match provider_of(self.terms.provider, Job::Chat) {
            Provider::OpenAi => None,
            Provider::DeepInfra => Some(thread_bytes(self.choices.chosen(SLOT).context)),
        }
    }
}

// The item without its photos, each of which the model is told of in words.
fn without_photos(item: &str) -> String {
    let note = format!("{{\"type\":\"input_text\",\"text\":\"{}\"}}", escape(UNSEEN_PHOTO));
    let is_photo = |part: &str| text_at(part, &["type"]) == Some(PHOTO);
    let parts: Vec<&str> =
        items(item, &["content"]).map(|part| if is_photo(part) { note.as_str() } else { part }).collect();
    format!("{{\"type\":\"message\",\"role\":\"user\",\"content\":[{}]}}", parts.join(","))
}

// An item of the thread as a model of DeepInfra's reads it; none for what OpenAI alone reads: its folds, its searches and its encrypted thoughts.
fn to_deepinfra(item: &str, sees_photos: bool) -> Option<Cow<'_, str>> {
    let is_search = text_at(item, &["type"]) == Some(SEARCH_CALL);
    if is_compaction(item) || is_search || is_thought_encrypted(item) == Some(true) {
        return None;
    }
    let has_photo = || items(item, &["content"]).any(|part| text_at(part, &["type"]) == Some(PHOTO));
    Some(if !sees_photos && has_photo() { Cow::Owned(without_photos(item)) } else { Cow::Borrowed(item) })
}

/// The body that puts a turn to the model `chosen`, at the effort the use is set to: the thread whole behind the instructions, for the service keeps none of it. In the last round the tools are told of as ever, so that the cache of what precedes serves it too, and none may be called; a model told of none writes its calls into its words.
pub fn body(
    chosen: &Chosen,
    thinking: Thinking,
    (instructions, items, tools): (&str, &[&str], &str),
    is_last: bool,
) -> String {
    let developer = message("developer", instructions, &[]);
    let sent = items.iter().filter_map(|item| to_deepinfra(item, chosen.traits.sees_photos));
    let items: Vec<Cow<'_, str>> = core::iter::once(Cow::Borrowed(developer.as_str())).chain(sent).collect();
    let size = tools.len() + items.iter().map(|item| item.len() + 1).sum::<usize>();
    let mut body = String::with_capacity(size + BODY_SLACK);
    let _ = write!(body, "{{\"model\":\"{}\"", escape(&chosen.name));
    if let Some(effort) = chosen.effort(thinking.effort()) {
        let _ = write!(body, ",\"reasoning\":{{\"effort\":\"{}\"}}", effort.to_word());
    }
    body.push_str(",\"input\":[");
    body.push_str(&items.join(","));
    let choice = if is_last { NO_CALLS } else { "" };
    let _ = write!(body, "],\"tools\":{tools}{choice},\"stream\":true,\"store\":false}}");
    body
}

/// What asking a model for a turn came to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    // Complete or cut short.
    Answered(Answer),
    // With what the service counted for it, which is paid for.
    Failed(Fault, Answer),
    // The service has the model no more: the default is asked in its place.
    ModelGone,
}

// The id of a call whose arguments are not one whole JSON object, as an answer cut off inside it leaves them.
fn malformed_call(item: &str) -> Option<&str> {
    let is_whole = text_at(item, &[ARGUMENTS]).is_some_and(|arguments| is_object(&unescape(arguments)));
    call_id(item).filter(|_| !is_whole)
}

// An item as the thread keeps it, for OpenAI too may be sent it: without the id the service gave it, which OpenAI never issued, and with empty arguments in the place of malformed ones. The id that pairs a call with its output is another.
fn to_kept(item: &str) -> String {
    let empty = malformed_call(item).map(|_| format!("\"{ARGUMENTS}\":\"{{}}\""));
    let is_kept = |name: &str| name != "id" && !(name == ARGUMENTS && empty.is_some());
    let own = members(item, &[]).filter(|(name, _)| is_kept(name)).map(|(name, value)| format!("\"{name}\":{value}"));
    let kept: Vec<String> = own.chain(empty.clone()).collect();
    format!("{{{}}}", kept.join(","))
}

// The answer as the thread and the ledger take it.
fn taken(answer: Answer, chosen: &Chosen) -> Answer {
    let usage = match chosen.price {
        Price::Tokens(price) => answer.usage.priced(price),
        Price::Second(_) | Price::Character(_) | Price::Image(_) => answer.usage,
    };
    let malformed = answer.output.iter().filter_map(|item| malformed_call(item)).map(String::from).collect();
    Answer { output: answer.output.iter().map(|item| to_kept(item)).collect(), malformed, usage, ..answer }
}

/// What asking `chosen` came to: by the end its stream told, whatever became of the connection after it, else by the answer's status and the body of a refusal.
pub fn to_outcome(chosen: &Chosen, end: Option<End>, answered: Result<(u16, Vec<u8>), Fault>) -> Outcome {
    let failed = |fault| Outcome::Failed(fault, Answer::default());
    match (end, answered) {
        (Some(End::Done(answer)), _) => Outcome::Answered(taken(answer, chosen)),
        (Some(End::Fault(refusal, answer)), _) => {
            Outcome::Failed(Fault::from_refusal(None, &refusal), taken(*answer, chosen))
        }
        (Some(End::Refused(refusal, status)), _) => failed(Fault::from_refusal(status, &refusal)),
        (None, Err(fault)) => failed(fault),
        (None, Ok((OK, _))) => failed(Fault::Temporary(BROKEN_OFF.into())),
        (None, Ok((status, body))) => {
            let refusal = parse_refusal_bytes(&body);
            let refusal = refusal.unwrap_or_else(|| Refusal { code: String::new(), message: NO_WORDS.into() });
            // The default has nothing to stand in for it.
            if is_model_gone(status, &refusal) && has_stand_in(SLOT, &chosen.name) {
                return Outcome::ModelGone;
            }
            failed(Fault::from_refusal(Some(status), &refusal))
        }
    }
}

/// The log line of a turn of `items` items that `chosen` answered in `ms`.
pub fn to_turn_line(answer: &Answer, chosen: &Chosen, items: usize, ms: u128) -> String {
    let status = answer.cut_reason().map_or_else(|| answer.status.clone(), |reason| format!("cut short for {reason}"));
    format!(
        "deepinfra: a turn of the conversation answered by {}, {items} items sent in {ms} ms, {status}, {}",
        chosen.name,
        answer.usage.to_log_line()
    )
}

/// The log line of a turn `chosen` failed.
pub fn to_failed_line(answer: &Answer, chosen: &Chosen) -> String {
    format!("deepinfra: a turn of the conversation failed at {}, {}", chosen.name, answer.usage.to_log_line())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::chat::answer::{Event, parse_event};
    use crate::openai::chat::request::{function_output, user_message};
    use crate::openai::deepinfra::choices::Traits;
    use crate::openai::deepinfra::price::TokenPrice;
    use crate::openai::ledger::{Kind, Ledger, Paid};
    use crate::openai::provider::Provider;

    const TOOLS: &str = "[{\"type\":\"function\",\"name\":\"save_memory\"}]";
    const FOLD: &str = r#"{"type":"compaction","encrypted_content":"gAAA"}"#;
    const SEARCHED: &str = r#"{"type":"web_search_call","action":{"type":"search","query":"x"}}"#;
    const ENCRYPTED: &str = r#"{"type":"reasoning","encrypted_content":"gAAA","summary":[]}"#;
    const THOUGHT: &str = r#"{"type":"reasoning","summary":[],"content":[{"type":"reasoning_text","text":"Hm."}]}"#;
    const CALL: &str = r#"{"type":"function_call","name":"save_memory","call_id":"call_1","arguments":"{}"}"#;

    fn blind() -> Chosen {
        Chosen { name: "example/Blind-1".into(), traits: Traits::default(), ..Chosen::standard(SLOT) }
    }

    #[test]
    fn body_without_what_deepinfra_refuses() {
        let (message, output) = (user_message("Hallo", &[]), function_output("call_1", "Kept."));
        let body = body(
            &Chosen::standard(SLOT),
            Thinking::STANDARD,
            ("Be \"dry\".", &[&message, CALL, &output], TOOLS),
            false,
        );
        assert_eq!(
            body,
            format!(
                "{{\"model\":\"deepseek-ai/DeepSeek-V4.1-Flash-1214\",\"reasoning\":{{\"effort\":\"high\"}},\"input\":[{{\"type\":\"message\",\"role\":\"developer\",\"content\":[{{\"type\":\"input_text\",\"text\":\"Be \\\"dry\\\".\"}}]}},{message},{CALL},{output}],\"tools\":{TOOLS},\"stream\":true,\"store\":false}}"
            ),
            "no verbosity, no background, no answer before, no folding, no cache's time and no search of the service's"
        );
        assert!(
            !super::body(&blind(), Thinking::STANDARD, ("x", &[], TOOLS), false).contains("reasoning"),
            "a model that does not reason is asked for no effort"
        );
    }

    #[test]
    fn items_each_provider_reads() {
        let message = user_message("Hallo", &[]);
        let sent = [FOLD, &message, ENCRYPTED, SEARCHED, THOUGHT, CALL].map(|item| to_deepinfra(item, true));
        assert_eq!(
            sent.map(|item| item.map(Cow::into_owned)),
            [None, Some(message), None, None, Some(THOUGHT.into()), Some(CALL.into())],
            "what is encrypted for OpenAI and what it searched stay behind"
        );
    }

    #[test]
    fn photo_for_a_blind_model() {
        let shown = user_message("Was ist das?", &[b"foo"]);
        assert_eq!(to_deepinfra(&shown, true), Some(Cow::Borrowed(shown.as_str())));
        let told = to_deepinfra(&shown, false).unwrap();
        let parts: Vec<&str> = items(&told, &["content"]).filter_map(|part| text_at(part, &["text"])).collect();
        assert_eq!(parts, ["Was ist das?", UNSEEN_PHOTO], "the words stay, and the photo is told of");
        assert!(!told.contains("base64") && text_at(&told, &["role"]) == Some("user"), "{told}");
        let words = user_message("Hallo", &[]);
        assert_eq!(to_deepinfra(&words, false), Some(Cow::Borrowed(words.as_str())));
    }

    #[test]
    fn room_by_context() {
        assert_eq!([1_048_576, 128_000, 0].map(thread_bytes), [540_000, 132_000, 0]);
        let mut state = State::default();
        assert_eq!(state.thread_bytes(), None, "OpenAI folds the thread itself");
        state.terms.provider = Provider::DeepInfra;
        assert_eq!(state.thread_bytes(), Some(540_000));
        state.choices.choose(SLOT, Chosen { context: 128_000, ..blind() });
        assert_eq!(state.thread_bytes(), Some(132_000));
    }

    fn end(event: &str) -> Option<End> {
        match parse_event(event) {
            Event::End(end) => Some(end),
            _ => None,
        }
    }

    #[test]
    fn answer_at_the_price_asked_for() {
        let done = "{\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"model\":\"example/Successor-2\",\"output\":[],\"usage\":{\"input_tokens\":1000000,\"input_tokens_details\":{\"cached_tokens\":500000},\"output_tokens\":100000}}}";
        let chosen = Chosen::standard(SLOT);
        let reset = Err(Fault::Temporary("reset".into()));
        let Outcome::Answered(answer) = to_outcome(&chosen, end(done), reset) else {
            panic!("an answer that came to its end stands, whatever became of the connection");
        };
        let mut ledger = Ledger::default();
        answer.add_to_ledger(&mut ledger, 2026, 12, true);
        assert_eq!(ledger.months[0].paid[Kind::Chat as usize], Paid { count: 1, micros: 49_000 + 1_470 + 29_400 });
        assert!(
            to_turn_line(&answer, &chosen, 3, 900).starts_with(
                "deepinfra: a turn of the conversation answered by deepseek-ai/DeepSeek-V4.1-Flash-1214, 3 items sent in 900 ms, completed, 1000000 tokens in"
            )
        );
        let failed = done.replace("response.completed", "response.failed").replace("\"completed\"", "\"failed\"");
        let Outcome::Failed(Fault::Refused(_), answer) = to_outcome(&chosen, end(&failed), Ok((200, Vec::new())))
        else {
            panic!("an answer that failed");
        };
        assert!(answer.add_failed_to_ledger(&mut ledger, 2026, 12, true), "what it counted is paid for");
        assert!(to_failed_line(&answer, &chosen).contains("failed at deepseek-ai/DeepSeek-V4.1-Flash-1214, 1000000"));
    }

    #[test]
    fn items_kept_without_the_services_id() {
        for (item, kept) in [
            (
                r#"{"id": "fc_1", "type": "function_call", "call_id": "call_1", "arguments": "{\"id\":\"x\"}"}"#,
                r#"{"type":"function_call","call_id":"call_1","arguments":"{\"id\":\"x\"}"}"#,
            ),
            (
                r#"{"type":"message","content":[{"id":"x","text":"The \"id\": 7, }"}],"id":"msg_1"}"#,
                r#"{"type":"message","content":[{"id":"x","text":"The \"id\": 7, }"}]}"#,
            ),
            (THOUGHT, THOUGHT),
            (CALL, CALL),
        ] {
            assert_eq!(to_kept(item), kept);
        }
    }

    #[test]
    fn malformed_arguments_kept_empty() {
        let call = |id: &str, arguments: &str| {
            format!(
                "{{\"type\":\"function_call\",\"name\":\"search_memory\",\"call_id\":\"{id}\",\"arguments\":{arguments}}}"
            )
        };
        let output = [
            call("whole", r#""{\"query\": \"tea\"}""#),
            call("cut", r#""{\"query\": \"te""#),
            call("trailed", r#""{\"query\": \"tea\"}}""#),
            call("none", r#""""#),
            call("bare", r#"{"query":"tea"}"#),
            r#"{"type":"function_call","name":"search_memory","call_id":"lacking"}"#.into(),
        ];
        let answer = taken(Answer { output: output.clone().into(), ..Answer::default() }, &Chosen::standard(SLOT));
        assert_eq!(answer.output[0], output[0], "whole ones stay as they are");
        for item in &answer.output[1..] {
            assert_eq!(text_at(item, &[ARGUMENTS]), Some("{}"), "{item}");
        }
        let calls: Vec<(String, String)> = answer.calls().into_iter().map(|call| (call.id, call.arguments)).collect();
        let told = |id: &str, arguments: &str| (id.into(), arguments.into());
        assert_eq!(
            calls,
            [
                told("whole", "{\"query\": \"tea\"}"),
                told("cut", ""),
                told("trailed", ""),
                told("none", ""),
                told("bare", ""),
                told("lacking", "")
            ],
            "every call is answered, and none that was malformed passes for one with empty arguments"
        );
    }

    #[test]
    fn last_round_told_of_tools_it_may_not_call() {
        let [round, last] = [false, true].map(|is_last| body(&blind(), Thinking::STANDARD, ("x", &[], TOOLS), is_last));
        assert_eq!(last, round.replace(",\"stream\"", ",\"tool_choice\":\"none\",\"stream\""));
    }

    #[test]
    fn answers_that_never_came() {
        let chosen = blind();
        let fault_of = |answered| match to_outcome(&chosen, None, answered) {
            Outcome::Failed(fault, answer) if answer == Answer::default() => fault,
            outcome => panic!("{outcome:?}"),
        };
        assert_eq!(fault_of(Ok((200, Vec::new()))), Fault::Temporary(BROKEN_OFF.into()));
        assert_eq!(fault_of(Err(Fault::Limit)), Fault::Limit);
        let inference = br#"{"detail":"inference error"}"#.to_vec();
        assert!(matches!(fault_of(Ok((500, inference))), Fault::Temporary(_)));
        assert!(matches!(fault_of(Ok((502, b"<html>".to_vec()))), Fault::Temporary(_)));
        assert!(matches!(fault_of(Ok((400, b"{\"detail\":\"No.\"}".to_vec()))), Fault::Refused(_)));
        assert!(matches!(
            to_outcome(&chosen, end("{\"type\":\"error\",\"message\":\"x\"}"), Ok((200, Vec::new()))),
            Outcome::Failed(Fault::Refused(_), _)
        ));
    }

    #[test]
    fn gone_model_gives_way_to_the_default() {
        let gone = || Ok((404, br#"{"error":{"code":"model_not_found","message":"x"}}"#.to_vec()));
        assert_eq!(to_outcome(&blind(), None, gone()), Outcome::ModelGone);
        assert!(
            matches!(to_outcome(&Chosen::standard(SLOT), None, gone()), Outcome::Failed(Fault::Refused(_), _)),
            "the default itself gone fails the turn: there is no other to ask"
        );
        let price = Price::Tokens(TokenPrice { input: 1, cached: 1, output: 1 });
        let listed = Chosen { price, ..Chosen::standard(SLOT) };
        assert!(
            matches!(to_outcome(&listed, None, gone()), Outcome::Failed(Fault::Refused(_), _)),
            "nor where the list has another price for it"
        );
    }
}
