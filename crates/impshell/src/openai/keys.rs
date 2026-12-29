use super::Account;
use crate::log;
use crate::sync::Board;
use r1_funcore::base::handoff::Step;
use r1_funcore::openai::key::{
    CheckResult, NOT_A_KEY, Order, Report, SCANNED_KEY, STORED_KEY, Source, State, Verdict, check_target, is_of_others,
    parse_scan, parse_verdict, to_checked_line, to_refused_line,
};
use r1_funcore::openai::provider::{Kept, KeyKind};
use std::io;
use std::os::fd::RawFd;
use std::sync::Arc;
use std::thread;

fn ask_verdict(account: &Account, (kind, key): (KeyKind, &str), label: &str) -> Option<Verdict> {
    let service = kind.to_word();
    let hold = match account.0.online.hold() {
        Ok(hold) => hold,
        Err(reason) => {
            log!("{service}: {label} is not checked: {reason}");
            return None;
        }
    };
    let result = check_target(kind).and_then(|target| Ok(account.check(&target, (kind, key), hold.down())?));
    drop(hold);
    Some(match result {
        Ok((status, body)) => {
            let verdict = parse_verdict(kind, status, &body);
            log!("{}", to_checked_line(kind, label, status, verdict));
            verdict
        }
        Err(e) => {
            log!("{service}: checking {label}: {e}");
            Verdict::Unanswered
        }
    })
}

// Keeps a key given as a code holds it, under the kind it tells.
fn keep(account: &Account, scanned: &str, source: Source) -> io::Result<()> {
    let (kind, key) = parse_scan(scanned).ok_or_else(|| io::Error::other(NOT_A_KEY))?;
    account.write_key(kind, key)?;
    log!("{}", source.to_log_line(kind));
    Ok(())
}

fn check_key(account: &Account, scanned: &str) -> CheckResult {
    let Some((kind, key)) = parse_scan(scanned) else {
        return CheckResult::Refused;
    };
    let Some(verdict) = ask_verdict(account, (kind, key), SCANNED_KEY) else {
        return CheckResult::Offline;
    };
    let is_stored = verdict.should_store()
        && keep(account, scanned, Source::Check)
            .inspect_err(|e| log!("{}: the service knows the key, which is not kept: {e}", kind.to_word()))
            .is_ok();
    verdict.to_check_result(is_stored)
}

fn recheck_key(account: &Account, kind: KeyKind) -> bool {
    let service = kind.to_word();
    let key = match account.read_key(kind) {
        Ok(Some(key)) => key,
        Ok(None) => return false,
        Err(e) => {
            log!("{service}: reading the kept key to check it anew: {e}");
            return false;
        }
    };
    if !ask_verdict(account, (kind, &key), STORED_KEY).is_some_and(Verdict::should_remove) {
        return false;
    }
    match account.remove_key(kind) {
        Ok(()) => log!("{}", to_refused_line(kind)),
        Err(e) => log!("{service}: the service refuses the kept key, which could not be taken away: {e}"),
    }
    true
}

// The kinds a key is kept of; none where the partition cannot tell.
fn read_kept(account: &Account, is_whole: bool) -> Option<Kept> {
    account.kept(is_whole).inspect_err(|e| log!("openai: reading whether a key is kept: {e}")).ok()
}

fn work(account: &Account, board: &Board<State>) {
    // Beside OpenAI's key the others are looked for only once they matter.
    let mut is_whole = false;
    while let Step::Serve(order) = board.wait(|state| state.orders.next_step()) {
        is_whole |= match &order {
            Order::Begin(key) => key.as_deref().is_some_and(is_of_others),
            Order::Check(_, key) | Order::Keep(key) => is_of_others(key),
            Order::Recheck(kind) => *kind != KeyKind::OpenAi,
            Order::Look => true,
        };
        let report = match order {
            Order::Begin(flash_key) => {
                // The flash's stamp is kept only once its key is, which the main loop tells the settings' keeper.
                let is_flashed = flash_key.is_some_and(|key| {
                    keep(account, &key, Source::Flash)
                        .inspect_err(|e| log!("openai: keeping the key the flash gave: {e}"))
                        .is_ok()
                });
                Report::with_start(read_kept(account, is_whole), is_flashed)
            }
            Order::Check(number, key) => {
                Report::from_check(number, check_key(account, &key), read_kept(account, is_whole))
            }
            Order::Keep(key) => {
                let result = keep(account, &key, Source::Console)
                    .inspect_err(|e| log!("openai: keeping a key the console handed over: {e}"));
                Report::from_handover(result.map_err(|e| e.to_string()), read_kept(account, is_whole))
            }
            Order::Recheck(kind) => {
                let is_refused = recheck_key(account, kind);
                Report::from_recheck(kind, is_refused, read_kept(account, is_whole).unwrap_or_default())
            }
            Order::Look => Report::from_look(read_kept(account, is_whole)),
        };
        board.lock().add_report(report);
        board.raise();
    }
}

/// The main loop's handle of the key's thread.
pub struct Keys {
    board: Arc<Board<State>>,
}

impl Keys {
    /// Starts the thread, which stores the keys of `account` and reaches the services through it.
    pub fn start(account: Account) -> io::Result<Keys> {
        let board = Arc::new(Board::new(State::default())?);
        let worker = Arc::clone(&board);
        thread::Builder::new().name("keys".into()).spawn(move || work(&account, &worker))?;
        Ok(Keys { board })
    }

    fn order(&self, order: Order) {
        self.board.lock().orders.add(order);
        self.board.notify();
    }

    /// Readable when a report waits.
    pub fn fd(&self) -> RawFd {
        self.board.fd()
    }

