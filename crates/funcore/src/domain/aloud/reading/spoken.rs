//! A reading whose passages come each as an answer of bare samples, at a price known as they are asked for.

use super::{InFlight, MessageOutcome, Reading};
use crate::base::text::words;
use crate::codec::http::{OK, SERVER_ERRORS};
use crate::openai::deepinfra::speech::{Piece, part_at};
use crate::openai::fault::Fault;
use crate::openai::provider::Provider;
use alloc::format;
use alloc::string::String;
use core::time::Duration;

const NO_SOUND: &str = "no sound in the answer";
const WITHDRAWN_LINE: &str = "aloud: the voice's model is gone: the default is asked for the passage";

impl Reading {
    /// Notes that the next passage was asked for at `now`, which is paid for unless the service refuses it.
    pub fn mark_paid(&mut self, now: Duration, micros: u64) {
        self.in_flight = Some(InFlight { asked_at: now, micros: Some(micros), ..InFlight::default() });
        self.last_word_at = now;
    }

    /// Notes a connection made for the next passage in a stay that stood, which took `duration`.
    pub fn mark_renewed(&mut self, duration: Duration) {
        self.pace.add_renewal(duration);
        self.is_renewal_due = false;
    }

    /// The words of the next passage that one request asks for.
    pub fn next_part(&self) -> &str {
        self.part().0
    }

    // That part, and where in its passage the next begins.
    fn part(&self) -> (&str, usize) {
        part_at(self.next_passage().1, self.part_start)
    }

    /// Takes what came at `now` of the passage on its way, with the log line.
    pub fn take_piece(&mut self, piece: Piece, now: Duration) -> (MessageOutcome, Option<String>) {
        self.downlink.clear_voice();
        self.is_renewal_due |= piece.is_last();
        match piece {
            Piece::Sound(bytes) => (self.take_sound(&bytes, now), None),
            Piece::End => self.end_sound(),
            Piece::Refused(status, refusal) => {
                if status == OK {
                    // It was made, though not as the reader plays it.
                    self.micros = self.micros.saturating_add(self.price_in_flight());
                }
                self.in_flight = None;
                let fault = Fault::from_refusal(Some(status), &refusal);
                if SERVER_ERRORS.contains(&status) { self.ask_once_more(fault) } else { self.fail(fault) }
            }
            // Its first words would be heard twice.
            Piece::Broken(fault) if self.has_voice_in_flight() || fault.is_permanent() => self.fail(fault),
            Piece::Broken(fault) => {
                // The service may have made the sound that was lost with the connection.
                self.micros = self.micros.saturating_add(self.price_in_flight());
                self.in_flight = None;
                self.ask_once_more(fault)
            }
            Piece::Withdrawn => {
                self.in_flight = None;
                (MessageOutcome::Nothing, Some(String::from(WITHDRAWN_LINE)))
            }
            Piece::Idle => (MessageOutcome::Nothing, None),
        }
    }

    fn has_voice_in_flight(&self) -> bool {
        self.in_flight.as_ref().is_some_and(|flight| flight.has_begun)
    }

    // Leaves the part, none of which was heard, to be asked for a second time, unless this was that.
    fn ask_once_more(&mut self, fault: Fault) -> (MessageOutcome, Option<String>) {
        if core::mem::replace(&mut self.is_repeated, true) {
            return self.fail(fault);
        }
        let (number, count) = (self.next_index + 1, self.passages.len());
        let line = format!("aloud: passage {number} of {count}: {fault}: it is asked for once more");
        (MessageOutcome::Nothing, Some(line))
    }

    fn fail(&self, fault: Fault) -> (MessageOutcome, Option<String>) {
        let line = format!("aloud: passage {} of {}: {fault}", self.next_index + 1, self.passages.len());
        (MessageOutcome::Failed(fault), Some(line))
    }

