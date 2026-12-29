pub mod aloud;
pub mod brave;
pub mod catalog;
pub mod chat;
mod deepinfra;
pub mod image;
pub mod keys;
pub mod live;
pub mod page;
mod request;
mod session;
pub mod transcript;
pub mod write;

pub use deepinfra::heard;
#[cfg(test)]
pub(crate) use deepinfra::live::lend_key;
pub use session::Session;

use crate::net::pool::Pool;
use crate::storage::Data;
use crate::sync::wait_for;
use crate::sys::lock;
use crate::wifi::radio::{Hold, NetworkDown, Online};
use crate::{clock, crypto, log};
use r1_funcore::base::time::Moment;
use r1_funcore::codec::form::{self, BOUNDARY_BYTES};
use r1_funcore::openai::account::{State, Terms};
use r1_funcore::openai::deepinfra::choices::{Choices, Chosen, Slot};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::key;
use r1_funcore::openai::ledger::{self, Ledger};
use r1_funcore::openai::models::{Task, Thinking};
use r1_funcore::openai::provider::{Job, Kept, KeyKind, Provider, provider_of};
use r1_funcore::openai::refusal::Refusal;
use r1_funcore::storage::OPENAI;
use request::Key;
use std::io;
use std::sync::{Arc, Condvar, Mutex};

fn boundary() -> io::Result<String> {
    let random = crypto::random::<BOUNDARY_BYTES>();
    Ok(form::to_boundary(&random.ok_or_else(|| io::Error::other("no random bytes to part the form with"))?))
}

struct Shared {
    data: Data,
    online: Online,
    pool: Pool,
    state: Mutex<State>,
    ledger_return: Condvar,
}

/// The handle of the keys, the ledger and the connections, for every thread that asks a service.
#[derive(Clone)]
pub struct Account(Arc<Shared>);

impl Account {
    /// The account whose keys and ledger are on `data`, which reaches the services through `online`.
    pub fn new(data: Data, online: Online) -> Account {
        let state = Mutex::new(State::default());
        Account(Arc::new(Shared { data, online, pool: Pool::default(), state, ledger_return: Condvar::new() }))
    }

    fn read_key(&self, kind: KeyKind) -> io::Result<Option<String>> {
        let text = self.0.data.text(OPENAI, kind.file())?;
        Ok(text.as_deref().and_then(|text| key::parse_kept(kind, text)).map(String::from))
    }

    fn key_of(&self, kind: KeyKind) -> Result<Key, Fault> {
        let key = self.read_key(kind)?.ok_or(Fault::NoKey(kind))?;
        Ok(Key { kind, credential: key::to_credential(kind, &key), account: self.clone() })
    }

    // The key of that kind for work paid for anew, which waits while the month's cost is at the owner's limit.
    fn paying_to(&self, kind: KeyKind) -> Result<Key, Fault> {
        let key = self.key_of(kind)?;
        self.check_limit()?;
        Ok(key)
    }

    fn check_limit(&self) -> Result<(), Fault> {
        let terms = lock(&self.0.state).terms;
        if !terms.is_limited() {
            return Ok(());
        }
        let now = Moment::from_seconds(clock::local());
        self.with_ledger(|ledger| Ok(terms.check_limit(ledger, now.year, now.month)))
            .map_err(|e| Fault::Temporary(format!("the book of what the services were paid: {e}")))?
    }

    /// Takes the owner's terms: the provider, each use's model and the month's limit.
    pub fn set_terms(&self, terms: Terms) {
        lock(&self.0.state).terms = terms;
    }

    fn thinking(&self, task: Task) -> Thinking {
        lock(&self.0.state).terms.thinking(task)
    }

    /// Who does a job, as the owner's terms have it.
    pub fn provider_of(&self, job: Job) -> Provider {
        provider_of(lock(&self.0.state).terms.provider, job)
    }

    // True where what is said shows as it is said: at DeepInfra, whose streaming model tells it, and where the owner has it so.
    fn has_live_words(&self) -> bool {
        let terms = lock(&self.0.state).terms;
        provider_of(terms.provider, Job::Transcription) == Provider::DeepInfra && terms.has_live_words
    }

    // True where the owner has names DeepInfra misheard put right, which a message waits for.
    fn puts_names_right(&self) -> bool {
        lock(&self.0.state).terms.puts_names_right
    }

    /// Takes the owner's models at DeepInfra.
    pub fn set_choices(&self, choices: Choices) {
        lock(&self.0.state).choices = choices;
    }

    fn chosen(&self, slot: Slot) -> Chosen {
        lock(&self.0.state).choices.chosen(slot)
    }

