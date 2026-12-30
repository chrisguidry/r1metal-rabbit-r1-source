//! An answer or a message said, written down into a draft for its exchange or for whom it goes to. What was said is kept until it is written down, so that a failure loses none of it.

use super::screens::View;
use crate::base::text::has_words;
use crate::domain::cause::Cause;
use crate::domain::voice::{Job, Keep, Phase, Query, Voice};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// What was said, and the exchange it answers, or the message it is by whom that goes to.
#[derive(Clone)]
pub struct Recording {
    exchange: String,
    // The one sound is kept and written down, and only one of it is held.
    pub sound: Arc<Vec<u8>>,
    pub seconds: u64,
}

/// What the screens ask besides the button's bids.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chore {
    // Has the recording kept written down again.
    Retry,
    // Lets go of the recording kept.
    LetGo,
}

/// Words said, for the owner to send or to let go.
#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub exchange: String,
    pub words: String,
}

/// A recording that is not written down yet.
#[derive(Clone, PartialEq, Eq)]
pub struct Kept {
    pub exchange: String,
    pub seconds: u64,
}

/// The dictation's report for the main loop.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub phase: Phase,
    /// Words just written down, told once.
    pub draft: Option<Draft>,
    pub kept: Option<Kept>,
}

impl core::fmt::Debug for Report {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Report")
            .field("phase", &self.phase)
            .field("draft", &self.draft.is_some())
            .field("kept", &self.kept.as_ref().map(|kept| kept.seconds))
            .finish()
    }
}

/// The exchange that shows, the one a recording that runs answers, and what came of the last.
#[derive(Default)]
pub struct Dictation {
    shown: Option<String>,
    asked: Option<String>,
    kept: Option<Recording>,
    draft: Option<Draft>,
}

impl Dictation {
    /// Sets the screen that shows, on a device awake or not; true where an answer can be said to the exchange it shows.
    pub fn set_view(&mut self, view: &View, is_awake: bool) -> bool {
        let shown = view.talked_to().filter(|_| is_awake);
        if self.shown.as_deref() != shown {
            self.shown = shown.map(String::from);
        }
        shown.is_some()
    }
}

impl Job for Dictation {
    type Input = Recording;
    type Chore = Chore;
    type Report = Report;
    const KEEP: Keep = Keep::Newest;
    // A recording written down again needs the key as a new one does.
    const IS_KEYED: bool = true;

    fn take_query(&mut self, query: Query) -> Option<Recording> {
        let (Query::Voice { sound, seconds }, Some(exchange)) = (query, self.asked.clone()) else {
            return None;
        };
        // One that waits to be written down for another exchange is not lost to this one: the screens take none before the owner lets go of it.
        if self.kept.as_ref().is_some_and(|kept| kept.exchange != exchange) {
            return None;
        }
        let recording = Recording { exchange, sound: sound.into(), seconds };
        self.kept = Some(recording.clone());
        Some(recording)
    }

    // A recording begins, or is claimed: it answers the exchange that shows now, whichever shows as it ends.
    fn hush(&mut self) -> bool {
        if self.shown.is_some() {
            self.asked.clone_from(&self.shown);
        }
        false
    }

    fn report(&mut self, phase: Phase) -> Report {
        let kept = self.kept.as_ref().map(|kept| Kept { exchange: kept.exchange.clone(), seconds: kept.seconds });
        Report { phase, draft: self.draft.take(), kept }
    }
}

type State = Voice<Dictation>;

impl State {
    /// Runs a chore the screens ask.
    pub fn run_chore(&mut self, chore: Chore) {
        match (chore, self.job.kept.clone()) {
            (Chore::Retry, Some(kept)) if self.job.shown.as_ref() == Some(&kept.exchange) => self.put(kept),
            (Chore::Retry, _) => {}
            (Chore::LetGo, _) => {
                self.job.kept = None;
                self.set_phase(Phase::Idle);
            }
        }
    }

