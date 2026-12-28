//! State shared by the translator's thread and the main loop.

use crate::base::handoff::Request;
use crate::domain::dialogue::{Dialogue, Turn};
use crate::domain::voice::Phase;
use crate::openai::fault::Ending;
use alloc::string::String;
use alloc::vec::Vec;

/// What a conversation's report brings: its turns from the first that changed since the last.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Remarks {
    /// The session's number.
    pub round: u32,
    /// The place of the first of these turns in the conversation.
    pub first: usize,
    pub turns: Vec<Turn>,
}

/// The translator's report for its screen.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Report {
    /// A session's number and phase.
    pub session: Option<(u32, Phase)>,
    /// Conversations stored.
    pub kept_count: u32,
    /// What changed of the conversation, where it did.
    pub remarks: Option<Remarks>,
    /// The stems of the conversations just stored, for the scribe.
    pub new_stems: Vec<String>,
}

/// State shared by the translator's thread and the main loop.
#[derive(Default)]
pub struct State {
    request: Request<u32>,
    dialogue: Dialogue,
    report: Report,
    // The first turn that changed since the report was taken.
    first_change: Option<usize>,
    is_standing: bool,
    is_closed: bool,
}

impl State {
    /// Sets the number of the session wanted, none for no session; true where that is news for the thread.
    pub fn set_wanted(&mut self, round: Option<u32>) -> bool {
        self.request.claim(round.filter(|_| !self.is_closed))
    }

    /// Wants no session from here on, whatever the main loop asks, for a coming way down.
    pub fn close(&mut self) {
        self.is_closed = true;
        self.set_wanted(None);
    }

    /// The session the thread is to hold next.
    pub fn next_session(&mut self) -> Option<u32> {
        self.request.next_new()
    }

    /// The conversation of the session that runs or ran last.
    pub const fn dialogue(&self) -> &Dialogue {
        &self.dialogue
    }

    /// Begins the session of that number, with a new conversation, connecting; true where that is news for the screen.
    pub fn begin(&mut self, round: u32) -> bool {
        self.request.begin(round);
        (self.dialogue, self.first_change) = (Dialogue::default(), None);
        self.set_session(round, Phase::Connecting)
    }

    /// Notes that the session of that number stands, the model asked to introduce itself; true where that is news.
    pub fn stand(&mut self, round: u32) -> bool {
        self.is_standing = true;
        self.set_session(round, Phase::Listening)
    }

    /// True from a session's standing until its seconds are booked and its words kept.
    pub const fn is_standing(&self) -> bool {
        self.is_standing
    }

    /// Notes how the session of that number ended: one the screen let go of is no failure; true where that is news.
    pub fn end(&mut self, round: u32, ending: &Ending) -> bool {
        self.is_standing = false;
        let phase = Phase::from_ending(ending, self.is_wanted(round));
        self.set_session(round, phase)
    }

    /// True while no session runs on the thread or waits to begin.
    pub const fn is_off(&self) -> bool {
        !self.request.is_busy
    }

    /// True while the screen wants the session of that number.
    pub fn is_wanted(&self, round: u32) -> bool {
        self.request.target == Some(round)
    }

    /// Sets a session's phase for the main loop; true if that is news.
    pub fn set_session(&mut self, round: u32, phase: Phase) -> bool {
        let session = Some((round, phase));
        core::mem::replace(&mut self.report.session, session) != session
    }

    pub fn add_source(&mut self, piece: &str, start_ms: Option<u64>) {
        self.dialogue.add_source(piece, start_ms);
        self.note_change();
    }

    pub fn add_translation(&mut self, piece: &str, sent_ms: u64) {
        self.dialogue.add_translation(piece, sent_ms);
        self.note_change();
    }

    // A piece changes the last turn alone, which an earlier change may have come before.
    fn note_change(&mut self) {
        self.first_change = self.first_change.or(self.dialogue.turns.len().checked_sub(1));
    }

    /// Notes a conversation stored under `stem`.
    pub fn note_kept(&mut self, stem: String) {
        self.report.kept_count += 1;
        self.report.new_stems.push(stem);
    }

