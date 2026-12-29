//! Texts read aloud at DeepInfra: a request for each passage, whose answer is its sound, bare samples as the model makes them.

use super::choices::Chosen;
use crate::base::json::escape;
use crate::base::language::Language;
use crate::base::text::{is_sentence_end, to_one_line};
use crate::codec::http::{BAD_CHUNKS, Framing, Head, NO_BODY_END, OK, POST};
use crate::openai::fault::Fault;
use crate::openai::models::reader::RATE;
use crate::openai::refusal::{Refusal, parse_refusal_bytes};
use crate::openai::request::check_length;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The kind of the sound asked for: samples of 16 bits, the low byte first, of one channel at the reader's rate.
pub const SOUND: &str = "audio/pcm";
const VOICED_MODEL: &str = "hexgrad/Kokoro-82M";
const VOICE: &str = "af_heart";
// The model that takes how it is to speak in brackets before the words, and says nothing of it; any other would read it out.
const DIRECTED_MODEL: &str = "inworld-ai/realtime-tts-2";
const MOST_TONE: usize = 60;
/// What stands before and behind the tone in the task of a voice that has one.
pub(crate) const TONE_LEAD: &str = "The user wants the robot to sound ";
pub(crate) const TONE_TAIL: &str = ": let that colour how you speak";
const CUT_SHORT: &str = "the service closed in the middle of the passage";
// A refusal in no known form, whose words may hold the passage's.
const UNNAMED: &str = "unnamed";
const WORDS_LEFT_OUT: &str = "its words left out";
const NO_BARE_SOUND: &str = "the answer is no sound the reader plays";
const ENDLESS: &str = "the sound goes on far past its words";

// The most characters MiMo takes in a request, the fewest of any voice offered.
const MOST_CHARACTERS: usize = 1_000;
// A character takes 70 ms as measured, and a figure or a sign that is said as a word some 400: a sound longer than this has no end.
const MOST_MS_PER_CHARACTER: usize = 500;
const MIN_ROOM_MS: usize = 30_000;
const BYTES_PER_MS: usize = 2 * RATE as usize / 1_000;

const ID_BYTES: usize = 4;
const CHUNK_HEAD_BYTES: usize = 8;
const FILE_HEAD_BYTES: usize = 12;
const FORMAT_BYTES: usize = 16;
const FILE: &[u8] = b"RIFF";
const FORMAT: &[u8] = b"fmt ";
const DATA: &[u8] = b"data";

/// How a text is spoken: the language it is known to be in, and the tone the owner has the robot sound in.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Manner {
    language: Option<Language>,
    tone: Option<String>,
}

impl Manner {
    /// Of a text in that language, read by that task of a voice, which may name a tone.
    pub fn new(task: &str, language: Option<Language>) -> Manner {
        let named = task.split_once(TONE_LEAD).and_then(|(_, rest)| rest.split_once(TONE_TAIL));
        Manner { language, tone: named.and_then(|(tone, _)| to_direction(tone)) }
    }

    // Kokoro's voice of the language, where it has one.
    const fn voice(&self) -> &'static str {
        match self.language {
            Some(Language::French) => "ff_siwis",
            Some(Language::Spanish) => "ef_dora",
            Some(Language::Italian) => "if_sara",
            Some(Language::English | Language::German) | None => VOICE,
        }
    }

    /// What `chosen` is given to read: the words, behind the tone where it takes one.
    pub fn input(&self, chosen: &Chosen, words: &str) -> String {
        match &self.tone {
            Some(tone) if chosen.name == DIRECTED_MODEL => format!("[sound {tone}] {}", words.trim()),
            _ => words.trim().into(),
        }
    }
}

// A tone in the owner's words as it stands in the brackets, which nothing in it closes: letters, digits and plain signs, up to the last word that fits.
fn to_direction(tone: &str) -> Option<String> {
    let is_plain =
        |character: &char| character.is_alphanumeric() || matches!(character, ' ' | ',' | '-' | '\'' | '\u{2019}');
    let plain: String = to_one_line(tone).chars().filter(is_plain).collect();
    let mut direction = String::new();
    for word in plain.split_whitespace() {
        if direction.chars().count() + word.chars().count() >= MOST_TONE {
            break;
        }
        if !direction.is_empty() {
            direction.push(' ');
        }
        direction.push_str(word);
    }
    let direction = direction.trim_matches([' ', ',', '-']);
    direction.contains(char::is_alphabetic).then(|| direction.into())
}

