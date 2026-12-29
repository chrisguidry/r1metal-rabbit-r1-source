use super::Account;
use crate::log;
use crate::sys::{self, lock};
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::{GET, Target};
use r1_funcore::openai::brave::{Found, parse_results, search_target, should_search_again};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::provider::KeyKind;
use std::thread;
use std::time::Instant;

/// Searches the web at Brave for `query` in the stay `down`, no faster than the account's plan lets it, and once more where Brave says it was too fast.
#[allow(dead_code, reason = "the jobs DeepInfra does are not built")]
pub fn search(account: &Account, down: &NetworkDown, query: &str) -> Result<Found, Fault> {
    search_at(account, down, &search_target(query)?)
}

fn search_at(account: &Account, down: &NetworkDown, target: &Target) -> Result<Found, Fault> {
    let key = account.key_of(KeyKind::Brave)?;
    let start = Instant::now();
    let ask = || {
        let wait = lock(&account.0.state).search.wait(sys::boottime_ns());
        thread::sleep(wait);
        key.ask((target, down), GET, None, &[], |_| {})
    };
    let (mut status, mut body) = ask()?;
    if should_search_again(status) {
        (status, body) = ask()?;
    }
    let found = parse_results(status, &body)?;
    log!("{}", found.to_log_line(start.elapsed().as_millis()));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::served::serve_answers;
    use crate::storage::Data;
    use crate::wifi::radio::tests::{up, without_networks};

    #[test]
    fn busy_search_asked_once_more() {
        let root = crate::storage::scratch("brave");
        let account = Account::new(Data::with_root(&root), without_networks().online());
        assert_eq!(search(&account, &up(), "weather").unwrap_err(), Fault::NoKey(KeyKind::Brave));
        account.write_key(KeyKind::Brave, "Fake0BraveKey_-9").unwrap();
        let answer = |status: &str, body: &str| {
            format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
        };
        let results = "{\"web\":{\"results\":[{\"title\":\"A\",\"url\":\"https://a.example\",\"description\":\"b\"}]}}";
        let answers = vec![answer("429 Too Many Requests", "{}"), answer("200 OK", results)];
        let (target, requests) = serve_answers("/res/v1/web/search", answers);
        let found = search_at(&account, &up(), &target).unwrap();
        assert_eq!(found.sources.len(), 1);
        assert_eq!(requests.recv().unwrap().len(), 2, "the first was too fast");
        assert_eq!(account.ledger().unwrap(), Default::default(), "a search books nothing");
        std::fs::remove_dir_all(root).unwrap();
    }
}