    /// Has the thread report which keys are stored, storing `flash_key` first.
    pub fn begin(&self, flash_key: Option<String>) {
        self.order(Order::Begin(flash_key));
    }

    /// Asks for the check of a scanned key by number, once per check; a key that works is stored.
    pub fn check(&self, request: Option<(u32, &str)>) {
        if self.board.lock().ask_check(request) {
            self.board.notify();
        }
    }

    /// Stores a key the console handed over.
    pub fn keep(&self, key: String) {
        self.order(Order::Keep(key));
    }

    /// Checks the stored key of that kind again, which its service refused.
    pub fn recheck(&self, kind: KeyKind) {
        self.order(Order::Recheck(kind));
    }

    /// Has the thread look which keys are stored beside OpenAI's.
    pub fn look(&self) {
        self.order(Order::Look);
    }

    /// Takes the thread's report; an ended check is handed again while the window waits for it.
    pub fn latest(&self) -> Report {
        self.board.take(State::take_report)
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.board.lock().orders.close();
        self.board.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Data;
    use crate::sys::Epoll;
    use crate::wifi::radio::tests::without_networks;
    use std::time::Duration;

    const KEY: &str = "sk-proj-Fake0Key_-9";

    fn next_report(keys: &Keys, epoll: &mut Epoll) -> Report {
        assert_eq!(epoll.wait(Some(Duration::from_secs(10))).unwrap(), vec![7], "the thread tells when it has done");
        keys.latest()
    }

    #[test]
    fn no_partition_no_network() {
        let radio = without_networks();
        let keys = Keys::start(Account::new(Data::unusable(), radio.online())).unwrap();
        let mut epoll = Epoll::with_fd(keys.fd());
        keys.begin(Some(KEY.into()));
        assert_eq!(
            next_report(&keys, &mut epoll),
            Report { kept: Some(Kept::default()), ..Report::default() },
            "the flash's key cannot be kept, and none is"
        );
        keys.check(Some((4, KEY)));
        assert_eq!(
            next_report(&keys, &mut epoll),
            Report { check: Some((4, CheckResult::Offline)), ..Report::default() }
        );
        keys.keep(KEY.into());
        let report = next_report(&keys, &mut epoll);
        assert!(
            report.kept.is_none() && report.store.is_some_and(|store| store.is_err()),
            "the console is told why not"
        );
        assert_eq!(keys.latest(), Report::default(), "news comes once");
        keys.recheck(KeyKind::OpenAi);
        assert_eq!(
            next_report(&keys, &mut epoll),
            Report::default(),
            "without a partition there is no kept key to check anew"
        );
    }

    #[test]
    fn others_looked_for_when_asked() {
        let root = crate::storage::scratch("keys-look");
        let account = Account::new(Data::with_root(&root), without_networks().online());
        account.write_key(KeyKind::OpenAi, KEY).unwrap();
        account.write_key(KeyKind::Brave, "Fake0BraveKey_-9").unwrap();
        let keys = Keys::start(account).unwrap();
        let mut epoll = Epoll::with_fd(keys.fd());
        keys.begin(None);
        assert_eq!(next_report(&keys, &mut epoll).kept, Some(Kept::OPENAI), "a start reads OpenAI's key alone");
        keys.look();
        let kept = Kept::default().with(KeyKind::OpenAi, true).with(KeyKind::Brave, true);
        assert_eq!(next_report(&keys, &mut epoll).kept, Some(kept));
        drop(keys);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreadable_key_hides_no_other_and_stays() {
        let root = crate::storage::scratch("keys-unreadable");
        let account = Account::new(Data::with_root(&root), without_networks().online());
        account.write_key(KeyKind::OpenAi, KEY).unwrap();
        let file = crate::openai::tests::break_key(&root, KeyKind::Brave);
        let keys = Keys::start(account).unwrap();
        let mut epoll = Epoll::with_fd(keys.fd());
        keys.begin(None);
        assert_eq!(next_report(&keys, &mut epoll).kept, Some(Kept::OPENAI));
        keys.look();
        let kept = Kept::default().with(KeyKind::OpenAi, true);
        assert_eq!(next_report(&keys, &mut epoll).kept, Some(kept), "with which the window lets the owner go");
        keys.recheck(KeyKind::Brave);
        assert_eq!(next_report(&keys, &mut epoll), Report::default(), "nothing is said of a key nobody read");
        assert!(file.is_symlink(), "nor is it taken away");
        drop(keys);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn handed_keys_kept_by_kind() {
        let root = crate::storage::scratch("keys");
        let account = Account::new(Data::with_root(&root), without_networks().online());
        let keys = Keys::start(account.clone()).unwrap();
        let mut epoll = Epoll::with_fd(keys.fd());
        keys.keep("deepinfra:Fake0DeepInfraKey_-9".into());
        let kept = Kept::default().with(KeyKind::DeepInfra, true);
        assert_eq!(
            next_report(&keys, &mut epoll),
            Report { kept: Some(kept), store: Some(Ok(())), ..Report::default() }
        );
        keys.keep(KEY.into());
        let kept = kept.with(KeyKind::OpenAi, true);
        assert_eq!(next_report(&keys, &mut epoll).kept, Some(kept), "one kind's key leaves the others");
        assert_eq!(account.read_key(KeyKind::DeepInfra).unwrap().as_deref(), Some("Fake0DeepInfraKey_-9"));
        assert_eq!(account.read_key(KeyKind::OpenAi).unwrap().as_deref(), Some(KEY));
        keys.keep("brave:x".into());
        assert_eq!(next_report(&keys, &mut epoll).store, Some(Err(NOT_A_KEY.into())));
        drop(keys);
        std::fs::remove_dir_all(root).unwrap();
    }
}