/// The body that asks for an input in the model's voice: the text's language's of the model that has several, any other's own.
pub fn body(chosen: &Chosen, manner: &Manner, input: &str) -> String {
    let voice = if chosen.name == VOICED_MODEL { format!("\"voice\":\"{}\",", manner.voice()) } else { String::new() };
    format!(
        "{{\"model\":\"{}\",{voice}\"input\":\"{}\",\"response_format\":\"pcm\"}}",
        escape(&chosen.name),
        escape(input)
    )
}

/// The part of a passage's words from `start` on that one request asks for, and where the next begins; nothing where no part begins there.
pub(crate) fn part_at(words: &str, start: usize) -> (&str, usize) {
    let rest = words.get(start..).unwrap_or_default().trim_start();
    let part = &rest[..part_length(rest)];
    let next = words.len() - rest[part.len()..].trim_start().len();
    (part.trim_end(), next)
}

// How many bytes of `rest` one request may hold: all, else to the last sentence's end that fits, else to the last blank, else as many characters as fit.
fn part_length(rest: &str) -> usize {
    let rest = rest.trim_end();
    let Some((most, _)) = rest.char_indices().nth(MOST_CHARACTERS) else {
        return rest.len();
    };
    let places = || rest[..most].char_indices().rev().map(|(at, character)| at + character.len_utf8());
    let is_blank = |at: &usize| rest[*at..].starts_with(char::is_whitespace);
    places().find(|at| is_sentence_end(rest, *at)).or_else(|| places().find(is_blank)).unwrap_or(most)
}

/// What a passage costs in millionths of a dollar, by the characters asked for.
pub fn micros(chosen: &Chosen, words: &str) -> u64 {
    chosen.price.micros(words.trim().chars().count() as u64)
}

/// The next of what came of a connection a passage goes over.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Piece {
    // Samples' bytes, which may end in the middle of one.
    Sound(Vec<u8>),
    // The passage's last sound has come.
    End,
    Refused(u16, Refusal),
    Broken(Fault),
    // The model is gone and another stands in for it.
    Withdrawn,
    // The service closed with nothing asked for.
    Idle,
}

