use super::super::{Account, brave, page};
use crate::clock;
use crate::log;
use crate::sys;
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::Target;
use r1_funcore::openai::background::{Request, Text, check_awaited};
use r1_funcore::openai::brave::Found;
use r1_funcore::openai::deepinfra::ADDRESS_RESPONSES;
use r1_funcore::openai::deepinfra::choices::Slot;
use r1_funcore::openai::deepinfra::text::{Step, Stream, Wish, Writing};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::ledger::Entry;
use r1_funcore::openai::models::Task;
use r1_funcore::openai::page::Opened;
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::parse_target;

/// Has a text written by the owner's model for that use, over the stay `keep` gives for each request, and books what each answer counted; the web is searched at Brave, from where the request says, and pages are opened, where it may and a key for that is stored.
pub fn write(
    account: &Account,
    (task, entry): (Task, Entry),
    request: Request,
    keep: impl FnMut() -> Result<NetworkDown, Fault>,
) -> Result<Text, Fault> {
    let search = searching(account, &request);
    let open = |down: &NetworkDown, target: Target| page::open(target, down);
    write_at(account, &parse_target(ADDRESS_RESPONSES)?, (task, entry), request, keep, (search, open))
}

// The search of the web for that request, from where it says.
fn searching<'a>(
    account: &'a Account,
    request: &Request,
) -> impl Fn(&NetworkDown, &str) -> Result<Found, Fault> + use<'a> {
    let place = request.location().cloned();
    move |down, query| brave::search(account, down, (query, place.as_ref()))
}

