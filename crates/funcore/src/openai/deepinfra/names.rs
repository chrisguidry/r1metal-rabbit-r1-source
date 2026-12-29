//! Names a speech model misheard, put right by a language model: which of the known ones may be meant, the request, and the guard its answer has to pass.

use super::choices::{Chosen, Slot};
use super::price::Price;
use crate::base::json::escape;
use crate::base::text::to_folded;
use crate::openai::background::{Cost, WorkStatus, parse_status, status_cost};
use crate::openai::ledger::{Entry, Kind};
use crate::openai::models::{Effort, Task};
use crate::openai::transcript::Subject;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;
use core::time::Duration;

/// How long a transcript waits for its names, and then stands as it is.
pub const PATIENCE: Duration = Duration::from_millis(2_500);
const TASK: &str = include_str!("../../../assets/openai/deepinfra-names.txt");
const PLACE: &str = "{names}";
// The line that parts what the model weighed, word by word, from the transcript it answers with.
const PARTING: &str = "===";
// What the conversation's prompt lists its names with.
const COMMA: &str = ", ";
// A longer transcript is not written out again within the patience.
const MOST_CHARACTERS: usize = 1_200;
// The words a name may be misheard as beyond its own.
const MORE_WORDS: usize = 2;
const MOST_WORDS: usize = 6;
// What a letter of a name's sound counts, and the part of the whole that may be heard otherwise; a name shorter than that has to sound the same.
const VOWEL: u8 = b'a';
const VOWEL_WEIGHT: usize = 1;
const CONSONANT_WEIGHT: usize = 2;
const SHORT: usize = 6;
const LEEWAY: usize = 4;
// Sounds that are taken for one another.
const ALIKE: [(u8, u8); 4] = [(b's', b'k'), (b'b', b'f'), (b'm', b'n'), (b't', b's')];
// Words that say nothing by themselves, of which alone no name was misheard.
const SMALL_WORDS: &str = " a about all am an and any are as at be but by can do for from get go had has have he her here him his how i if in into is it its just know like may me my new no not now of off on one or our out over she so some that the their them then there they this to too two up us was we were what when where who why will with would you your ";

/// The names the service of a recording is told of: those of the conversation's prompt, which lists nothing else, and the spellings kept.
pub fn known<'a>(subject: Subject, prompt: &'a str, keywords: &'a [String]) -> Vec<&'a str> {
    let listed = if subject == Subject::Conversation { prompt } else { "" };
    let names = listed.split(COMMA).chain(keywords.iter().map(String::as_str)).map(str::trim);
    names.filter(|name| name.chars().any(char::is_alphanumeric) && !name.contains(['\n', '\r'])).collect()
}

/// What putting names right in a recording of `subject` is booked as: of its kind, and counted as none.
pub const fn entry(subject: Subject) -> Entry {
    Entry::work(match subject {
        Subject::Conversation => Kind::Chat,
        Subject::Note => Kind::Note,
        Subject::Message => Kind::Dictation,
        Subject::PokedexName => Kind::Pokedex,
        Subject::WebRequest => Kind::Web,
        Subject::BellRequest => Kind::Bell,
        Subject::RundownsRequest => Kind::Rundown,
    })
}

// A text's sound, roughly: a letter for each class of consonants, one for a run of vowels, nothing for what is silent as often as not.
fn to_sound(text: &str) -> Vec<u8> {
    let folded = to_folded(text);
    let letters: Vec<char> = folded.chars().filter(|letter| letter.is_alphanumeric()).collect();
    let mut sound: Vec<u8> = Vec::with_capacity(letters.len());
    for (at, letter) in letters.iter().enumerate() {
        let next = letters.get(at + 1).copied().unwrap_or(' ');
        let class = match letter {
            'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'w' => VOWEL,
            'h' => continue,
            'g' if next == 'h' => continue,
            'p' if next == 'h' => b'f',
            'b' | 'p' => b'b',
            'f' | 'v' => b'f',
            'c' if matches!(next, 'e' | 'i' | 'y' | 'h') => b's',
            'x' if at == 0 => b's',
            's' | 'z' | 'j' | 'x' => b's',
            'c' | 'k' | 'q' | 'g' => b'k',
            'd' | 't' => b't',
            other => u8::try_from(*other).unwrap_or(b'?'),
        };
        if sound.last() != Some(&class) {
            sound.push(class);
        }
    }
    sound
}

const fn weight(class: u8) -> usize {
    if class == VOWEL { VOWEL_WEIGHT } else { CONSONANT_WEIGHT }
}

fn swap_cost(one: u8, other: u8) -> usize {
    match one == other {
        true => 0,
        false if ALIKE.contains(&(one, other)) || ALIKE.contains(&(other, one)) => 1,
        false => weight(one).max(weight(other)),
    }
}