    /// Takes the report, with the turns that changed.
    pub fn take_report(&mut self) -> Report {
        let changed = self.request.current.zip(self.first_change.take());
        let remarks =
            changed.map(|(round, first)| Remarks { round, first, turns: self.dialogue.turns[first..].to_vec() });
        Report { remarks, ..core::mem::take(&mut self.report) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_request() {
        let mut state = State::default();
        assert!(state.is_off());
        assert!(state.set_wanted(Some(4)) && !state.set_wanted(Some(4)));
        assert!(!state.is_off() && state.is_wanted(4));
        assert_eq!(state.next_session(), Some(4));
        state.begin(4);
        assert_eq!((state.next_session(), state.is_off()), (None, true));
        assert!(state.set_wanted(None) && state.is_off());
        assert!(state.set_wanted(Some(4)) && !state.is_off() && state.next_session().is_none());
        assert!(state.set_wanted(Some(5)) && state.next_session() == Some(5));
    }

    #[test]
    fn way_down_ends_session() {
        let mut state = State::default();
        state.set_wanted(Some(4));
        state.begin(4);
        assert!(!state.is_standing(), "one that connects has no words to wait for");
        state.stand(4);
        state.close();
        assert!(!state.is_wanted(4) && state.is_standing(), "let go of, and waited for until its words are kept");
        assert!(!state.set_wanted(Some(5)) && state.next_session().is_none(), "no other begins");
        state.end(4, &Ending::Done);
        assert!(!state.is_standing());
    }

    #[test]
    fn released_session_no_failure() {
        use crate::domain::cause::Cause;
        let mut state = State::default();
        state.set_wanted(Some(4));
        assert!(state.is_wanted(4) && !state.is_wanted(5));
        let ending = Ending::Failed(crate::openai::fault::Fault::Temporary("gone".into()));
        assert!(state.end(4, &ending));
        assert_eq!(state.take_report().session, Some((4, Phase::Failed(Cause::SessionFailed))));
        assert!(state.end(5, &ending));
        assert_eq!(state.take_report().session, Some((5, Phase::Idle)), "a session the screen let go of");
    }

    #[test]
    fn session_phases() {
        let mut state = State::default();
        assert!(state.begin(7) && !state.set_session(7, Phase::Connecting), "connecting from its beginning");
        assert!(state.stand(7) && !state.stand(7), "listening once the model is asked to introduce itself");
        assert_eq!(state.take_report().session, Some((7, Phase::Listening)));
    }

    #[test]
    fn session_report() {
        let mut state = State::default();
        state.begin(7);
        assert!(state.set_session(7, Phase::Listening) && !state.set_session(7, Phase::Listening));
        state.add_source("Wo ist ", Some(10));
        state.add_translation("Where is", 20);
        state.note_kept("t".into());
        assert_eq!(
            state.take_report(),
            Report {
                session: Some((7, Phase::Listening)),
                kept_count: 1,
                remarks: Some(Remarks { round: 7, first: 0, turns: state.dialogue.turns.clone() }),
                new_stems: alloc::vec![String::from("t")]
            }
        );
        assert_eq!(state.take_report(), Report::default());
        assert!(state.dialogue.has_speech());
        state.begin(8);
        assert!(state.dialogue.turns.is_empty());
    }

    #[test]
    fn remarks_from_first_change() {
        let mut state = State::default();
        state.begin(7);
        let changed = |state: &mut State| state.take_report().remarks.map(|remarks| (remarks.first, remarks.turns));
        let turn = |source: &str, translation: &str| Turn { source: source.into(), translation: translation.into() };
        state.add_source("Wo ist ", Some(10));
        assert_eq!(changed(&mut state), Some((0, alloc::vec![turn("Wo ist ", "")])));
        state.add_translation("Where is", 20);
        assert_eq!(changed(&mut state), Some((0, alloc::vec![turn("Wo ist ", "Where is")])), "the turn that grew");
        state.add_source("Danke", Some(30));
        assert_eq!(changed(&mut state), Some((1, alloc::vec![turn("Danke", "")])), "a new one alone");
        state.add_translation("Thanks", 40);
        state.add_source("Bitte", Some(50));
        assert_eq!(
            changed(&mut state),
            Some((1, alloc::vec![turn("Danke", "Thanks"), turn("Bitte", "")])),
            "from the first of two that changed since the last report"
        );
        assert_eq!(changed(&mut state), None);
    }
}