    /// Takes the words of a recording; true if that is news. One without words is kept no longer, as another try hears no more in it.
    pub fn take_words(&mut self, recording: &Recording, words: String) -> bool {
        if self.job.kept.as_ref().is_some_and(|kept| Arc::ptr_eq(&kept.sound, &recording.sound)) {
            self.job.kept = None;
        }
        if !has_words(&words) {
            self.set_phase(Phase::Failed(Cause::NotHeard));
            return true;
        }
        self.job.draft = Some(Draft { exchange: recording.exchange.clone(), words: words.trim().into() });
        self.phase = Phase::Idle;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    // Shows the exchange, or none, as the main loop does each pass.
    fn show(state: &mut State, exchange: Option<&str>) {
        let view = exchange.map_or(View::Inbox, |id| View::Exchange(id.into()));
        let is_wanted = state.job.set_view(&view, true);
        state.set_wanted(is_wanted);
    }

    // A dictation whose owner said something to the exchange `a`.
    fn said() -> State {
        let mut state = State::new(false);
        show(&mut state, Some("a"));
        state.hush();
        state.begin_recording(true, 0);
        state.take_recording(Some((vec![1, 2], 4)));
        state
    }

    fn kept(state: &mut State) -> Option<(String, u64)> {
        state.take_report().kept.map(|kept| (kept.exchange, kept.seconds))
    }

    fn recording(state: &State) -> Recording {
        state.job.kept.clone().unwrap()
    }

    #[test]
    fn said_to_the_exchange_that_shows() {
        let mut dictation = Dictation::default();
        let shown = View::Exchange("a".into());
        assert!(!dictation.set_view(&View::Inbox, true) && dictation.set_view(&shown, true));
        assert!(!dictation.set_view(&shown, false), "a device that goes to sleep listens no more");
        assert!(dictation.set_view(&View::Message("@kay".into()), true), "a new message is said too");
    }

    #[test]
    fn words_become_a_draft() {
        let mut state = said();
        let recording = recording(&state);
        assert!(state.has_inputs() && state.take_words(&recording, " At noon\n".into()));
        let report = state.take_report();
        assert!(report.draft == Some(Draft { exchange: "a".into(), words: "At noon".into() }));
        assert!(report.kept.is_none() && state.take_report().draft.is_none(), "once, and the recording goes");
    }

    #[test]
    fn failure_keeps_the_recording() {
        let mut state = said();
        state.set_phase(Phase::Failed(Cause::NoNetwork));
        show(&mut state, None);
        assert!(!state.has_inputs(), "the screen is left");
        assert_eq!(kept(&mut state), Some(("a".into(), 4)));
        show(&mut state, Some("b"));
        state.run_chore(Chore::Retry);
        assert!(!state.has_inputs(), "it answers another exchange than the one that shows");
        show(&mut state, Some("a"));
        state.run_chore(Chore::Retry);
        assert!(state.has_inputs() && kept(&mut state).is_some(), "kept until its words are there");
        state.run_chore(Chore::LetGo);
        assert_eq!((kept(&mut state), state.take_report().phase), (None, Phase::Idle));
    }

    #[test]
    fn answers_the_exchange_it_was_said_to() {
        let mut state = State::new(false);
        show(&mut state, Some("a"));
        state.hush();
        state.begin_recording(true, 0);
        show(&mut state, Some("b"));
        state.take_recording(Some((vec![1], 2)));
        assert_eq!(kept(&mut state), Some(("a".into(), 2)));
    }

    #[test]
    fn recording_kept_for_another_exchange_is_not_replaced() {
        let mut state = said();
        state.set_phase(Phase::Failed(Cause::NoNetwork));
        show(&mut state, Some("b"));
        state.hush();
        state.begin_recording(true, 0);
        state.take_recording(Some((vec![3], 7)));
        assert_eq!(kept(&mut state), Some(("a".into(), 4)));
        state.run_chore(Chore::LetGo);
        state.begin_recording(true, 0);
        state.take_recording(Some((vec![3], 7)));
        assert_eq!(kept(&mut state), Some(("b".into(), 7)));
    }

    #[test]
    fn late_words_leave_the_newer_recording() {
        let mut state = said();
        let first = recording(&state);
        state.begin_recording(true, 0);
        state.take_recording(Some((vec![3], 7)));
        state.take_words(&first, "First".into());
        assert_eq!(kept(&mut state), Some(("a".into(), 7)));
    }

    #[test]
    fn nothing_heard_is_let_go() {
        let mut state = said();
        let recording = recording(&state);
        state.pick_up(0);
        assert!(state.take_words(&recording, " \n".into()));
        let report = state.take_report();
        assert_eq!((report.phase, report.kept.is_none()), (Phase::Failed(Cause::NotHeard), true));
        assert_eq!(alloc::format!("{report:?}"), "Report { phase: Failed(NotHeard), draft: false, kept: None }");
    }
}