// How far two sounds are from each other: the least that has to be left out, put in and swapped.
fn distance(one: &[u8], other: &[u8]) -> usize {
    let mut row: Vec<usize> = vec![0];
    for class in other {
        row.push(row[row.len() - 1] + weight(*class));
    }
    for class in one {
        let mut next = vec![row[0] + weight(*class)];
        for (at, against) in other.iter().enumerate() {
            let swapped = row[at] + swap_cost(*class, *against);
            next.push(swapped.min(row[at + 1] + weight(*class)).min(next[at] + weight(*against)));
        }
        row = next;
    }
    row[other.len()]
}

// A known name, with its sound.
struct Name<'a> {
    text: &'a str,
    sound: Vec<u8>,
    word_count: usize,
}

impl Name<'_> {
    fn new(text: &str) -> Name<'_> {
        Name { text, sound: to_sound(text), word_count: word_ranges(text).len() }
    }

    fn is_near(&self, sound: &[u8]) -> bool {
        let whole: usize = self.sound.iter().map(|class| weight(*class)).sum();
        distance(&self.sound, sound) <= if whole < SHORT { 0 } else { whole / LEEWAY }
    }

    // True where the span is as near to the name without the word at one of its ends: that word was said beside it.
    fn has_neighbor(&self, text: &str, span: &[Range<usize>]) -> bool {
        let far =
            |span: &[Range<usize>]| distance(&self.sound, &to_sound(&text[span[0].start..span[span.len() - 1].end]));
        span.len() > 1 && far(&span[1..]).min(far(&span[..span.len() - 1])) <= far(span)
    }

    // The spans of a text from its word `first` on that this name may have been misheard as.
    fn spans_at(&self, text: &str, words: &[Range<usize>], first: usize) -> Vec<Range<usize>> {
        let most = (self.word_count + MORE_WORDS).min(MOST_WORDS);
        let mut spans = Vec::new();
        for last in first..words.len().min(first + most) {
            // A sign between two words parts them.
            if last > first
                && !text[words[last - 1].end..words[last].start].chars().all(|sign| matches!(sign, ' ' | '-'))
            {
                break;
            }
            let span = words[first].start..words[last].end;
            let is_small =
                |word: &Range<usize>| SMALL_WORDS.contains(&format!(" {} ", text[word.clone()].to_lowercase()));
            let is_said = !words[first..=last].iter().all(is_small);
            if is_said
                && &text[span.clone()] != self.text
                && self.is_near(&to_sound(&text[span.clone()]))
                && !self.has_neighbor(text, &words[first..=last])
            {
                spans.push(span);
            }
        }
        spans
    }
}

// Where the words of a text stand; what follows an apostrophe is a word of its own.
fn word_ranges(text: &str) -> Vec<Range<usize>> {
    let mut words: Vec<Range<usize>> = Vec::new();
    for (at, letter) in text.char_indices().filter(|(_, letter)| letter.is_alphanumeric()) {
        let end = at + letter.len_utf8();
        match words.last_mut() {
            Some(word) if word.end == at => word.end = end,
            _ => words.push(at..end),
        }
    }
    words
}

/// Those of the names that something in the transcript sounds like and is not written as; none where nothing is to be asked.
pub fn meant<'a>(transcript: &str, names: &[&'a str]) -> Vec<&'a str> {
    if transcript.chars().count() > MOST_CHARACTERS {
        return Vec::new();
    }
    let words = word_ranges(transcript);
    // A name that stands as it is written was heard, and is no other's misheard.
    let stands = |span: &Range<usize>| names.contains(&&transcript[span.clone()]);
    let mut meant: Vec<&str> = Vec::new();
    for text in names {
        let name = Name::new(text);
        let mut spans = (0..words.len()).flat_map(|first| name.spans_at(transcript, &words, first));
        if !meant.contains(text) && spans.any(|span| !stands(&span)) {
            meant.push(text);
        }
    }
    meant
}

/// The body that asks `chosen` for the transcript with those names put right, without thinking it over beforehand where it can do without: what it weighs, it writes before the transcript.
pub fn body(chosen: &Chosen, names: &[&str], transcript: &str) -> String {
    let reasoning = chosen
        .effort(Effort::None)
        .map_or_else(String::new, |effort| format!(",\"reasoning\":{{\"effort\":\"{}\"}}", effort.to_word()));
    format!(
        "{{\"model\":\"{}\"{reasoning},\"instructions\":\"{}\",\"input\":\"{}\",\"max_output_tokens\":{},\"store\":false}}",
        escape(&chosen.name),
        escape(&TASK.trim().replace(PLACE, &names.join(COMMA))),
        escape(transcript),
        transcript.len() + MOST_CHARACTERS / 3
    )
}

/// The slot whose model puts names right.
pub const SLOT: Slot = Slot::Use(Task::Chat);