    fn take_sound(&mut self, bytes: &[u8], now: Duration) -> MessageOutcome {
        self.last_word_at = now;
        let Some(flight) = &mut self.in_flight else {
            return MessageOutcome::Nothing;
        };
        let mut bytes = flight.half.take().into_iter().chain(bytes.iter().copied()).peekable();
        let half = &mut flight.half;
        self.downlink.take_samples(core::iter::from_fn(|| {
            let low = bytes.next()?;
            let high = bytes.next();
            if high.is_none() {
                *half = Some(low);
            }
            Some(i16::from_le_bytes([low, high?]))
        }));
        if self.downlink.voice().is_empty() { MessageOutcome::Nothing } else { self.count_voice(now) }
    }

    // Passes over what DeepInfra's voices would say nothing of, such as a lone emoji.
    pub(super) fn pass_over_wordless(&mut self) {
        while self.provider == Provider::DeepInfra && !self.is_in_flight() && self.has_more() {
            let (part, next_start) = self.part();
            if words(part).next().is_some() {
                return;
            }
            self.end_part(next_start);
        }
    }

    // Goes on to the part that begins there, or to the next passage where none does.
    fn end_part(&mut self, next_start: usize) {
        if next_start < self.next_passage().1.len() {
            (self.part_start, self.is_repeated) = (next_start, false);
        } else {
            self.end_passage();
        }
    }

