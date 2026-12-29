//! The words of a recording while it runs, as DeepInfra's streaming model hears them: shown until the transcript is there, and never sent.

use super::price::Price;
use crate::base::code::base64_onto;
use crate::base::json::{text_at, unescape};
use crate::base::resample::Resampler;
use crate::base::text::{has_words, to_one_line};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;

/// Where a session of the streaming model is opened, which hears English alone.
pub const ADDRESS: &str = "wss://api.deepinfra.com/v1/realtime?model=nvidia/Nemo3-ASR-Streaming";
/// How long each wait on the service may take.
pub const TIMEOUT: Duration = Duration::from_secs(5);
const PRICE: Price = Price::Second(16_666_700);
const RATE: u32 = 16_000;
// The sound of one message, and how far ahead of the clock the messages may go: sound that comes much faster than it was made ends the session, and what the opening held up still has to catch up.
const PACKET: Duration = Duration::from_millis(100);
const PACKET_SAMPLES: usize = RATE as usize / 10;
const HEAD_START: usize = 5;
const HASTE: u32 = 2;
// The bytes of the sound that may wait to go out: less than a second of it.
const MOST_UNSENT: usize = 32 * 1_024;
// The bytes of the words shown at most, the newest of them.
const MOST_BYTES: usize = 4_000;
const MOST_CODE: usize = 40;
const SOUND_HEAD: &str = "{\"type\":\"input_audio_buffer.append\",\"audio\":\"";
const SOUND_TAIL: &str = "\"}";
const PARTIAL: &str = "conversation.item.input_audio_transcription.delta";
const FINAL: &str = "conversation.item.input_audio_transcription.completed";
const ERROR: &str = "error";
const END: &str = "session.end";

/// The session's first message: what it is for, and the form of its sound.
pub fn session_start() -> String {
    format!(
        "{{\"type\":\"session.update\",\"session\":{{\"type\":\"transcription\",\"audio\":{{\"input\":{{\"format\":{{\"type\":\"audio/pcm\",\"rate\":{RATE}}}}}}}}}}}"
    )
}

/// The microphone's sound on its way to the service, a message a tenth of a second.
pub struct Uplink {
    resampler: Resampler,
    samples: Vec<i16>,
    bytes: Vec<u8>,
    message: String,
    sent: usize,
}

impl Uplink {
    /// For sound of that rate.
    pub fn new(rate: u32) -> Uplink {
        let resampler = Resampler::new(rate, RATE);
        Uplink { resampler, samples: Vec::new(), bytes: Vec::new(), message: String::new(), sent: 0 }
    }

    pub fn add(&mut self, samples: &[i16]) {
        samples.iter().for_each(|sample| self.resampler.push(*sample, &mut self.samples));
    }

    /// The next message in a session open for `open`; none while its sound is not all there or it would come too fast.
    pub fn next(&mut self, open: Duration) -> Option<&str> {
        let due = (open * HASTE).as_millis() / PACKET.as_millis();
        if self.samples.len() < PACKET_SAMPLES || self.sent as u128 >= due + HEAD_START as u128 {
            return None;
        }
        self.sent += 1;
        self.bytes.clear();
        self.bytes.extend(self.samples.drain(..PACKET_SAMPLES).flat_map(i16::to_le_bytes));
        self.message.clear();
        self.message.push_str(SOUND_HEAD);
        base64_onto(&self.bytes, &mut self.message);
        self.message.push_str(SOUND_TAIL);
        Some(&self.message)
    }

    /// True where the network takes the sound more slowly than it is said, so many bytes of it still waiting to go out: the recording itself, sent once the button is let go, would wait behind them.
    pub const fn is_held_up(unsent: usize) -> bool {
        unsent > MOST_UNSENT
    }

    /// The seconds a session open for `open` is paid for: those it stood, or those of the sound it was sent where that is more.
    pub fn seconds(&self, open: Duration) -> u64 {
        open.max(PACKET * self.sent as u32).as_millis().div_ceil(1_000) as u64
    }
}

/// What so many seconds of a session cost, in millionths of a dollar.
pub fn micros(seconds: u64) -> u64 {
    PRICE.micros(seconds)
}

/// The words heard so far.
#[derive(Default)]
pub struct Words {
    // What is settled, and the utterance that is still open, which each message tells anew.
    settled: String,
    open: String,
}

/// What a message of the service's comes to.
#[derive(PartialEq, Eq, Debug)]
pub enum Heard {
    // There are other words to show.
    Words,
    Nothing,
    // The session is over, for that reason of the service's.
    Over(String),
}

// The end of a text that `most` bytes hold.
fn tail(text: &str, most: usize) -> &str {
    let start = (text.len().saturating_sub(most)..=text.len()).find(|at| text.is_char_boundary(*at));
    &text[start.unwrap_or(text.len())..]
}