/// The transcript an answer to that request gives, none where it gives none, and what it cost.
pub fn parse_answer(chosen: &Chosen, status: u16, body: &[u8]) -> (Option<String>, Option<Cost>) {
    let status = parse_status(status, body);
    let price = |cost| match (cost, chosen.price) {
        (Cost::Failed(usage, more), Price::Tokens(price)) => Cost::Failed(usage.priced(price), more),
        (cost, _) => cost,
    };
    match status {
        Ok(WorkStatus::Done(text)) => {
            let usage = match chosen.price {
                Price::Tokens(price) => text.usage.priced(price),
                _ => text.usage,
            };
            let transcript = text.text.rsplit_once(PARTING).map(|(_, transcript)| transcript.trim().into());
            (transcript, Some(Cost::Part(usage)))
        }
        status => (None, status_cost(&status, body).map(price)),
    }
}

/// True where the answer is the transcript with nothing changed but spans that sound like a known name, each replaced by that name to the letter.
pub fn is_faithful(transcript: &str, answer: &str, names: &[&str]) -> bool {
    let (words, names) = (word_ranges(transcript), names.iter().map(|name| Name::new(name)).collect::<Vec<_>>());
    // The places both texts are read to, those of the transcript's a word's start.
    let (mut open, mut seen) = (vec![(0, 0)], BTreeSet::new());
    while let Some((from, to)) = open.pop() {
        if !seen.insert((from, to)) {
            continue;
        }
        let Some(first) = words.iter().position(|word| word.start >= from) else {
            if transcript[from..] == answer[to..] {
                return true;
            }
            continue;
        };
        let start = words[first].start;
        let Some(rest) = answer[to..].strip_prefix(&transcript[from..start]) else { continue };
        if let Some(rest) = rest.strip_prefix(&transcript[words[first].clone()]) {
            open.push((words[first].end, answer.len() - rest.len()));
        }
        for name in &names {
            let Some(rest) = rest.strip_prefix(name.text).filter(|rest| !rest.starts_with(char::is_alphanumeric))
            else {
                continue;
            };
            let spans = name.spans_at(transcript, &words, first);
            // A name that stands as it is written was heard.
            let misheard =
                spans.into_iter().filter(|span| !names.iter().any(|name| name.text == &transcript[span.clone()]));
            open.extend(misheard.map(|span| (span.end, answer.len() - rest.len())));
        }
    }
    false
}

