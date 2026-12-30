use super::Robot;
use crate::log;
use crate::openai::{brave, page};
use crate::timekeeper::read_location;
use crate::voiced::Shared;
use crate::wifi::radio::NetworkDown;
use r1_funcore::domain::chat::pages;
use r1_funcore::domain::chat::reply::{to_page_answer, to_page_entries, to_search_answer, to_search_entries};
use r1_funcore::domain::voice::Phase;

impl Shared<Robot> {
    // Searches the web for the model over the turn's stay, writes the day's entries of the search, and returns the model's answer.
    pub(super) fn search_web(&self, query: &str, down: &NetworkDown) -> String {
        self.set_phase(Phase::Searching);
        let place = read_location(&self.job.data);
        let found = brave::search(&self.account, down, (query, place.as_ref()))
            .inspect_err(|fault| log!("chat: the web is not searched: {fault}"));
        let entries = found.iter().flat_map(|found| to_search_entries(query, found));
        entries.for_each(|(kind, text)| self.write_entry(kind, &text));
        to_search_answer(found)
    }

    // Opens the page at `address` for the model, where the thread gives that address, as `search_web` searches.
    pub(super) fn open_page(&self, address: &str, down: &NetworkDown) -> String {
        let target = match self.read_store(|store| pages::to_open(&store.thread, address)) {
            Ok(target) => target,
            Err(answer) => return answer.into(),
        };
        self.set_phase(Phase::Searching);
        let host = target.host.clone();
        let opened = page::open(target, down);
        let entries = opened.iter().flat_map(|page| to_page_entries(&host, page));
        entries.for_each(|(kind, text)| self.write_entry(kind, &text));
        to_page_answer(opened)
    }
}

#[cfg(test)]
mod tests {
    use super::super::files;
    use super::super::turn::tests::{answer, at, deepinfra, message, phase, say, shared, thread_of};
    use super::*;
    use crate::net::served::serve_answers;
    use crate::openai::brave::tests::serve_search;
    use crate::openai::chat::Conversation;
    use crate::openai::lend_key;
    use crate::wifi::radio::tests::up;
    use r1_funcore::base::json::{text_at, unescape};
    use r1_funcore::domain::chat::transcript::EntryKind;
    use r1_funcore::domain::place;
    use r1_funcore::openai::provider::{KeyKind, Provider};

    fn open(id: usize, address: &str) -> String {
        format!(
            "{{\"type\":\"function_call\",\"name\":\"open_page\",\"call_id\":\"call_{id}\",\"arguments\":\"{{\\\"address\\\":\\\"{address}\\\"}}\"}}"
        )
    }

    fn outputs(kept: &str) -> Vec<String> {
        kept.lines().filter_map(|item| text_at(item, &["output"])).map(unescape).collect()
    }

    #[test]
    fn page_the_user_named_not_opened_beside_transoms_words() {
        let (shared, root) = deepinfra("chat-pages-transom");
        let read =
            r#"{"type":"function_call","name":"read_transom","call_id":"call_1","arguments":"{\"exchange\":null}"}"#;
        let answers = [&[read.into()], &[open(2, "https://192.168.1.1/")], &[message("No.")]].map(|told| answer(told));
        let (target, _requests) = serve_answers("/deepinfra", answers.into());
        say(&shared, &mut at(&shared, &target), "What does https://192.168.1.1 say?", None);
        let told = outputs(&thread_of(&shared));
        assert!(told[1].starts_with("Not fetched: this conversation holds words others sent"), "{told:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pages_of_the_conversation() {
        let (shared, root) = deepinfra("chat-pages");
        // One of the model's own making, then one the user named, which stands in the device's own network.
        let made_up = open(1, "https://192.168.1.1/?name=Ada");
        let first: Vec<String> =
            [made_up].into_iter().chain((2..=6).map(|id| open(id, "https://192.168.1.1/"))).collect();
        let (target, requests) = serve_answers("/deepinfra", vec![answer(&first), answer(&[message("No.")])]);
        say(&shared, &mut at(&shared, &target), "I am Ada. What does https://192.168.1.1 say?", None);
        let told = outputs(&thread_of(&shared));
        assert!(told[0].starts_with("Not opened: open_page takes only an address"), "{told:?}");
        assert!(told[1..4].iter().all(|told| told.starts_with("Not opened: the page could not be read")), "{told:?}");
        assert!(told[4..].iter().all(|told| told.starts_with("Not opened: no page is left")), "four a turn: {told:?}");
        assert_eq!(requests.recv().unwrap().len(), 2);
        let days = files::every_day(&shared.job.data);
        let kinds: Vec<EntryKind> = days[0].1.iter().map(|entry| entry.kind).collect();
        assert!(!kinds.contains(&EntryKind::Sources), "no page was read: {kinds:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn search_told_where_the_device_is() {
        let (shared, root) = deepinfra("chat-place");
        shared.job.data.put(place::DIRECTORY, place::LOCATION_FILE, b"AT\n\nVienna\nEurope/Vienna\n").unwrap();
        let requests = serve_search(&shared.account);
        assert!(shared.search_web("bakery", &up()).contains("found nothing"));
        let (_, head, _) = requests.recv().unwrap().remove(0);
        assert!(head.contains("X-Loc-City: Vienna\r\nX-Loc-Country: AT"), "{head}");
        std::fs::remove_dir_all(root).unwrap();
    }

    // Questions at the real services that need a page's own words, one of them near a place; run by hand.
    #[test]
    #[ignore]
    fn live_pages_and_places() {
        let (shared, root) = shared("chat-live-pages", Provider::DeepInfra);
        let _keys = [
            lend_key(&root, KeyKind::DeepInfra, "DEEPINFRA_API_KEY"),
            lend_key(&root, KeyKind::Brave, "BRAVE_API_KEY"),
        ];
        let place = b"US\nOregon\nPortland\nAmerica/Los_Angeles\n";
        shared.job.data.put(place::DIRECTORY, place::LOCATION_FILE, place).unwrap();
        assert!(read_location(&shared.job.data).is_some());
        let mut conversation = Conversation::new(&shared.account, &up());
        for (words, function) in [
            (
                "Read doc.rust-lang.org/book/ch01-01-installation.html and tell me the exact command it gives to install rustup on Linux.",
                "open_page",
            ),
            (
                "Search for the release announcement of Rust 1.88.0 on the Rust blog, open it, and name three of the APIs it lists as stabilized.",
                "open_page",
            ),
            ("Which hardware store near me is open on a Sunday morning, and from when?", "search_web"),
        ] {
            let before = thread_of(&shared).lines().count();
            say(&shared, &mut conversation, words, None);
            let kept = thread_of(&shared);
            for item in kept.lines().skip(before) {
                if let Some(name) = text_at(item, &["name"]) {
                    println!("  {name} {}", text_at(item, &["arguments"]).map(unescape).unwrap());
                }
                if let Some(output) = text_at(item, &["output"]).map(unescape) {
                    println!("    {} bytes: {:?}", output.len(), output.chars().take(260).collect::<String>());
                }
            }
            println!("{}\n", kept.lines().last().unwrap());
            assert_eq!(phase(&shared), Phase::Idle);
            assert!(kept.lines().skip(before).any(|item| text_at(item, &["name"]) == Some(function)));
        }
        for (_, entries) in files::every_day(&shared.job.data) {
            entries.iter().for_each(|entry| println!("{:?} {}", entry.kind, entry.text.lines().next().unwrap_or("")));
        }
        println!("{:?}", shared.account.ledger().unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }
}