impl Words {
    /// Takes a message of the service's.
    pub fn take(&mut self, message: &str) -> Heard {
        let words = |field: &str| text_at(message, &[field]).map(|text| to_one_line(&unescape(text)));
        match text_at(message, &["type"]) {
            Some(PARTIAL) => {
                let Some(open) = words("transcript") else { return Heard::Nothing };
                self.open = tail(&open, MOST_BYTES).into();
            }
            Some(FINAL) => {
                let last = words("transcript").unwrap_or_else(|| self.open.clone());
                self.open.clear();
                let settled = self.joined(&last);
                self.settled = tail(&settled, MOST_BYTES).into();
            }
            Some(ERROR) => {
                let code = text_at(message, &["error", "code"]).unwrap_or(ERROR);
                let is_plain = |sign: &char| sign.is_ascii_alphanumeric() || *sign == '_';
                return Heard::Over(code.chars().filter(is_plain).take(MOST_CODE).collect());
            }
            Some(END) => return Heard::Over(END.into()),
            _ => return Heard::Nothing,
        }
        Heard::Words
    }

    fn joined(&self, last: &str) -> String {
        let parts = [self.settled.as_str(), last];
        parts.into_iter().filter(|part| has_words(part)).collect::<Vec<_>>().join(" ")
    }

    /// The words to show; none while there are none.
    pub fn text(&self) -> Option<String> {
        let text = self.joined(&self.open);
        (!text.is_empty()).then(|| tail(&text, MOST_BYTES).into())
    }
}

/// The log line of a session's end, which tells nothing of what was said.
pub fn to_log_line(seconds: u64, reason: Option<&str>) -> String {
    let reason = reason.map_or_else(String::new, |reason| format!(", ended by the service: {reason}"));
    format!("deepinfra: live words for {seconds} s{reason}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::json::number_at;

    fn partial(text: &str) -> String {
        format!("{{\"type\":\"{PARTIAL}\",\"delta\":\"x\",\"transcript\":\"{text}\"}}")
    }

    fn settled(text: &str) -> String {
        format!("{{\"type\":\"{FINAL}\",\"transcript\":\"{text}\",\"words\":[{{\"word\":\"x\"}}]}}")
    }

    #[test]
    fn words_grow_and_settle() {
        let mut words = Words::default();
        assert_eq!((words.take("{\"type\":\"session.created\"}"), words.text()), (Heard::Nothing, None));
        assert_eq!(words.take(&partial("My cat")), Heard::Words);
        words.take(&partial("My cart is\\nred"));
        assert_eq!(words.text().as_deref(), Some("My cart is red"), "earlier words are heard anew");
        words.take(&settled("My cart is red."));
        assert_eq!(words.text().as_deref(), Some("My cart is red."));
        words.take(&partial("And"));
        assert_eq!(words.text().as_deref(), Some("My cart is red. And"));
        words.take(&settled(" "));
        assert_eq!(words.text().as_deref(), Some("My cart is red."), "an utterance of nothing adds nothing");
    }

    #[test]
    fn hostile_messages_bounded() {
        let mut words = Words::default();
        for message in ["", "{", "[]", "{\"type\":7}", &format!("{{\"type\":\"{PARTIAL}\"}}")] {
            assert_eq!(words.take(message), Heard::Nothing, "{message}");
        }
        for _ in 0..4 {
            words.take(&settled(&"\u{1F600} word ".repeat(2_000)));
            words.take(&partial(&"\u{1F600} word ".repeat(2_000)));
            assert!(words.text().unwrap().len() <= MOST_BYTES);
        }
        let error =
            |code: &str| format!("{{\"type\":\"error\",\"error\":{{\"code\":\"{code}\",\"message\":\"My cat\"}}}}");
        assert_eq!(words.take(&error("audio_backlog")), Heard::Over("audio_backlog".into()));
        assert_eq!(words.take(&error(&"my \\n".repeat(90))), Heard::Over("myn".repeat(90)[..MOST_CODE].into()));
        assert_eq!(words.take("{\"type\":\"session.end\"}"), Heard::Over(END.into()));
    }

    #[test]
    fn sound_sent_no_faster_than_the_service_takes() {
        let mut uplink = Uplink::new(48_000);
        assert_eq!(uplink.next(Duration::ZERO), None, "there is none");
        uplink.add(&[1_000; 48_000 * 3]);
        let mut count = |open: u64| {
            let mut count = 0;
            while uplink.next(Duration::from_millis(open)).is_some() {
                count += 1;
            }
            count
        };
        assert_eq!([0, 0, 100, 1_000].map(&mut count), [HEAD_START, 0, 2, 18], "then twice as fast as it was made");
        assert_eq!(count(60_000), 4, "until it has caught up, but for what the filter holds");
        assert_eq!(uplink.seconds(Duration::from_millis(1_100)), 3, "sound sent is paid for, however fast");
        assert_eq!((uplink.seconds(Duration::from_millis(4_001)), micros(5), micros(0)), (5, 83, 0));
    }

    #[test]
    fn messages_the_service_takes() {
        let start = session_start();
        assert_eq!(number_at::<u32>(&start, &["session", "audio", "input", "format", "rate"]), Some(RATE));
        let mut uplink = Uplink::new(RATE);
        uplink.add(&[0; PACKET_SAMPLES * 2]);
        let message = uplink.next(Duration::ZERO).unwrap();
        assert_eq!(text_at(message, &["type"]), Some("input_audio_buffer.append"));
        assert_eq!(text_at(message, &["audio"]).unwrap().len(), (PACKET_SAMPLES * 2).div_ceil(3) * 4);
    }
}