/// The log line of names asked after for `ms` milliseconds.
pub fn to_log_line(count: usize, is_changed: bool, ms: u128) -> String {
    let result = if is_changed { "put right" } else { "nothing to put right" };
    format!("deepinfra: {count} names that may have been misheard: {result}, {ms} ms")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::json::{number_at, text_at, unescape};
    use alloc::string::ToString;

    const NAMES: [&str; 5] = ["Siobhan", "Wyrmwood", "Quillfeather", "Eachann", "Anna"];

    #[test]
    fn names_as_the_service_is_told_them() {
        let kept = ["J\u{f6}rg".to_string(), " ".to_string(), "Quill Feather".to_string()];
        assert_eq!(known(Subject::Conversation, "Siobhan, Pip", &[]), ["Siobhan", "Pip"]);
        assert_eq!(known(Subject::Message, "", &kept), ["J\u{f6}rg", "Quill Feather"]);
        assert!(known(Subject::WebRequest, "A site's name, a topic", &[]).is_empty(), "a prompt that lists no names");
        assert!(known(Subject::Conversation, "", &[]).is_empty(), "a robot that has met nobody");
    }

    #[test]
    fn asked_only_where_a_name_may_be_meant() {
        let table: [(&str, &[&str]); 10] = [
            ("Tell Shivan to call me.", &["Siobhan"]),
            ("Tell Shavon and the quill feather people.", &["Siobhan", "Quillfeather"]),
            ("Is each an in today?", &["Eachann"]),
            ("Some wormwood tea.", &["Wyrmwood"]),
            ("Call Hannah.", &["Anna"]),
            ("I have it in a box, not on a shelf.", &[]),
            ("What is the weather tomorrow?", &[]),
            ("Tell Siobhan that Anna is here.", &[]),
            ("The quill. Feather it.", &[]),
            ("", &[]),
        ];
        for (transcript, expected) in table {
            assert_eq!(meant(transcript, &NAMES), expected, "{transcript}");
        }
        assert!(meant(&"Shivan ".repeat(200), &NAMES).is_empty(), "too long to be written out in time");
        assert!(meant("Call Hannah.", &[]).is_empty());
    }

    #[test]
    fn only_a_known_name_for_what_sounds_like_it() {
        let transcript = "Tell Shivan's friend, the quill feather man: 5 oaks!";
        let table = [
            ("Tell Siobhan's friend, the quill feather man: 5 oaks!", true, "one put right"),
            ("Tell Siobhan's friend, the Quillfeather man: 5 oaks!", true, "two"),
            (transcript, true, "nothing changed"),
            ("Tell Siobhan's friend, the Quillfeather man: 6 oaks!", false, "a number"),
            ("Tell siobhan's friend, the quill feather man: 5 oaks!", false, "a name written otherwise"),
            ("Tell Siobhan's friend the quill feather man: 5 oaks!", false, "a sign gone"),
            ("Tell Siobhan's Anna, the quill feather man: 5 oaks!", false, "a name for what sounds like none"),
            ("Tell Siobhan's friend, the Quillfeather: 5 oaks!", false, "a word gone with it"),
            ("Tell Siobhans friend, the quill feather man: 5 oaks!", false, "a name run into what follows"),
            ("Tell Siobhan's friend, the quill feather man: 5 oaks! Done.", false, "words behind it"),
            ("Tell Siobhan's friend", false, "cut short"),
            ("\"Tell Siobhan's friend, the quill feather man: 5 oaks!\"", false, "signs about it"),
            ("", false, "nothing"),
        ];
        for (answer, is_faithful_answer, reason) in table {
            assert_eq!(is_faithful(transcript, answer, &NAMES), is_faithful_answer, "{reason}: {answer}");
        }
        assert!(!is_faithful("Tell Anna.", "Tell Ana.", &["Ana", "Anna"]), "a name that was heard stays");
        assert!(
            is_faithful("J\u{f6}rk k\u{e4}me.", "J\u{f6}rg k\u{e4}me.", &["J\u{f6}rg"]),
            "in letters of any length"
        );
    }

    #[test]
    fn words_beside_a_name_stay() {
        for (transcript, answer, is_faithful_answer) in [
            ("Tell Shivan I owe you ten.", "Tell Siobhan I owe you ten.", true),
            ("Tell Shivan I owe you ten.", "Tell Siobhan you ten.", false),
            ("I am a Hannah fan.", "I am Anna fan.", false),
            ("Is Shivan away?", "Is Siobhan?", false),
            ("Tell Shivan why.", "Tell Siobhan.", false),
            ("I owe Hannah.", "Anna.", false),
            ("Order two wormwood.", "Order Wyrmwood.", false),
            ("Take it to quill feather last.", "Take it to Quillfeather last.", true),
            ("Call each an about it.", "Call Eachann about it.", true),
        ] {
            assert_eq!(is_faithful(transcript, answer, &NAMES), is_faithful_answer, "{transcript} {answer}");
        }
    }

    #[test]
    fn hostile_answers_end() {
        let transcript = "Hannah ".repeat(150);
        for answer in ["Anna ".repeat(150), "Anna ".repeat(5_000), "\u{1f600}".repeat(4_000), "Hannah ".repeat(149)] {
            is_faithful(&transcript, &answer, &["Anna", "Hana", "Ana"]);
        }
        assert!(is_faithful(&transcript, &"Anna ".repeat(150), &["Anna", "Hana", "Ana"]));
    }

    #[test]
    fn request_with_the_names_and_the_words() {
        let body = body(&Chosen::standard(SLOT), &["Siobhan", "J\"rg"], "Tell \"Shivan\".");
        let text = |path: &[&str]| text_at(&body, path).map(unescape).unwrap();
        assert!(text(&["instructions"]).contains("Siobhan, J\"rg") && !text(&["instructions"]).contains(PLACE));
        assert_eq!(text(&["input"]), "Tell \"Shivan\".");
        assert_eq!(text(&["reasoning", "effort"]), "none", "nothing is thought over");
        assert!(number_at::<u64>(&body, &["max_output_tokens"]).is_some());
    }

    #[test]
    fn answer_priced_as_listed() {
        let answer = r#"{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"Shivan: no word: name\n===\nTell Siobhan."}]}],"usage":{"input_tokens":1000000,"output_tokens":0}}"#;
        let (text, cost) = parse_answer(&Chosen::standard(SLOT), 200, answer.as_bytes());
        assert_eq!(text.as_deref(), Some("Tell Siobhan."));
        let mut ledger = crate::openai::ledger::Ledger::default();
        assert!(cost.unwrap().book(&mut ledger, 2026, 1, entry(Subject::Message)));
        let mut expected = crate::openai::ledger::Ledger::default();
        expected.add(2026, 1, Entry::work(Kind::Dictation), 98_000);
        assert_eq!(ledger, expected, "beside the message, which it counts none of");
        let unparted = answer.replace("===", "");
        for body in [unparted.as_bytes(), b"{}", b"", b"\xff", br#"{"status":"incomplete"}"#] {
            assert_eq!(parse_answer(&Chosen::standard(SLOT), 200, body).0, None);
        }
    }
}
