//! The state every thread that asks a service shares.

use super::background::Jobs;
use super::brave::Pace;
use super::deepinfra::choices::{Choices, Chosen, Slot};
use super::deepinfra::failure::has_stand_in;
use super::fault::Fault;
use super::ledger::Ledger;
use super::models::{Task, Thinking, transcriber};
use super::money::MICROS_PER_DOLLAR;
use super::provider::{Job, KeyKind, Provider, provider_of};
use crate::base::handoff::Loan;
use alloc::string::String;
use alloc::vec::Vec;

/// What the owner has set for asking the services: the provider, the model and effort of each use, the most a month may cost, in dollars, and of DeepInfra whether what is said shows as it is said, and whether names it misheard are put right, which costs a message half a second.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Terms {
    pub provider: Provider,
    pub models: [Thinking; Task::ALL.len()],
    pub limit: Option<u16>,
    pub has_live_words: bool,
    pub puts_names_right: bool,
}

impl Default for Terms {
    fn default() -> Terms {
        Terms {
            provider: Provider::OpenAi,
            models: [Thinking::STANDARD; Task::ALL.len()],
            limit: None,
            has_live_words: true,
            puts_names_right: false,
        }
    }
}

impl Terms {
    pub const fn thinking(&self, task: Task) -> Thinking {
        self.models[task as usize]
    }

    /// True where a month's cost is limited, so that the ledger is to be read before work is paid for anew.
    pub const fn is_limited(&self) -> bool {
        self.limit.is_some()
    }

    /// Whether work paid for anew may be asked for in that month, as the ledger has it.
    pub fn check_limit(&self, ledger: &Ledger, year: u32, month: u8) -> Result<(), Fault> {
        let limit = self.limit.map(|dollars| u64::from(dollars) * MICROS_PER_DOLLAR);
        match limit {
            Some(limit) if !ledger.is_within(year, month, limit) => Err(Fault::Limit),
            _ => Ok(()),
        }
    }
}

/// The pending background jobs, the ledger, the stored keys a service refused, the owner's terms and models at DeepInfra, and the pace of the searches.
#[derive(Default)]
pub struct State {
    pub jobs: Jobs,
    /// None where the file is unread; out while a thread changes and writes it.
    pub ledger: Loan<Option<Ledger>>,
    is_refused: [bool; KeyKind::ALL.len()],
    pub terms: Terms,
    pub choices: Choices,
    pub search: Pace,
    withdrawn: Vec<(Slot, String)>,
}

impl State {
    /// Notes whether a service said it does not know the stored key of that kind.
    pub const fn note_refused(&mut self, kind: KeyKind, is_unknown: bool) {
        self.is_refused[kind as usize] |= is_unknown;
    }

    /// The kind of a stored key a service said so of, each told once.
    pub fn take_refused(&mut self) -> Option<KeyKind> {
        KeyKind::ALL.into_iter().find(|kind| core::mem::take(&mut self.is_refused[*kind as usize]))
    }

    /// Lets a model go that the service has no more, where the slot still has it, so that the next question takes the default; the default itself stays, and nobody is told.
    pub fn withdraw(&mut self, slot: Slot, name: &str) {
        if self.choices.chosen(slot).name != name {
            return;
        }
        if has_stand_in(slot, name) {
            self.choices.withdraw(slot, None);
            self.withdrawn.push((slot, String::from(name)));
        } else {
            // As the device knows it, not as the owner's list had it: by that whoever asks next tells that there is no other.
            self.choices.choose(slot, Chosen::standard(slot));
        }
    }

    /// A model let go and its slot, each told once.
    pub fn take_withdrawn(&mut self) -> Option<(Slot, String)> {
        self.withdrawn.pop()
    }