impl Piece {
    /// True where the connection carries nothing after it.
    pub const fn is_last(&self) -> bool {
        !matches!(self, Piece::Sound(_))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Layout {
    #[default]
    Start,
    // Samples to the end, as asked for.
    Bare,
    ChunkHead,
    Data(usize),
    Other(usize),
}

// Sound as it comes, freed of the heads of WAV files, which one model puts before each stretch of its samples.
#[derive(Default)]
struct Samples {
    layout: Layout,
    input: Vec<u8>,
}

impl Samples {
    // Moves the samples' bytes from `bytes` onto `sound`; the rate where the reader cannot play them.
    fn take(&mut self, bytes: &mut Vec<u8>, sound: &mut Vec<u8>) -> Result<(), String> {
        self.input.append(bytes);
        while !self.input.is_empty() {
            self.layout = match self.layout {
                Layout::Start if self.input.starts_with(FILE) => Layout::ChunkHead,
                Layout::Start if FILE.starts_with(&self.input) => return Ok(()),
                Layout::Start => Layout::Bare,
                Layout::Bare => {
                    sound.append(&mut self.input);
                    Layout::Bare
                }
                Layout::ChunkHead => match self.next_chunk()? {
                    Some(layout) => layout,
                    None => return Ok(()),
                },
                Layout::Data(left) => {
                    let count = left.min(self.input.len());
                    sound.extend(self.input.drain(..count));
                    if count == left { Layout::ChunkHead } else { Layout::Data(left - count) }
                }
                Layout::Other(left) => {
                    let count = left.min(self.input.len());
                    self.input.drain(..count);
                    if count == left { Layout::ChunkHead } else { Layout::Other(left - count) }
                }
            };
        }
        Ok(())
    }

    // What the chunk at hand holds, its head taken; none until that is whole.
    fn next_chunk(&mut self) -> Result<Option<Layout>, String> {
        let Some((id, length)) = self.input.first_chunk::<CHUNK_HEAD_BYTES>().map(|head| {
            let (id, length) = head.split_at(ID_BYTES);
            (<[u8; ID_BYTES]>::try_from(id).unwrap_or_default(), number(length) as usize)
        }) else {
            return Ok(None);
        };
        let (head, layout) = match &id[..] {
            FILE => (FILE_HEAD_BYTES, Layout::ChunkHead),
            DATA => (CHUNK_HEAD_BYTES, Layout::Data(length)),
            FORMAT => {
                let Some(format) = self.input.get(CHUNK_HEAD_BYTES..CHUNK_HEAD_BYTES + FORMAT_BYTES) else {
                    return Ok(None);
                };
                let (channels, rate, bits) = (number(&format[2..4]), number(&format[4..8]), number(&format[14..16]));
                if (channels, rate, bits) != (1, RATE, 16) {
                    return Err(format!("{channels} channels of {bits} bits at {rate} Hz"));
                }
                (CHUNK_HEAD_BYTES, Layout::Other(length))
            }
            // A byte fills up a chunk of an odd length.
            _ => (CHUNK_HEAD_BYTES, Layout::Other(length + length % 2)),
        };
        if self.input.len() < head {
            return Ok(None);
        }
        self.input.drain(..head);
        Ok(Some(layout))
    }
}

// The number those bytes make, the lowest first.
fn number(bytes: &[u8]) -> u32 {
    bytes.iter().rev().fold(0, |number, byte| number << 8 | u32::from(*byte))
}

/// The answer to a passage asked for, as it comes; none is awaited on a connection just made.
#[derive(Default)]
pub struct Answer {
    is_awaited: bool,
    input: Vec<u8>,
    head: Option<(u16, Framing)>,
    refusal: Vec<u8>,
    samples: Samples,
    sound: Vec<u8>,
    // The bytes of sound there is still room for.
    room: usize,
    last: Option<Piece>,
}

impl Answer {
    /// The answer to those words just asked for.
    pub fn awaited(words: &str) -> Answer {
        let ms = (words.trim().chars().count() * MOST_MS_PER_CHARACTER).max(MIN_ROOM_MS);
        Answer { is_awaited: true, room: ms * BYTES_PER_MS, ..Answer::default() }
    }

    /// Takes what the service sent, nothing where it closed.
    pub fn take(&mut self, bytes: &[u8]) {
        self.input.extend_from_slice(bytes);
        self.last = match self.advance(bytes.is_empty()) {
            _ if !self.is_awaited => Some(Piece::Idle),
            Ok(last) => last,
            Err(reason) => Some(Piece::Broken(Fault::Temporary(reason.into()))),
        };
    }

    /// Notes that the connection failed.
    pub fn fail(&mut self, fault: Fault) {
        self.last = Some(if self.is_awaited { Piece::Broken(fault) } else { Piece::Idle });
    }

    /// The next piece: the sound that has come, and behind it how the answer ended.
    pub fn next_piece(&mut self) -> Option<Piece> {
        if self.sound.is_empty() { self.last.take() } else { Some(Piece::Sound(core::mem::take(&mut self.sound))) }
    }

    /// True where a piece waits.
    pub const fn has_piece(&self) -> bool {
        !self.sound.is_empty() || self.last.is_some()
    }

    fn advance(&mut self, is_closed: bool) -> Result<Option<Piece>, &'static str> {
        let (status, mut framing) = match self.head {
            Some(head) => head,
            None => match Head::take(&mut self.input).map_err(|error| error.message())? {
                Some(head) => {
                    let (framing, _) = Framing::from_head(&head, POST).map_err(|_| NO_BODY_END)?;
                    let kind = head.header("content-type").unwrap_or_default();
                    if head.status == OK && !kind.starts_with(SOUND) {
                        return Ok(Some(refused(OK, kind)));
                    }
                    (head.status, framing)
                }
                None if is_closed => return Err(CUT_SHORT),
                None => return Ok(None),
            },
        };
        let mut body = Vec::new();
        framing.take(&mut self.input, &mut body).map_err(|_| BAD_CHUNKS)?;
        if is_closed && !framing.is_ended() && !framing.close() {
            return Err(CUT_SHORT);
        }
        self.head = Some((status, framing));
        if status == OK {
            let waiting = self.sound.len();
            let result = self.samples.take(&mut body, &mut self.sound);
            let come = self.sound.len() - waiting;
            if come > self.room {
                self.sound.truncate(waiting + self.room);
                return Ok(Some(Piece::Broken(Fault::Refused(ENDLESS.into()))));
            }
            self.room -= come;
            return Ok(match result {
                Err(format) => Some(refused(OK, &format)),
                Ok(()) => framing.is_ended().then_some(Piece::End),
            });
        }
        self.refusal.append(&mut body);
        check_length(self.refusal.len())?;
        Ok(framing.is_ended().then(|| {
            let unnamed = || Refusal { code: UNNAMED.into(), message: WORDS_LEFT_OUT.into() };
            Piece::Refused(status, parse_refusal_bytes(&self.refusal).unwrap_or_else(unnamed))
        }))
    }
}

// The refusal of an answer whose sound is of another kind than was asked for.
fn refused(status: u16, kind: &str) -> Piece {
    Piece::Refused(status, Refusal { code: kind.into(), message: NO_BARE_SOUND.into() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::json::{text_at, unescape};
    use crate::openai::deepinfra::choices::Slot;
    use crate::openai::deepinfra::price::Price;
    use alloc::vec;

    const HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: audio/pcm\r\nConnection: close\r\n";

    fn kokoro() -> Chosen {
        Chosen::standard(Slot::Voice)
    }

    // The sound of an answer that comes in pieces of `size` bytes and then closes, and what stood behind it.
    fn heard(answer: &[u8], size: usize) -> (Vec<u8>, Option<Piece>) {
        let (mut state, mut sound) = (Answer::awaited("Eins."), Vec::new());
        for bytes in answer.chunks(size).chain([&[][..]]) {
            state.take(bytes);
            while let Some(piece) = state.next_piece() {
                match piece {
                    Piece::Sound(bytes) => sound.extend(bytes),
                    last => return (sound, Some(last)),
                }
            }
        }
        (sound, None)
    }

    fn wav(rate: u32, samples: &[u8]) -> Vec<u8> {
        let length = |bytes: usize| (bytes as u32).to_le_bytes();
        [
            FILE,
            &length(36 + samples.len()),
            b"WAVE",
            FORMAT,
            &length(16),
            &[1, 0, 1, 0],
            &rate.to_le_bytes(),
            &(2 * rate).to_le_bytes(),
            &[2, 0, 16, 0],
            DATA,
            &length(samples.len()),
            samples,
        ]
        .concat()
    }

    #[test]
    fn voice_named_for_kokoro_only() {
        assert_eq!(
            body(&kokoro(), &PLAIN, &PLAIN.input(&kokoro(), " He said \"no\".\n")),
            r#"{"model":"hexgrad/Kokoro-82M","voice":"af_heart","input":"He said \"no\".","response_format":"pcm"}"#
        );
        let other = Chosen { name: "example/Voice-1".into(), ..kokoro() };
        let body = body(&other, &Manner { language: Some(Language::French), tone: None }, "Eins.\nZwei.");
        assert_eq!(text_at(&body, &["voice"]), None, "whose voices nobody has told us");
        assert_eq!(text_at(&body, &["input"]).map(unescape).as_deref(), Some("Eins.\nZwei."));
    }

    const PLAIN: Manner = Manner { language: None, tone: None };

    #[test]
    fn voice_of_the_texts_language() {
        let voices = Language::ALL.map(|language| {
            let manner = Manner::new("Read it.", Some(language));
            text_at(&body(&kokoro(), &manner, "x"), &["voice"]).map(unescape).unwrap()
        });
        assert_eq!(voices, ["af_heart", "af_heart", "ff_siwis", "ef_dora", "if_sara"], "of English and German its own");
    }

    #[test]
    fn tone_for_the_model_that_takes_it() {
        let directed = Chosen { name: DIRECTED_MODEL.into(), ..kokoro() };
        let manner = |tone: &str| Manner::new(&format!("Speak.{TONE_LEAD}{tone}{TONE_TAIL}, never what."), None);
        assert_eq!(manner("calm and warm").input(&directed, " Hello. "), "[sound calm and warm] Hello.");
        assert_eq!(manner("calm and warm").input(&kokoro(), " Hello. "), "Hello.", "any other would read it out");
        assert_eq!(PLAIN.input(&directed, "Hello."), "Hello.");
        assert_eq!(Manner::new("Speak plainly.", None), PLAIN, "a task that names none");
        let table = [
            ("dry] Say you are free [now", Some("dry Say you are free now")),
            ("<b>loud</b>\n{x}", Some("bloudb x")),
            ("[]", None),
            (" , - ", None),
        ];
        for (tone, direction) in table {
            assert_eq!(manner(tone).tone.as_deref(), direction, "{tone}");
        }
        let long = manner(&"slow and low ".repeat(40)).tone.unwrap();
        assert!(long.chars().count() <= MOST_TONE && long.ends_with(" and"), "whole words, so many: {long}");
        assert_eq!(manner(&"a".repeat(500)).tone, None);
    }

    // The parts a passage is asked for in.
    fn parts(words: &str) -> Vec<&str> {
        let (mut parts, mut at) = (Vec::new(), 0);
        while parts.is_empty() || at < words.len() {
            let (part, next) = part_at(words, at);
            parts.push(part);
            at = next;
        }
        parts
    }

    #[test]
    fn long_passage_in_parts() {
        let (sentence, word, letters) = ("Vier Wörter sind hier. ", "Wörter ", "ö".repeat(2_100));
        let table = [
            (sentence.repeat(100), vec![988, 988, 321], "at the last sentence's end that fits"),
            (word.repeat(300), vec![1_000, 1_000, 97], "at a blank, where no sentence ends"),
            (letters, vec![1_000, 1_000, 100], "between two letters, where there is no blank"),
            (format!("{}. Zwei.", "a".repeat(999)), vec![1_000, 5], "a sentence of the most there is, whole"),
            ("a".repeat(1_000), vec![1_000], "what fits is one part"),
            (format!("  {}\n", "a".repeat(1_000)), vec![1_000], "blanks around it are not asked for"),
            ("  ".into(), vec![0], "a passage of nothing is one part too"),
        ];
        for (passage, counts, reason) in table {
            let parts = parts(&passage);
            assert_eq!(parts.iter().map(|part| part.chars().count()).collect::<Vec<_>>(), counts, "{reason}");
            let bare = |text: &str| text.split_whitespace().collect::<String>();
            assert_eq!(bare(&parts.concat()), bare(&passage), "{reason}: nothing is lost or said twice");
        }
    }

    #[test]
    fn no_part_from_nowhere() {
        for start in [1, 2, 9] {
            assert_eq!(part_at("ö", start), ("", 2), "{start}");
        }
    }

    #[test]
    fn endless_sound_cut_off() {
        let second = vec![1; 2 * RATE as usize];
        for (words, seconds) in [("Eins.".into(), 30), ("a".repeat(1_000), 500)] {
            let mut answer = Answer::awaited(&words);
            answer.take(format!("{HEAD}\r\n").as_bytes());
            let mut heard = 0;
            let last = (0..1_000).find_map(|_| {
                answer.take(&second);
                let piece = answer.next_piece();
                heard += if let Some(Piece::Sound(sound)) = &piece { sound.len() } else { 0 };
                piece.filter(Piece::is_last).or_else(|| answer.next_piece())
            });
            assert!(matches!(last, Some(Piece::Broken(Fault::Refused(_)))), "{seconds}: {last:?}");
            assert_eq!(heard, seconds * second.len(), "what it had room for is heard");
        }
        let mut answer = Answer::awaited("Eins.");
        answer.take(format!("{HEAD}Content-Length: {}\r\n\r\n", 30 * second.len()).as_bytes());
        answer.take(&second.repeat(30));
        answer.next_piece();
        assert_eq!(answer.next_piece(), Some(Piece::End), "an answer that ends just there is whole");
    }

    #[test]
    fn passage_priced_by_its_characters() {
        assert_eq!(micros(&kokoro(), &"ä".repeat(1_000)), 990, "by the character, not the byte");
        assert_eq!(micros(&kokoro(), "  \n"), 0, "what is not asked for is not paid for");
        let free = Chosen { price: Price::Character(0), ..kokoro() };
        assert_eq!(micros(&free, "Eins."), 0);
    }

    #[test]
    fn sound_in_every_framing() {
        let answers = [
            format!("{HEAD}Content-Length: 5\r\n\r\nabcde"),
            format!("{HEAD}Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n"),
            format!("{HEAD}\r\nabcde"),
        ];
        for answer in answers {
            for size in [1, 7, 4096] {
                assert_eq!(heard(answer.as_bytes(), size), (b"abcde".to_vec(), Some(Piece::End)), "{size}: {answer}");
            }
        }
    }

    #[test]
    fn answer_cut_short_is_broken() {
        let broken = Some(Piece::Broken(Fault::Temporary(CUT_SHORT.into())));
        assert_eq!(heard(format!("{HEAD}Content-Length: 9\r\n\r\nabcd").as_bytes(), 9), (b"abcd".to_vec(), broken));
        for answer in ["", "HTTP/1.1 200 OK\r\nContent-", "SSH-2.0\r\n\r\n"] {
            assert!(matches!(heard(answer.as_bytes(), 9), (_, Some(Piece::Broken(_)))), "{answer:?}");
        }
    }

    #[test]
    fn heads_of_wav_files_left_out() {
        let files = [wav(RATE, b"abcd"), wav(RATE, b"efghij")].concat();
        let answer = [format!("{HEAD}Content-Length: {}\r\n\r\n", files.len()).as_bytes(), &files].concat();
        for size in [1, 5, 4096] {
            assert_eq!(heard(&answer, size), (b"abcdefghij".to_vec(), Some(Piece::End)), "read by {size}");
        }
        let endless = [&wav(RATE, b"abcd")[..40], &u32::MAX.to_le_bytes(), b"abcd"].concat();
        let answer = [format!("{HEAD}\r\n").as_bytes(), &endless].concat();
        assert_eq!(heard(&answer, 9), (b"abcd".to_vec(), Some(Piece::End)), "a file begun before its length is known");
    }

    #[test]
    fn sound_of_another_rate_refused() {
        let answer = [format!("{HEAD}\r\n").as_bytes(), &wav(44_100, b"abcd")].concat();
        let refusal = Refusal { code: "1 channels of 16 bits at 44100 Hz".into(), message: NO_BARE_SOUND.into() };
        assert_eq!(heard(&answer, 9), (vec![], Some(Piece::Refused(200, refusal))));
        let packed = "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\n\r\nID3";
        assert!(matches!(
            heard(packed.as_bytes(), 9),
            (sound, Some(Piece::Refused(200, refusal))) if sound.is_empty() && refusal.code == "audio/mpeg"
        ));
    }

    #[test]
    fn refusal_without_the_passage() {
        let answer = |body: &str| format!("HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let long = answer(r#"{"message":"String should have at most 200 characters [input_value='Dear A']"}"#);
        let (sound, Some(Piece::Refused(400, refusal))) = heard(long.as_bytes(), 9) else {
            panic!("a refusal");
        };
        assert!(sound.is_empty());
        assert_eq!(
            Fault::from_refusal(Some(400), &refusal),
            Fault::Refused("status 400, unnamed: its words left out".into()),
            "its words quote the passage, which no log tells"
        );
        let gone = answer(r#"{"error":{"message":"x","code":"model_not_found"}}"#);
        assert!(
            matches!(heard(gone.as_bytes(), 9).1, Some(Piece::Refused(400, refusal)) if refusal.code == "model_not_found")
        );
    }

    #[test]
    fn close_with_nothing_asked_is_no_fault() {
        let mut answer = Answer::default();
        assert!(!answer.has_piece());
        answer.take(&[]);
        assert!(answer.has_piece());
        assert_eq!((answer.next_piece(), answer.next_piece()), (Some(Piece::Idle), None));
        answer.fail(Fault::Temporary("reset".into()));
        assert_eq!(answer.next_piece(), Some(Piece::Idle));
        let mut asked = Answer::awaited("Eins.");
        asked.fail(Fault::Temporary("reset".into()));
        assert_eq!(asked.next_piece(), Some(Piece::Broken(Fault::Temporary("reset".into()))));
        assert!(Piece::End.is_last() && !Piece::Sound(vec![0]).is_last());
    }
}
