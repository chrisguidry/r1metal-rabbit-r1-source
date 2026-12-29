use super::Account;
use crate::log;
use crate::net::web;
use crate::sync::Fetcher;
use crate::sys;
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::{GET, Target};
use r1_funcore::net::tls::Purpose;
use r1_funcore::openai::deepinfra::ADDRESS_CATALOG;
use r1_funcore::openai::deepinfra::catalog::{Catalog, FILE, HEADERS};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::request::{check_length, parse_target};
use r1_funcore::storage::OPENAI;
use std::io;
use std::os::fd::RawFd;
use std::time::Instant;

type Lists = Fetcher<u32, (u32, Result<Catalog, Fault>)>;

/// The main loop's handle of the thread that reads the list of DeepInfra's models at each numbered request, and that begins with the first.
pub struct Models {
    account: Account,
    lists: Option<Lists>,
    wanted: Option<u32>,
}

// The list as it was last fetched; none where there is none to read.
fn read_kept(account: &Account) -> Option<Catalog> {
    let text = account.0.data.text(OPENAI, FILE).inspect_err(|e| log!("deepinfra: reading the kept list: {e}")).ok()?;
    text.as_deref().and_then(Catalog::parse_kept)
}

// Asks for the list at `target`, with no key.
fn fetch(target: &Target, down: &NetworkDown) -> Result<Catalog, Fault> {
    let start = Instant::now();
    let mut stream = web::reach(target, Purpose::Http, down)?;
    stream.set_fetch_start(start);
    let (status, body) = web::ask_once(stream, (GET, target), (&HEADERS, &[]), |answer| {
        let body = answer.read_checked(|bytes| check_length(bytes).map_err(io::Error::other))?;
        Ok((answer.head.status, body))
    })?;
    Catalog::from_answer(status, &body, sys::realtime_seconds())
}

// The kept list, or where that is old the one `fetch` brings, which is kept; the old one again where none comes.
fn list(account: &Account, fetch: impl FnOnce() -> Result<Catalog, Fault>) -> Result<Catalog, Fault> {
    let kept = read_kept(account);
    let now = sys::realtime_seconds();
    if let Some(kept) = kept.as_ref().filter(|kept| !kept.is_old(now)) {
        return Ok(kept.clone());
    }
    match fetch() {
        Ok(catalog) => {
            log!("{}", catalog.to_log_line());
            let _ = account
                .0
                .data
                .put(OPENAI, FILE, catalog.to_text().as_bytes())
                .inspect_err(|e| log!("deepinfra: keeping the list: {e}"));
            Ok(catalog)
        }
        Err(fault) => {
            log!("deepinfra: fetching the list of models: {fault}");
            kept.ok_or(fault)
        }
    }
}

// Starts the thread, which keeps the list on the partition of `account` and fetches it over its network.
fn start(account: Account) -> io::Result<Lists> {
    Fetcher::start("models", move |number| {
        let listed = list(&account, || {
            let hold = account.0.online.hold()?;
            fetch(&parse_target(ADDRESS_CATALOG)?, hold.down())
        });
        (number, listed)
    })
}

impl Models {
    /// Models of `account`'s; no thread runs before a list is wanted.
    pub const fn new(account: Account) -> Models {
        Models { account, lists: None, wanted: None }
    }

    /// Asks once for each wanted request; the first starts the thread and returns the descriptor to watch, readable while a list waits.
    pub fn want(&mut self, request: Option<u32>) -> Option<RawFd> {
        if request == self.wanted {
            return None;
        }
        self.wanted = request;
        if let Some(lists) = &self.lists {
            lists.want(request);
            return None;
        }
        let lists = start(self.account.clone()).inspect_err(|e| log!("deepinfra: no thread for the list: {e}")).ok()?;
        lists.want(request);
        Some(self.lists.insert(lists).fd())
    }

