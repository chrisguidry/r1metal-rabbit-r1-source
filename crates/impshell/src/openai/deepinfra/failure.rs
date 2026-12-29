use super::super::Account;
use crate::log;
use r1_funcore::openai::deepinfra::choices::{Chosen, Slot};
use r1_funcore::openai::deepinfra::failure::{Chances, Failure, Next};
use r1_funcore::openai::fault::Fault;

impl Account {
    // Makes ready for the next asking after one of the slot's model failed, that model let go of where the service has it no more and another can take its place; or gives up.
    pub(super) fn go_on(
        &self,
        (slot, chosen): (Slot, &Chosen),
        chances: &mut Chances,
        failure: Failure,
    ) -> Result<(), Fault> {
        match chances.take(&chosen.name, failure) {
            Next::Again(line) => log!("{line}"),
            Next::Withdraw => self.withdraw(slot, &chosen.name),
            Next::GiveUp(fault) => return Err(fault),
        }
        Ok(())
    }
}

#[cfg(test)]
pub(in crate::openai) mod tests {
    use super::*;
    use crate::storage::Data;
    use crate::sys::lock;
    use crate::wifi::radio::tests::without_networks;
    use r1_funcore::openai::account::Terms;
    use r1_funcore::openai::ledger::Ledger;
    use r1_funcore::openai::provider::{KeyKind, Provider};
    use std::path::PathBuf;

    // An account on a partition of its own, for which DeepInfra does the work, with a key.
    pub(in crate::openai) fn account(test: &str) -> (Account, PathBuf) {
        let root = crate::storage::scratch(test);
        let account = Account::new(Data::with_root(&root), without_networks().online());
        account.write_key(KeyKind::DeepInfra, "Fake0Fake0Fake0Fake0Fake0Fake0Fa").unwrap();
        account.set_terms(Terms { provider: Provider::DeepInfra, ..Terms::default() });
        (account, root)
    }

    // Has the owner's model of that name in the slot, else as the default.
    pub(in crate::openai) fn choose(account: &Account, slot: Slot, name: &str) -> Chosen {
        let chosen = Chosen { name: name.into(), ..account.chosen(slot) };
        lock(&account.0.state).choices.choose(slot, chosen.clone());
        chosen
    }

    pub(in crate::openai) fn answer(status: &str, body: &[u8]) -> Vec<u8> {
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", body.len());
        [head.as_bytes(), body].concat()
    }

    pub(in crate::openai) fn inference_error() -> Vec<u8> {
        answer("500 Internal Server Error", br#"{"detail":"inference error"}"#)
    }

    pub(in crate::openai) fn no_model() -> Vec<u8> {
        answer("404 Not Found", br#"{"error":{"code":"model_not_found","message":"No such model."}}"#)
    }

    // The ledger with what `book` adds in the month the clock tells.
    pub(in crate::openai) fn ledger(book: impl FnOnce(&mut Ledger, u32, u8)) -> Ledger {
        let now = r1_funcore::base::time::Moment::from_seconds(crate::clock::local());
        let mut ledger = Ledger::default();
        ledger.note_provider(Provider::DeepInfra);
        book(&mut ledger, now.year, now.month);
        ledger
    }

    #[test]
    fn gone_model_gives_way_once() {
        let (account, root) = account("failure");
        let small = choose(&account, Slot::Transcription, "example/Ear-1");
        let gone = || Failure::Gone(Fault::Refused("gone".into()));
        let mut chances = Chances::new(Slot::Transcription);
        assert_eq!(account.go_on((Slot::Transcription, &small), &mut chances, gone()), Ok(()));
        let standard = account.chosen(Slot::Transcription);
        assert_ne!(standard.name, small.name, "the default takes its place at once");
        assert_eq!(account.take_withdrawn(), Some((Slot::Transcription, small.name)), "and the owner is told");
        for mut chances in [chances, Chances::new(Slot::Transcription)] {
            let result = account.go_on((Slot::Transcription, &standard), &mut chances, gone());
            assert_eq!(result, Err(Fault::Refused("gone".into())), "with nothing in its place the work ends");
            assert_eq!(account.take_withdrawn(), None, "and nobody is told that it goes, as it stays");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