    /// The model that transcribes what is recorded.
    pub fn transcriber(&self) -> String {
        lock(&self.0.state).transcriber()
    }

    // Lets a model of the slot's go that DeepInfra has no more: the next question takes the default, and the main loop is told.
    fn withdraw(&self, slot: Slot, name: &str) {
        lock(&self.0.state).withdraw(slot, name);
    }

    /// A model let go and its slot, each told once.
    pub fn take_withdrawn(&self) -> Option<(Slot, String)> {
        lock(&self.0.state).take_withdrawn()
    }

    // The key of the provider the owner has set.
    fn provider_key(&self) -> KeyKind {
        lock(&self.0.state).terms.provider.key()
    }

    // The kinds a key is stored of, one that cannot be read counted as none; fails where none can be. Where OpenAI's is stored the others are looked for only if `is_whole`.
    fn kept(&self, is_whole: bool) -> io::Result<Kept> {
        let mut kept: io::Result<Kept> = Err(io::Error::other("no key is read"));
        for kind in KeyKind::ALL {
            kept = match self.read_key(kind) {
                Ok(Some(_)) if kind == KeyKind::OpenAi && !is_whole => return Ok(Kept::OPENAI),
                Ok(key) => Ok(kept.unwrap_or_default().with(kind, key.is_some())),
                Err(e) => {
                    log!("{}: reading whether a key is kept: {e}", kind.to_word());
                    kept.or(Err(e))
                }
            };
        }
        kept
    }