    /// Takes the newest list, if any.
    pub fn latest(&self) -> Option<(u32, Result<Catalog, Fault>)> {
        self.lists.as_ref()?.latest()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::served::serve_answers;
    use crate::storage::{Data, scratch};
    use crate::sys::Epoll;
    use crate::wifi::radio::tests::{up, without_networks};
    use r1_funcore::openai::deepinfra::catalog::ListKind;
    use r1_funcore::openai::deepinfra::choices::{Choices, Slot};
    use r1_funcore::openai::models::Task;
    use r1_funcore::openai::provider::KeyKind;
    use std::time::Duration;

    const DAY: u64 = 86_400;
    // One voice at a price of its own, made up.
    const VOICE: &str = r#"[{"model_name": "example/Voice-1", "type": "text-to-speech", "tags": [], "pricing": {"type": "input_character_length", "cents_per_input_chars": 0.0001}}]"#;

    fn account(name: &str) -> Account {
        Account::new(Data::with_root(&scratch(name)), without_networks().online())
    }

    fn answer(body: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    // Keeps a list of another voice, fetched so many seconds ago.
    fn keep(account: &Account, age: u64) -> Catalog {
        let text = format!("fetched {}\nvoice plain example/Kept-1 character 5 0\n", sys::realtime_seconds() - age);
        account.0.data.put(OPENAI, FILE, text.as_bytes()).unwrap();
        Catalog::parse_kept(&text).unwrap()
    }

    fn offline() -> Result<Catalog, Fault> {
        Err(Fault::Offline("asleep".into()))
    }

    #[test]
    fn thread_begins_with_the_first_want() {
        let account = account("catalog-thread");
        let kept = keep(&account, 0);
        let mut models = Models::new(account);
        assert!(models.want(None).is_none() && models.lists.is_none(), "an owner of OpenAI's key alone has none");
        let mut epoll = Epoll::with_fd(models.want(Some(1)).expect("the first is to be watched"));
        assert_eq!(epoll.wait(Some(Duration::from_secs(10))).unwrap(), vec![7]);
        assert_eq!(models.latest(), Some((1, Ok(kept))));
        assert!(models.want(Some(1)).is_none() && models.want(Some(2)).is_none(), "and watched once");
    }

    #[test]
    fn day_old_list_fetched_again() {
        let account = account("catalog-old");
        let kept = keep(&account, DAY / 2);
        assert_eq!(list(&account, || panic!("a list of today is not fetched")), Ok(kept));
        let old = keep(&account, 2 * DAY);
        let (target, _requests) = serve_answers("/models/list", vec![answer(VOICE)]);
        let fetched = list(&account, || fetch(&target, &up())).unwrap();
        assert_ne!(fetched.listed, old.listed);
        assert_eq!(list(&account, offline), Ok(fetched), "and what came is kept");
    }

    #[test]
    fn failed_fetch_gives_the_old_list() {
        let account = account("catalog-failed");
        assert_eq!(list(&account, offline), offline(), "without any there is none to give");
        let old = keep(&account, 30 * DAY);
        assert_eq!(list(&account, offline), Ok(old.clone()));
        let (target, _requests) = serve_answers("/models/list", vec![answer("<html>")]);
        assert_eq!(list(&account, || fetch(&target, &up())), Ok(old.clone()), "nor is what is no list kept over it");
        let whole = format!("[{},{}", &VOICE[1..VOICE.len() - 1], &VOICE[1..]);
        let cut = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}", &whole[..whole.len() - 9]).into_bytes();
        let (target, _requests) = serve_answers("/models/list", vec![cut]);
        assert_eq!(list(&account, || fetch(&target, &up())), Ok(old.clone()), "nor one that was cut short");
        assert_eq!(read_kept(&account), Some(old));
    }

    #[test]
    fn list_fetched_without_a_key() {
        let account = account("catalog-keyless");
        account.write_key(KeyKind::DeepInfra, "Fake0Key1Fake2Key3").unwrap();
        let (target, requests) = serve_answers("/models/list", vec![answer(VOICE)]);
        let fetched = list(&account, || fetch(&target, &up())).unwrap();
        assert_eq!(fetched.listed.len(), 1);
        let (_, request, body) = requests.recv().unwrap().remove(0);
        assert!(request.starts_with("GET /models/list HTTP/1.1\r\n") && body.is_empty(), "{request}");
        assert!(!request.to_lowercase().contains("authorization") && !request.contains("Fake0Key"), "{request}");
    }

    // The device's own names, TLS, HTTP and reading of the list against the real service, with no key: run by hand.
    #[test]
    #[ignore = "asks DeepInfra for its list, which needs the network and no key"]
    fn live_list_has_the_defaults() {
        let account = account("catalog-live");
        let catalog = list(&account, || fetch(&parse_target(ADDRESS_CATALOG)?, &up())).unwrap();
        let kept = read_kept(&account).unwrap();
        println!("{}, {} bytes kept", catalog.to_log_line(), kept.to_text().len());
        assert_eq!(kept, catalog, "it survives its file");
        let slots = [
            (Slot::Use(Task::Chat), ListKind::Text),
            (Slot::Transcription, ListKind::Transcription),
            (Slot::Picture, ListKind::Picture),
            (Slot::Voice, ListKind::Voice),
        ];
        for (slot, kind) in slots {
            let default = Choices::default().chosen(slot);
            let mut offered = catalog.listed.iter().filter(|(of, _)| *of == kind).map(|(_, listed)| &listed.chosen);
            println!("{kind:?}: {} on offer", offered.clone().count());
            let listed = offered.find(|chosen| chosen.name == default.name);
            println!("  {default:?}, listed as {listed:?}");
            assert!(listed.is_some(), "{slot:?}: {} is not offered", default.name);
        }
    }
}
