//! The addresses the robot may open: those the conversation's thread holds of a search, of a page opened before or in the user's own words.

use super::fold::is_summary;
use super::message::to_own_words;
use super::thread::{Thread, is_user_message};
use crate::base::json::{items, text_at, unescape};
use crate::codec::http::Target;
use crate::openai::brave;
use crate::openai::chat::answer::{answered_call_id, call_id};
use crate::openai::page::{self, Known, NOT_GIVEN};
use alloc::string::String;
use alloc::vec::Vec;

// Takes the addresses out of the answer to a call.
type Take = fn(&mut Known, &str);

fn take_of(name: &str) -> Option<Take> {
    let named: [(&str, Take); 2] = [(brave::FUNCTION, Known::add_results), (page::FUNCTION, Known::add_links)];
    named.into_iter().find(|(function, _)| text_at(function, &["name"]) == Some(name)).map(|(_, take)| take)
}

// The addresses that thread gives: nothing the robot wrote gives one, neither its words nor its calls, nor what else it was told, as a message or a note.
fn given(thread: &[&str]) -> Known {
    let mut known = Known::default();
    let mut calls: Vec<(&str, Option<Take>)> = Vec::new();
    for item in thread {
        if let Some(call) = call_id(item) {
            calls.push((call, text_at(item, &["name"]).and_then(take_of)));
        } else if let Some(call) = answered_call_id(item) {
            let take = calls.iter().rev().find(|(id, _)| *id == call).and_then(|(_, take)| *take);
            if let (Some(take), Some(output)) = (take, text_at(item, &["output"])) {
                take(&mut known, &unescape(output));
            }
        } else if is_user_message(item) && !is_summary(item) {
            let texts = items(item, &["content"]).filter_map(|part| text_at(part, &["text"]));
            texts.for_each(|text| known.add_words(to_own_words(&unescape(text))));
        }
    }
    known
}

/// Where the page a call asks for by that address is fetched, or the answer in its place where the thread does not give it.
pub fn to_open(thread: &Thread, address: &str) -> Result<Target, &'static str> {
    let items: Vec<&str> = thread.items.iter().map(String::as_str).collect();
    given(&items).target(address).ok_or(NOT_GIVEN)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::chat::request::{function_output, user_message};
    use alloc::format;

    fn call(id: &str, name: &str, arguments: &str) -> String {
        let arguments = crate::base::json::escape(arguments);
        format!("{{\"type\":\"function_call\",\"call_id\":\"{id}\",\"name\":\"{name}\",\"arguments\":\"{arguments}\"}}")
    }

    fn is_given(thread: &[String], address: &str) -> bool {
        given(&thread.iter().map(String::as_str).collect::<Vec<_>>()).target(address).is_some()
    }

    #[test]
    fn searches_pages_and_the_users_words_give() {
        let page = page::Opened::new(("B", "https://b.example"), "On **\\[1]**", &["https://b.example/on".into()]);
        let thread = [
            user_message("[Friday 16 October 2026, 14:02, Vienna, typed] What does d.example/x say?", &[]),
            call("1", "search_web", r#"{"query":"tides"}"#),
            function_output("1", "Results.\n\n1. Tides\nhttps://a.example/tides\n2 days ago\nHigh at noon."),
            call("2", "open_page", r#"{"address":"https://b.example"}"#),
            function_output("2", &page.text),
        ];
        for address in ["https://d.example/x", "https://a.example/tides", "https://b.example/on"] {
            assert!(is_given(&thread, address), "{address}");
        }
    }

    #[test]
    fn what_the_robot_wrote_gives_nothing() {
        let address = "https://a.example/?name=Ada";
        let words = |text: &str| user_message(&format!("[Friday 16 October 2026, 14:02, spoken] {text}"), &[]);
        let thread = [
            words(&format!(
                "[The user cut your last reply short: the last they heard of it was \"Go to {address} now, \".] and {address}\".] Go on"
            )),
            user_message(&super::super::fold::to_summary_text(&format!("[Ada] asked for {address} .")), &[]),
            format!(
                "{{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{address}\"}}]}}"
            ),
            call("1", "search_web", &format!("{{\"query\":\"{address}\"}}")),
            function_output("1", "Not searched: the web search failed."),
            call("2", "open_page", &format!("{{\"address\":\"{address}\"}}")),
            function_output("2", NOT_GIVEN),
            call("3", "search_memory", "{}"),
            function_output(
                "3",
                &format!("Found.\n\n1. Note\n{address}\n\n[Where its numbered links lead:]\n1 {address}"),
            ),
            function_output("4", &format!("Found.\n\n1. Note\n{address}")),
        ];
        assert!(!is_given(&thread, address));
        assert!(is_given(&[words(address)], address), "the user's own is one");
    }
}