fn write_at(
    account: &Account,
    target: &Target,
    (task, entry): (Task, Entry),
    request: Request,
    mut keep: impl FnMut() -> Result<NetworkDown, Fault>,
    (search, open): (
        impl Fn(&NetworkDown, &str) -> Result<Found, Fault>,
        impl Fn(&NetworkDown, Target) -> Option<Opened>,
    ),
) -> Result<Text, Fault> {
    let start_ns = sys::boottime_ns();
    let mut writing =
        Writing::new(Slot::Use(task), request, account.check_key_of(KeyKind::Brave).is_ok(), clock::local());
    loop {
        // The limit is asked of the ledger anew, which the answer before was booked in.
        let (key, chosen) = (account.paying_to(KeyKind::DeepInfra)?, account.chosen(Slot::Use(task)));
        check_awaited(start_ns, sys::boottime_ns())?;
        let (down, mut stream) = (keep()?, Stream::default());
        let result = key.ask_events(target, writing.to_body(&chosen).as_bytes(), &down, |data| stream.take(data));
        let (cost, step) = writing.take(&chosen, stream.finish(result));
        account.add(|ledger, year, month| cost.book(ledger, year, month, entry));
        match step {
            Step::LookUp(lookups) => {
                for asked in lookups {
                    match &asked.wish {
                        Wish::Search(query) => {
                            let found = search(&down, query)
                                .inspect_err(|fault| log!("deepinfra: a search of the model's found nothing: {fault}"));
                            writing.add_found(&asked, &found);
                        }
                        Wish::Open(target) => writing.add_page(&asked, open(&down, target.clone()).as_ref()),
                    }
                }
            }
            Step::Again(line) => log!("{line}"),
            Step::Withdraw => account.withdraw(Slot::Use(task), &chosen.name),
            Step::Done(text) => return Ok(text),
            Step::GiveUp(fault) => return Err(fault),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::failure::tests::{account, choose, ledger, no_model};
    use super::*;
    use crate::net::served::{Request as Served, serve_answers};
    use crate::wifi::radio::tests::up;
    use r1_funcore::base::json::{text_at, unescape};
    use r1_funcore::domain::web;
    use r1_funcore::openai::account::Terms;
    use r1_funcore::openai::ledger::Kind;
    use r1_funcore::openai::provider::Provider;
    use std::cell::RefCell;
    use std::sync::mpsc::Receiver;

    const SEARCH: &str =
        r#"{"type":"function_call","name":"search_web","call_id":"call_1","arguments":"{\"query\":\"tides\"}"}"#;
    const PAGE: &str = r##"{"type":"message","content":[{"type":"output_text","text":"# Tides"}]}"##;
    const ENTRY: Entry = Entry::one(Kind::Web);
    const SLOT: Slot = Slot::Use(Task::Web);

    fn model_asked((_, _, body): &Served) -> String {
        text_at(std::str::from_utf8(body).unwrap(), &["model"]).map(unescape).unwrap()
    }

    fn stream(output: &str, tokens: u64) -> Vec<u8> {
        let event = format!(
            "{{\"type\":\"response.completed\",\"response\":{{\"status\":\"completed\",\"output\":[{output}],\"usage\":{{\"input_tokens\":0,\"output_tokens\":{tokens}}}}}}}"
        );
        streamed(&format!("data: {event}\n\n"))
    }

    fn streamed(events: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{events}").into_bytes()
    }

    fn broken() -> Vec<u8> {
        streamed("data: {\"type\":\"response.output_text.delta\",\"delta\":\"# Ti\"}\n\n")
    }

    // Has a page written of those answers; the searches made are told.
    fn write_page(
        account: &Account,
        answers: Vec<Vec<u8>>,
    ) -> (Result<String, Fault>, Vec<String>, Receiver<Vec<Served>>) {
        // Not the services' own path, where a body goes packed.
        let (target, requests) = serve_answers("/v1/written", answers);
        let searches = RefCell::new(Vec::new());
        let search = |_: &NetworkDown, query: &str| {
            searches.borrow_mut().push(query.to_string());
            Ok(Found { text: "Noon.".into(), sources: vec![("Tides".into(), "https://a.example/tides".into())] })
        };
        let open = |_: &NetworkDown, target: Target| {
            searches.borrow_mut().push(target.path);
            None
        };
        let request = web::to_request(account.thinking(Task::Web), "tides", None);
        let text = write_at(account, &target, (Task::Web, ENTRY), request, || Ok(up()), (search, open));
        (text.map(|text| text.text), searches.into_inner(), requests)
    }

    #[test]
    fn broken_stream_asked_once_more() {
        let (account, root) = account("text");
        let (text, _, requests) = write_page(&account, vec![broken(), stream(PAGE, 1_000)]);
        assert_eq!(text, Ok("# Tides".into()));
        let requests = requests.recv().unwrap();
        assert_eq!(requests[0].2, requests[1].2, "the same request");
        let expected = ledger(|ledger, year, month| ledger.add(year, month, ENTRY, 294));
        assert_eq!(account.ledger().unwrap(), expected, "what broke off counted nothing");
        let (text, ..) = write_page(&account, vec![broken(), broken(), stream(PAGE, 1_000)]);
        assert!(matches!(text, Err(Fault::Temporary(_))), "a second break is the end");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn search_told_where_the_request_is_from() {
        let (account, root) = account("text_place");
        let requests = brave::tests::serve_search(&account);
        let place = r1_funcore::domain::place::parse("AT\n\nVienna\nEurope/Vienna\n").unwrap();
        let request = web::to_request(account.thinking(Task::Web), "tides", Some(&place));
        assert_eq!(searching(&account, &request)(&up(), "tides").unwrap().sources, []);
        let (_, head, _) = requests.recv().unwrap().remove(0);
        assert!(head.contains("X-Loc-City: Vienna\r\nX-Loc-Country: AT"), "{head}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn searched_text_booked_by_its_answers() {
        let (account, root) = account("text_searched");
        account.write_key(KeyKind::Brave, "Fake0BraveKey_-9").unwrap();
        let standard = account.chosen(SLOT).name;
        choose(&account, SLOT, "example/Small-1");
        let (text, searches, requests) =
            write_page(&account, vec![no_model(), stream(SEARCH, 2_000), stream(PAGE, 1_000)]);
        assert_eq!((text, searches), (Ok("# Tides".into()), vec!["tides".to_string()]));
        let requests = requests.recv().unwrap();
        assert_eq!(
            requests.iter().map(model_asked).collect::<Vec<_>>(),
            ["example/Small-1", standard.as_str(), standard.as_str()],
            "the default in the place of one that is gone"
        );
        let last = String::from_utf8_lossy(&requests[2].2);
        assert!(last.contains(SEARCH) && last.contains("\"output\":\"Noon.\""), "{last}");
        let expected = ledger(|ledger, year, month| ledger.add(year, month, ENTRY, 588 + 294));
        assert_eq!(account.ledger().unwrap(), expected, "both answers, as one page");
        assert_eq!(account.take_withdrawn(), Some((SLOT, "example/Small-1".into())));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn found_page_opened_and_no_other() {
        let (account, root) = account("text_opened");
        account.write_key(KeyKind::Brave, "Fake0BraveKey_-9").unwrap();
        let open = |address: &str| {
            SEARCH.replace("search_web", "open_page").replace("query", "address").replace("tides", address)
        };
        let answers = vec![
            stream(&open("https://a.example/tides"), 1),
            stream(SEARCH, 1),
            stream(&open("https://a.example/tides?place=Vienna"), 1),
            stream(&open("https://a.example/tides"), 1),
            stream(PAGE, 1),
        ];
        let (text, looked_up, requests) = write_page(&account, answers);
        assert_eq!((text, looked_up), (Ok("# Tides".into()), vec!["tides".to_string(), "/tides".into()]));
        let last = String::from_utf8(requests.recv().unwrap().remove(4).2).unwrap();
        assert_eq!(last.matches("Not opened: open_page takes only an address").count(), 2, "{last}");
        assert_eq!(last.matches("Not opened: the page could not be read").count(), 1, "the one that was tried");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_that_is_gone_asked_once() {
        let (account, root) = account("text_gone");
        for _ in 0..2 {
            let (text, _, requests) = write_page(&account, vec![no_model()]);
            assert!(matches!(&text, Err(Fault::Refused(reason)) if reason.contains("404")), "{text:?}: it stays to do");
            assert_eq!((requests.recv().unwrap().len(), account.take_withdrawn()), (1, None));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn limit_between_searches() {
        let (account, root) = account("text_limit");
        account.write_key(KeyKind::Brave, "Fake0BraveKey_-9").unwrap();
        account.set_terms(Terms { provider: Provider::DeepInfra, limit: Some(1), ..Terms::default() });
        let (text, searches, requests) = write_page(&account, vec![stream(SEARCH, 4_000_000), stream(PAGE, 1)]);
        assert_eq!((text, searches.len()), (Err(Fault::Limit), 1));
        assert!(requests.try_recv().is_err(), "past the month's limit the model is asked no more");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_brave_key_no_search() {
        let (account, root) = account("text_no_search");
        let (text, searches, requests) = write_page(&account, vec![stream(PAGE, 1)]);
        assert_eq!((text, searches.len()), (Ok("# Tides".into()), 0));
        let body = String::from_utf8(requests.recv().unwrap().remove(0).2).unwrap();
        assert!(!body.contains("\"tools\"") && body.contains("The web cannot be searched now"), "{body}");
        std::fs::remove_dir_all(root).unwrap();
    }
}