    fn check_key_of(&self, kind: KeyKind) -> Result<(), Fault> {
        match self.read_key(kind) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(Fault::NoKey(kind)),
            Err(e) => Err(Fault::Temporary(format!("the key: {e}"))),
        }
    }

    /// Fails where work paid for anew at the owner's provider would: no key is stored, the partition cannot tell, or the month's cost is at the owner's limit.
    pub fn check_paying(&self) -> Result<(), Fault> {
        self.check_paying_to(self.provider_key())
    }

    /// `check_paying` for work that service alone does.
    pub fn check_paying_to(&self, kind: KeyKind) -> Result<(), Fault> {
        self.check_key_of(kind)?;
        self.check_limit()
    }

    /// Holds the network for the owner's provider, once its key is known to be stored.
    pub fn hold(&self) -> Result<Hold, Fault> {
        self.hold_for(self.provider_key())
    }

    /// `hold` for work that service alone does.
    pub fn hold_for(&self, kind: KeyKind) -> Result<Hold, Fault> {
        self.check_key_of(kind)?;
        self.0.online.hold()
    }

    /// `hold` as `Online::hold_quietly` does, for a holder that had the time asked in an earlier stay.
    fn hold_quietly(&self) -> Result<Hold, Fault> {
        self.check_key_of(self.provider_key())?;
        self.0.online.hold_quietly()
    }

    /// `hold` into `slot` as `Online::keep` does; returns the stay's end.
    pub fn keep_hold(&self, slot: &mut Option<Hold>) -> Result<NetworkDown, Fault> {
        self.check_key_of(self.provider_key())?;
        self.0.online.keep(slot)
    }

    fn write_key(&self, kind: KeyKind, key: &str) -> io::Result<()> {
        self.0.data.put(OPENAI, kind.file(), key::to_file_text(key).as_bytes())
    }

    fn remove_key(&self, kind: KeyKind) -> io::Result<()> {
        self.0.data.remove(OPENAI, kind.file())
    }

    fn note_refusal(&self, kind: KeyKind, status: Option<u16>, refusal: &Refusal) {
        lock(&self.0.state).note_refused(kind, refusal.is_of_unknown_key(status));
    }

    /// The kind of a stored key its service refused, each told once.
    pub fn take_refused(&self) -> Option<KeyKind> {
        lock(&self.0.state).take_refused()
    }

    fn read_ledger(&self) -> io::Result<Ledger> {
        let text = self.0.data.text(OPENAI, ledger::FILE)?;
        Ok(text.map_or_else(Ledger::default, |text| Ledger::parse(&text)))
    }

    fn with_ledger<T>(&self, change: impl FnOnce(&mut Ledger) -> io::Result<T>) -> io::Result<T> {
        let (loan, provider) = wait_for(&self.0.ledger_return, &self.0.state, |state| {
            state.ledger.take().map(|loan| (loan, state.terms.provider))
        });
        let (ledger, result) = match loan.map_or_else(|| self.read_ledger(), Ok) {
            Ok(mut ledger) => {
                ledger.note_provider(provider);
                let result = change(&mut ledger);
                (Some(ledger), result)
            }
            Err(e) => (None, Err(e)),
        };
        lock(&self.0.state).ledger.give(ledger);
        self.0.ledger_return.notify_all();
        result
    }

    fn change_ledger(&self, change: impl FnOnce(&mut Ledger) -> bool) -> io::Result<()> {
        self.with_ledger(|ledger| {
            if !change(ledger) {
                return Ok(());
            }
            self.0.data.put(OPENAI, ledger::FILE, ledger.to_text().as_bytes())
        })
    }

    // Books what `add` enters in the month the clock tells; the ledger is written where `add` says it entered anything.
    fn add(&self, add: impl FnOnce(&mut Ledger, u32, u8) -> bool) {
        let now = Moment::from_seconds(clock::local());
        if let Err(e) = self.change_ledger(|ledger| add(ledger, now.year, now.month)) {
            log!("openai: the book of what the services were paid: {e}");
        }
    }

    pub fn ledger(&self) -> io::Result<Ledger> {
        self.with_ledger(|ledger| Ok(ledger.clone()))
    }

    /// Removes `kinds` from the ledger, which is stored where it held any of them.
    pub fn forget(&self, kinds: &[ledger::Kind]) -> io::Result<()> {
        self.change_ledger(|ledger| ledger.forget(kinds))
    }

    pub fn drop_ended_connections(&self) {
        self.0.pool.drop_ended();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use r1_funcore::openai::ledger::{Entry, Kind};

    pub(crate) fn unusable() -> Account {
        Account::new(Data::unusable(), crate::wifi::radio::tests::without_networks().online())
    }

    #[test]
    fn no_partition_no_key() {
        let radio = crate::wifi::radio::tests::without_networks();
        let account = Account::new(Data::unusable(), radio.online());
        assert!(
            account.read_key(KeyKind::OpenAi).is_err() && account.kept(true).is_err() && account.ledger().is_err(),
            "without a partition there is no key and no book"
        );
        assert!(matches!(account.key_of(KeyKind::OpenAi), Err(Fault::Temporary(_))), "nor one to ask with");
        assert!(account.write_key(KeyKind::OpenAi, "sk-proj-Fake0Key_-9").is_err(), "and none is kept");
        assert!(account.remove_key(KeyKind::OpenAi).is_err(), "nor taken away");
        let refusal = |code: &str| Refusal { code: code.into(), message: "x".into() };
        account.note_refusal(KeyKind::OpenAi, Some(401), &refusal("missing_scope"));
        assert_eq!(account.take_refused(), None, "only a service that does not know the key refuses it");
        account.clone().note_refusal(KeyKind::OpenAi, Some(401), &refusal("invalid_api_key"));
        assert_eq!(
            [account.take_refused(), account.take_refused()],
            [Some(KeyKind::OpenAi), None],
            "told once, to every clone of the account"
        );
        assert!(
            matches!(account.check_key_of(KeyKind::OpenAi), Err(Fault::Temporary(text)) if text.starts_with("the key: "))
        );
        assert!(
            matches!(account.hold(), Err(Fault::Temporary(_)))
                && matches!(account.hold_quietly(), Err(Fault::Temporary(_)))
                && matches!(account.keep_hold(&mut None), Err(Fault::Temporary(_)))
                && radio.is_off(),
            "where no key can be read the network is not held for nothing"
        );
    }

    #[test]
    fn limit_holds_back_paid_work() {
        let root = crate::storage::scratch("limit");
        let account = Account::new(Data::with_root(&root), crate::wifi::radio::tests::without_networks().online());
        account.write_key(KeyKind::OpenAi, "sk-proj-Fake0Key_-9").unwrap();
        let now = Moment::from_seconds(clock::local());
        let mut ledger = Ledger::default();
        ledger.add(now.year, now.month, Entry::one(Kind::Rundown), 2_000_000);
        account.0.data.put(OPENAI, ledger::FILE, ledger.to_text().as_bytes()).unwrap();
        assert!(account.paying_to(KeyKind::OpenAi).is_ok(), "no limit, no hold");
        account.set_terms(Terms { limit: Some(2), ..Terms::default() });
        assert!(
            matches!(account.paying_to(KeyKind::OpenAi), Err(Fault::Limit))
                && matches!(account.check_paying(), Err(Fault::Limit)),
            "two dollars spent of two"
        );
        assert!(account.key_of(KeyKind::OpenAi).is_ok(), "what was asked for already is asked after all the same");
        account.set_terms(Terms { limit: Some(5), ..Terms::default() });
        assert!(
            account.paying_to(KeyKind::OpenAi).is_ok() && account.check_paying().is_ok(),
            "a higher limit lets work through"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn provider_asked_with_its_own_key() {
        let root = crate::storage::scratch("provider");
        let account = Account::new(Data::with_root(&root), crate::wifi::radio::tests::without_networks().online());
        account.write_key(KeyKind::DeepInfra, "Fake0DeepInfraKey_-9").unwrap();
        assert_eq!(account.kept(true).unwrap(), Kept::default().with(KeyKind::DeepInfra, true));
        assert_eq!(account.check_paying(), Err(Fault::NoKey(KeyKind::OpenAi)), "OpenAI does the work, and has no key");
        account.set_terms(Terms { provider: Provider::DeepInfra, ..Terms::default() });
        assert_eq!(account.check_paying(), Ok(()));
        assert_eq!(
            account.check_paying_to(KeyKind::OpenAi),
            Err(Fault::NoKey(KeyKind::OpenAi)),
            "what OpenAI alone does wants its key, whoever is set"
        );
        assert!(matches!(account.hold_for(KeyKind::OpenAi), Err(Fault::NoKey(KeyKind::OpenAi))));
        account.write_key(KeyKind::Brave, "Fake0BraveKey_-9").unwrap();
        let credentials =
            [KeyKind::DeepInfra, KeyKind::Brave].map(|kind| account.key_of(kind).ok().map(|key| key.credential));
        assert_eq!(credentials, [Some("Bearer Fake0DeepInfraKey_-9".into()), Some("Fake0BraveKey_-9".into())]);
        account.remove_key(KeyKind::DeepInfra).unwrap();
        assert_eq!(
            account.kept(true).unwrap(),
            Kept::default().with(KeyKind::Brave, true),
            "one goes, the other stays"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn openai_alone_looks_for_nothing_more() {
        let root = crate::storage::scratch("alone");
        let account = Account::new(Data::with_root(&root), crate::wifi::radio::tests::without_networks().online());
        account.write_key(KeyKind::DeepInfra, "Fake0DeepInfraKey_-9").unwrap();
        account.write_key(KeyKind::OpenAi, "sk-proj-Fake0Key_-9").unwrap();
        assert_eq!(account.kept(false).unwrap(), Kept::OPENAI, "the others' files stay unread");
        assert!(account.kept(true).unwrap().has(KeyKind::DeepInfra));
        std::fs::remove_dir_all(root).unwrap();
    }

    // Has the read of that kind's key fail: its file is a link that leads to itself, which could be removed.
    pub(super) fn break_key(root: &std::path::Path, kind: KeyKind) -> std::path::PathBuf {
        let file = root.join(OPENAI).join(kind.file());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&file, &file).unwrap();
        file
    }

    #[test]
    fn unreadable_key_costs_itself_alone() {
        let root = crate::storage::scratch("unreadable");
        let account = Account::new(Data::with_root(&root), crate::wifi::radio::tests::without_networks().online());
        break_key(&root, KeyKind::Brave);
        assert_eq!(account.kept(true).unwrap(), Kept::default(), "two that are not there, and one that cannot be read");
        account.write_key(KeyKind::DeepInfra, "Fake0DeepInfraKey_-9").unwrap();
        assert_eq!(account.kept(true).unwrap(), Kept::default().with(KeyKind::DeepInfra, true));
        account.remove_key(KeyKind::DeepInfra).unwrap();
        break_key(&root, KeyKind::OpenAi);
        break_key(&root, KeyKind::DeepInfra);
        assert!(account.kept(true).is_err(), "none can be read, so nothing is known");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn forget_keeps_month_cost() {
        let root = crate::storage::scratch("forget");
        let account = Account::new(Data::with_root(&root), crate::wifi::radio::tests::without_networks().online());
        let mut ledger = Ledger::default();
        ledger.add(2026, 10, Entry::one(Kind::Auto), 2_000);
        ledger.add(2026, 10, Entry::one(Kind::Rundown), 15_583);
        account.0.data.put(OPENAI, ledger::FILE, ledger.to_text().as_bytes()).unwrap();
        account.forget(&ledger::SIGNAL).unwrap();
        ledger.forget(&ledger::SIGNAL);
        let text = std::fs::read_to_string(root.join(OPENAI).join(ledger::FILE)).unwrap();
        assert_eq!((Ledger::parse(&text), account.ledger().unwrap()), (ledger.clone(), ledger), "kept and held");
        account.forget(&ledger::SIGNAL).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(unusable().forget(&ledger::SIGNAL).is_err(), "no book without a partition");
    }
}