    /// The model that transcribes what is recorded.
    pub fn transcriber(&self) -> String {
        match provider_of(self.terms.provider, Job::Transcription) {
            Provider::OpenAi => String::from(transcriber::MODEL),
            Provider::DeepInfra => self.choices.chosen(Slot::Transcription).name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::ledger::{Entry, Kind};
    use crate::openai::models::{Effort, Model};

    #[test]
    fn ledger_loan() {
        let mut state = State::default();
        assert_eq!(state.ledger.take(), Some(None), "unread");
        assert_eq!(state.ledger.take(), None, "out");
        state.ledger.give(None);
        assert_eq!(state.ledger.take(), Some(None), "still unread");
        state.ledger.give(Some(Ledger::default()));
        assert_eq!(state.ledger.take(), Some(Some(Ledger::default())));
    }

    #[test]
    fn limit_of_month() {
        let mut ledger = Ledger::default();
        ledger.add(2026, 10, Entry::one(Kind::Rundown), 2_000_000);
        let terms = |limit| Terms { limit, ..Terms::default() };
        assert!(!terms(None).is_limited() && terms(Some(1)).is_limited());
        assert_eq!(
            [None, Some(1), Some(2), Some(3)].map(|limit| terms(limit).check_limit(&ledger, 2026, 10)),
            [Ok(()), Err(Fault::Limit), Err(Fault::Limit), Ok(())],
            "two dollars spent: no limit and three let work through, one and two do not"
        );
        assert_eq!(terms(Some(1)).check_limit(&ledger, 2026, 11), Ok(()), "a new month begins at nothing");
    }

    #[test]
    fn refusal_names_its_key() {
        let mut state = State::default();
        state.note_refused(KeyKind::OpenAi, false);
        assert_eq!(state.take_refused(), None, "a service that knows the key refuses none");
        state.note_refused(KeyKind::Brave, true);
        state.note_refused(KeyKind::DeepInfra, true);
        state.note_refused(KeyKind::DeepInfra, false);
        assert_eq!(
            [state.take_refused(), state.take_refused(), state.take_refused()],
            [Some(KeyKind::DeepInfra), Some(KeyKind::Brave), None],
            "each once"
        );
    }

    #[test]
    fn model_withdrawn_once() {
        let mut state = State::default();
        let name = state.choices.chosen(Slot::Voice).name;
        state.withdraw(Slot::Voice, "example/Other-1");
        assert_eq!(state.take_withdrawn(), None, "a model the slot no longer has is let go already");
        let gone = Chosen { name: "example/Gone-1".into(), ..Chosen::standard(Slot::Voice) };
        state.choices.choose(Slot::Voice, gone);
        state.withdraw(Slot::Voice, "example/Gone-1");
        state.withdraw(Slot::Voice, "example/Gone-1");
        assert_eq!(state.choices.chosen(Slot::Voice).name, name, "the default takes its place at once");
        assert_eq!(state.take_withdrawn(), Some((Slot::Voice, "example/Gone-1".into())));
        assert_eq!(state.take_withdrawn(), None);
    }

    #[test]
    fn default_that_is_gone_told_nobody() {
        for slot in [Slot::Voice, Slot::Picture] {
            let mut state = State::default();
            let standard = Chosen::standard(slot);
            state.withdraw(slot, &standard.name);
            assert_eq!(
                (state.take_withdrawn(), state.choices.withdrawn(slot)),
                (None, None),
                "nothing takes its place"
            );
            state.choices.choose(slot, Chosen { context: 7, ..standard.clone() });
            state.withdraw(slot, &standard.name);
            assert_eq!(
                (state.take_withdrawn(), state.choices.withdrawn(slot)),
                (None, None),
                "nor where it was chosen"
            );
            assert_eq!(state.choices.chosen(slot), standard, "which the device then has its own word of");
        }
    }

    #[test]
    fn transcriber_of_the_provider() {
        let mut state = State::default();
        assert_eq!(state.transcriber(), transcriber::MODEL);
        state.terms.provider = Provider::DeepInfra;
        assert_eq!(state.transcriber(), "Qwen/Qwen3-ASR-0.6B");
    }

    #[test]
    fn thinking_of_task() {
        let mut terms = Terms::default();
        terms.models[Task::News as usize] = Thinking::new(Model::Astra, Effort::High);
        assert_eq!(
            (terms.thinking(Task::News).model(), terms.thinking(Task::Auto), terms.thinking(Task::Chat)),
            (Model::Astra, Thinking::STANDARD, Thinking::STANDARD)
        );
    }
}