    // The part's sound is whole.
    fn end_sound(&mut self) -> (MessageOutcome, Option<String>) {
        let micros = self.price_in_flight();
        let Some(flight) = self.in_flight.take() else {
            return (MessageOutcome::Nothing, None);
        };
        self.micros = self.micros.saturating_add(micros);
        let (part, next_start) = self.part();
        if !flight.has_begun {
            return self.fail(Fault::Refused(NO_SOUND.into()));
        }
        let line = self.to_passage_line(&flight, part, &format!("{micros} millionths of a dollar"));
        self.end_part(next_start);
        (MessageOutcome::Done, Some(line))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{SessionStats, Step};
    use super::*;
    use crate::domain::aloud::reading::Lane;
    use crate::openai::fault::Ending;
    use crate::openai::refusal::Refusal;
    use alloc::vec::Vec;

    fn ms(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    fn reading_of(passages: &[&str]) -> Reading {
        let passages = passages.iter().map(|passage| String::from(*passage)).collect();
        Reading::new(passages, false, Duration::ZERO).read_by(Provider::DeepInfra)
    }

    fn booked(reading: &Reading) -> Option<u64> {
        reading.finish(1, ms(1), (0, 0), &SessionStats::default()).1
    }

    #[test]
    fn answer_without_sound_ends_the_reading() {
        let mut reading = reading_of(&["Eins.", "Zwei."]);
        reading.mark_paid(ms(0), 5);
        let (outcome, line) = reading.take_piece(Piece::End, ms(1));
        assert_eq!(line.as_deref(), Some("aloud: passage 1 of 2: refused: no sound in the answer"));
        assert_eq!(outcome.into_ending(), Some(Ending::Failed(Fault::Refused(NO_SOUND.into()))));
        assert_eq!((reading.next_passage(), reading.heard_count(u64::MAX)), ((0, "Eins."), 0), "it was not heard");
        assert!(!reading.is_in_flight());
    }

    // The next step of a pass in a stay that stands, with that much voice left to play.
    fn step_with(reading: &mut Reading, voice_left: Duration) -> Step {
        let mut lane = Lane::default();
        lane.add_voice(&alloc::vec![0; 48 * voice_left.as_millis() as usize]);
        reading.begin_pass(Some(false), &mut lane);
        reading.next_step(true, true, ms(0))
    }

    #[test]
    fn what_has_no_word_is_not_asked_for() {
        let long = format!("{}. • • •", "a".repeat(999));
        let mut reading = reading_of(&["👍", "***", &long, "Zwei.", "👍"]);
        assert_eq!((step_with(&mut reading, ms(0)), reading.next_part()), (Step::Ask, &long[..1_000]));
        reading.mark_paid(ms(0), 5);
        reading.take_piece(Piece::Sound([0; 4].into()), ms(1));
        reading.take_piece(Piece::End, ms(2));
        assert_eq!((step_with(&mut reading, ms(0)), reading.next_part()), (Step::Ask, "Zwei."));
        assert_eq!(reading.heard_count(8), 3, "what says nothing is heard with what stands before it");
        reading.mark_paid(ms(3), 5);
        reading.take_piece(Piece::Sound([0; 4].into()), ms(4));
        reading.take_piece(Piece::End, ms(5));
        reading.begin_pass(Some(false), &mut Lane::default());
        assert_eq!(reading.next_step(false, true, ms(6)), Step::End(Ending::Done));
        let mut mute = reading_of(&["👍"]);
        mute.begin_pass(Some(false), &mut Lane::default());
        assert_eq!(mute.next_step(false, false, ms(0)), Step::End(Ending::Done), "nothing even connects for it");
        let mut openai = reading_of(&["👍"]).read_by(Provider::OpenAi);
        openai.begin_pass(Some(false), &mut Lane::default());
        assert_eq!(openai.next_passage(), (0, "👍"), "OpenAI's voice is asked for it as ever");
    }

    #[test]
    fn next_passage_asked_for_in_time_to_connect() {
        let mut reading = reading_of(&["Eins."; 9]);
        for _ in 0..5 {
            reading.mark_paid(ms(0), 5);
            reading.take_piece(Piece::Sound([0; 4].into()), ms(400));
            reading.take_piece(Piece::End, ms(500));
        }
        assert_eq!(step_with(&mut reading, ms(3_000)), Step::Ask, "2424 ms to connect and twice 400 for the voice");
        reading.mark_renewed(ms(300));
        assert_eq!(step_with(&mut reading, ms(3_000)), Step::Wait(Some(ms(2_200))), "it stands ready");
        reading.take_piece(Piece::Idle, ms(600));
        reading.mark_renewed(ms(5_000));
        reading.take_piece(Piece::Idle, ms(700));
        assert_eq!(step_with(&mut reading, ms(5_700)), Step::Ask, "as slow as the slowest");
    }

    #[test]
    fn unplayable_answer_is_paid_for() {
        let mut reading = reading_of(&["Eins."]);
        reading.mark_paid(ms(0), 5);
        assert!(reading.take_piece(unwell(200), ms(1)).0.into_ending().is_some());
        assert_eq!(booked(&reading), Some(5), "the service made it");
    }

    #[test]
    fn passage_finished_otherwise_leaves_no_part() {
        let long = format!("{}. Ende.", "a".repeat(999));
        let mut reading = reading_of(&[&long, "Zwei."]);
        reading.mark_paid(ms(0), 5);
        reading.take_piece(Piece::Sound([0; 4].into()), ms(1));
        reading.take_piece(Piece::End, ms(2));
        assert_eq!(reading.next_part(), "Ende.");
        reading.mark_asked(ms(3));
        reading.take_message(Some(r#"{"type":"response.done","response":{}}"#), ms(4), true);
        assert_eq!(reading.next_part(), "Zwei.");
    }

    #[test]
    fn odd_byte_carried() {
        let sound = [1i16, -2, 300, -400].map(i16::to_le_bytes).concat();
        let read_by = |size: usize| {
            let mut reading = reading_of(&["Eins."]);
            reading.mark_paid(ms(0), 5);
            let mut voice = Vec::new();
            for bytes in sound.chunks(size) {
                reading.take_piece(Piece::Sound(bytes.to_vec()), ms(1));
                voice.extend_from_slice(reading.voice());
            }
            voice
        };
        assert_eq!(read_by(8).len(), 8, "two samples of the card's for each of the model's");
        assert_eq!((read_by(1), read_by(3), read_by(5)), (read_by(8), read_by(8), read_by(8)));
    }

    #[test]
    fn half_a_sample_begins_nothing() {
        let mut reading = reading_of(&["Eins.", "Zwei."]);
        reading.mark_paid(ms(0), 5);
        assert_eq!(reading.take_piece(Piece::Sound([7].into()), ms(1)).0, MessageOutcome::Nothing);
        assert_eq!(reading.take_piece(Piece::Sound([0, 9].into()), ms(2)).0, MessageOutcome::Began);
        assert_eq!(reading.take_piece(Piece::End, ms(3)).0, MessageOutcome::Done);
        reading.mark_paid(ms(4), 5);
        reading.take_piece(Piece::Sound([7, 0].into()), ms(5));
        assert_eq!(reading.voice().len(), 2, "a byte left over is none of the next passage's");
    }

    #[test]
    fn sound_of_two_passages() {
        let mut reading = reading_of(&["Eins.", "Zwei."]);
        reading.mark_paid(ms(100), 5);
        assert_eq!(reading.take_piece(Piece::Sound([0; 4].into()), ms(900)).0, MessageOutcome::Began);
        assert_eq!(reading.take_piece(Piece::Sound([0; 4].into()), ms(950)).0, MessageOutcome::Nothing);
        let (outcome, line) = reading.take_piece(Piece::End, ms(960));
        assert_eq!(outcome, MessageOutcome::Done);
        assert_eq!(
            line.as_deref(),
            Some("aloud: passage 1 of 2: 5 characters, its voice began after 800 ms, 5 millionths of a dollar")
        );
        assert!(reading.voice().is_empty(), "nothing is played twice");
        reading.mark_paid(ms(1_000), 6);
        reading.take_piece(Piece::Sound([0; 2].into()), ms(1_100));
        reading.take_piece(Piece::End, ms(1_200));
        assert_eq!([7, 8, 9, 10].map(|played| reading.heard_count(played)), [0, 1, 1, 2]);
        assert_eq!(booked(&reading), Some(11));
        reading.begin_pass(Some(false), &mut Lane::default());
        assert_eq!(reading.next_step(false, false, ms(1_300)), Step::End(Ending::Done));
    }

    #[test]
    fn stopped_reading_owes_nothing() {
        let mut reading = reading_of(&["Eins."]);
        reading.mark_paid(ms(0), 5);
        assert!(!reading.should_settle(), "what it costs is known");
        assert_eq!(booked(&reading), Some(5), "and booked, for the service was asked for all of it");
    }

    #[test]
    fn refused_passage_costs_nothing() {
        let mut reading = reading_of(&["Eins."]);
        reading.mark_paid(ms(0), 5);
        let refusal = Refusal { code: "x".into(), message: "No.".into() };
        let (outcome, line) = reading.take_piece(Piece::Refused(400, refusal), ms(1));
        assert_eq!(line.as_deref(), Some("aloud: passage 1 of 1: refused: status 400, x: No."));
        assert_eq!(outcome.into_ending(), Some(Ending::Failed(Fault::Refused("status 400, x: No.".into()))));
        assert_eq!(booked(&reading), None);
    }

    fn unwell(status: u16) -> Piece {
        Piece::Refused(status, Refusal { code: "x".into(), message: "No.".into() })
    }

    #[test]
    fn unwell_service_asked_once_more() {
        let mut reading = reading_of(&["Eins.", "Zwei."]);
        reading.mark_paid(ms(0), 5);
        let (outcome, line) = reading.take_piece(unwell(500), ms(1));
        assert_eq!(outcome.into_ending(), None);
        assert_eq!(
            line.as_deref(),
            Some("aloud: passage 1 of 2: status 500, x: No.: it is asked for once more"),
            "the log tells of both"
        );
        reading.begin_pass(Some(false), &mut Lane::default());
        assert_eq!((reading.next_step(false, true, ms(1)), reading.next_part()), (Step::Ask, "Eins."));
        assert_eq!(booked(&reading), None, "what was refused is not paid for");
        reading.mark_paid(ms(2), 5);
        reading.take_piece(Piece::Sound([0; 4].into()), ms(3));
        reading.take_piece(Piece::End, ms(4));
        assert_eq!((booked(&reading), reading.next_part()), (Some(5), "Zwei."));
        reading.mark_paid(ms(5), 6);
        assert_eq!(reading.take_piece(unwell(503), ms(6)).0.into_ending(), None, "each passage has its second chance");
        reading.mark_paid(ms(7), 6);
        let ending = reading.take_piece(unwell(503), ms(8)).0.into_ending();
        assert_eq!(ending, Some(Ending::Failed(Fault::Temporary("status 503, x: No.".into()))), "and no third");
        assert_eq!(booked(&reading), Some(5));
    }

    #[test]
    fn connection_broken_before_its_sound_asked_once_more() {
        let broken = || Piece::Broken(Fault::Temporary("reset".into()));
        let mut reading = reading_of(&["Eins."]);
        assert_eq!(reading.take_piece(broken(), ms(0)).0.into_ending(), None, "as it was asked for");
        assert_eq!(booked(&reading), None);
        reading.mark_paid(ms(1), 5);
        assert!(reading.take_piece(broken(), ms(2)).0.into_ending().is_some(), "the second");
        let mut reading = reading_of(&["Eins."]);
        reading.mark_paid(ms(0), 5);
        assert_eq!(reading.take_piece(broken(), ms(1)).0.into_ending(), None, "as its sound was awaited");
        assert!(!reading.is_in_flight());
        assert_eq!(booked(&reading), Some(5), "the service may have made it");
    }

    #[test]
    fn only_what_may_go_well_asked_once_more() {
        let endless = Piece::Broken(Fault::Refused("endless".into()));
        for piece in [unwell(429), unwell(404), unwell(200), endless] {
            let mut reading = reading_of(&["Eins."]);
            reading.mark_paid(ms(0), 5);
            assert!(reading.take_piece(piece.clone(), ms(1)).0.into_ending().is_some(), "{piece:?}");
        }
    }

    #[test]
    fn passage_read_in_parts() {
        let long = format!("{}. Ende.", "a".repeat(999));
        let mut reading = reading_of(&[&long, "Zwei."]);
        let mut heard = Vec::new();
        for words in [&long[..1_000], "Ende.", "Zwei."] {
            reading.begin_pass(Some(false), &mut Lane::default());
            assert_eq!((reading.next_step(false, true, ms(1)), reading.next_part()), (Step::Ask, words));
            reading.mark_paid(ms(1), 5);
            assert_eq!(reading.take_piece(unwell(500), ms(2)).0.into_ending(), None, "each part has its second chance");
            assert_eq!(reading.next_part(), words, "from where it began");
            reading.mark_paid(ms(3), 5);
            reading.take_piece(Piece::Sound([0; 4].into()), ms(4));
            let line = reading.take_piece(Piece::End, ms(5)).1.unwrap();
            assert!(line.contains(&format!(": {} characters", words.len())), "{line}");
            heard.push(reading.heard_count(u64::MAX));
        }
        assert_eq!(heard, [0, 1, 2], "a passage is heard with its last part");
        assert_eq!((reading.heard_count(7), reading.heard_count(8), booked(&reading)), (0, 1, Some(15)));
        reading.begin_pass(Some(false), &mut Lane::default());
        assert_eq!(reading.next_step(false, false, ms(6)), Step::End(Ending::Done));
    }

    #[test]
    fn broken_answer_ends_the_reading() {
        let mut reading = reading_of(&["Eins."]);
        reading.mark_paid(ms(0), 5);
        reading.take_piece(Piece::Sound([0; 4].into()), ms(1));
        let fault = Fault::Temporary("gone".into());
        let (outcome, _) = reading.take_piece(Piece::Broken(fault.clone()), ms(2));
        assert_eq!(outcome.into_ending(), Some(Ending::Failed(fault)));
        assert_eq!((booked(&reading), reading.heard_count(u64::MAX)), (Some(5), 0));
    }

    #[test]
    fn silent_service_ends_the_reading() {
        let mut reading = reading_of(&["Eins."]);
        reading.mark_paid(ms(0), 5);
        reading.take_piece(Piece::Sound([0; 4].into()), ms(1_000));
        assert_eq!(reading.check_stall(ms(10_999)), None);
        assert_eq!(reading.check_stall(ms(11_000)).map(|(ending, _)| ending), Some(Ending::Timeout));
    }

    #[test]
    fn passage_asked_anew_of_the_default() {
        let mut reading = reading_of(&["Eins."]);
        reading.mark_paid(ms(0), 5);
        assert_eq!(reading.take_piece(Piece::Withdrawn, ms(1)).0.into_ending(), None);
        reading.begin_pass(Some(false), &mut Lane::default());
        assert_eq!(reading.next_step(false, true, ms(1)), Step::Ask);
        assert_eq!((reading.next_passage(), booked(&reading)), ((0, "Eins."), None));
    }
}
