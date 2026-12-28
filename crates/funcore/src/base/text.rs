//! Words and numbers as the device's texts hold them.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Display;
use core::str::FromStr;

pub(crate) const TENTHS_PER_WHOLE: u64 = 10;
const BYTES_PER_TENTH_GIB: u64 = (1 << 30) / 10;
const CAPITALS_BYTES: usize = 3 * char::MAX.len_utf8();
pub(crate) const ON: &str = "on";
pub(crate) const OFF: &str = "off";
pub(crate) const AND: &str = "and";
pub(crate) const OR: &str = "or";
pub(crate) const SENTENCE_ENDS: [char; 4] = ['.', '!', '?', '\u{2026}'];
const MIN_STOP_LETTERS: usize = 2;
/// The most digits a number of 32 bits has.
pub const DIGITS: usize = u32::MAX.ilog10() as usize + 1;

pub(crate) fn has_words(words: &str) -> bool {
    !words.trim().is_empty()
}

pub(crate) fn to_one_line(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    for (index, word) in text.split_whitespace().enumerate() {
        if index > 0 {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}

// A text as words a model names are matched against the owner's: on one line, lowercase.
pub(crate) fn to_matched(text: &str) -> String {
    to_one_line(text).to_lowercase()
}

// Words as a sentence lists them for a model: `a, b and c`, the last behind the conjunction.
pub(crate) fn to_listing(words: impl IntoIterator<Item = impl Display>, conjunction: &str) -> String {
    let words: Vec<String> = words.into_iter().map(|word| format!("{word}")).collect();
    match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} {conjunction} {last}", rest.join(", ")),
        _ => words.concat(),
    }
}

pub(crate) fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|character: char| !character.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase)
}

// Whether a sentence ends at a place of a text: behind a sign that follows a word, as a date's, a decimal's and an abbreviation's do not, and before a blank.
pub(crate) fn is_sentence_end(text: &str, at: usize) -> bool {
    let (before, behind) = text.split_at(at);
    let letters = |word: &str| word.chars().rev().take(MIN_STOP_LETTERS).filter(|last| last.is_alphabetic()).count();
    behind.starts_with(char::is_whitespace)
        && before.strip_suffix(SENTENCE_ENDS).is_some_and(|word| letters(word) == MIN_STOP_LETTERS)
}

// The plain letters a lowercase accented letter is written over.
const fn plain(letter: char) -> Option<&'static str> {
    Some(match letter {
        'à'..='å' => "a",
        'ç' => "c",
        'è'..='ë' => "e",
        'ì'..='ï' => "i",
        'ñ' => "n",
        'ò'..='ö' | 'ø' => "o",
        'ù'..='ü' => "u",
        'ý' | 'ÿ' => "y",
        'ß' => "ss",
        'æ' => "ae",
        'œ' => "oe",
        _ => return None,
    })
}

// A text as names are compared: lowercase, an accented letter as the plain letters it is written over.
pub(crate) fn to_folded(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    for letter in text.chars().flat_map(char::to_lowercase) {
        match plain(letter) {
            Some(letters) => folded.push_str(letters),
            None => folded.push(letter),
        }
    }
    folded
}

pub(crate) fn capitalize_at(text: &mut String, start: usize) {
    let Some(first) = text[start..].chars().next() else {
        return;
    };
    let (mut upper, mut length) = ([0u8; CAPITALS_BYTES], 0);
    for capital in first.to_uppercase() {
        length += capital.encode_utf8(&mut upper[length..]).len();
    }
    if let Ok(upper) = core::str::from_utf8(&upper[..length]) {
        text.replace_range(start..start + first.len_utf8(), upper);
    }
}

pub(crate) fn to_capitalized(name: &str) -> String {
    let mut capitalized = String::from(name);
    capitalize_at(&mut capitalized, 0);
    capitalized
}

pub(crate) fn parse_switch(word: &str) -> Option<bool> {
    match word {
        ON => Some(true),
        OFF => Some(false),
        _ => None,
    }
}

pub const fn switch_word(is_on: bool) -> &'static str {
    if is_on { ON } else { OFF }
}

pub(crate) fn to_tenths(count: i64) -> String {
    let (sign, magnitude) = (if count < 0 { "-" } else { "" }, count.unsigned_abs());
    format!("{sign}{}.{}", magnitude / TENTHS_PER_WHOLE, magnitude % TENTHS_PER_WHOLE)
}

pub(crate) fn to_gib_text(bytes: u64) -> String {
    to_tenths((bytes / BYTES_PER_TENTH_GIB) as i64)
}

pub(crate) fn parse_number(word: &str) -> Option<u64> {
    match word.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => word.parse().ok(),
    }
}

// The value of the first word of the kernel's command line that begins with `key`, which ends in its `=`.
pub(crate) fn cmdline_value<'a>(cmdline: &'a str, key: &str) -> Option<&'a str> {
    cmdline.split_whitespace().find_map(|word| word.strip_prefix(key))
}

/// A kernel file's text without surrounding whitespace.
pub fn to_kernel_text(text: &str) -> String {
    String::from(text.trim())
}

/// A number between whitespace, as a kernel's file or a setting's line holds it.
pub fn parse_trimmed<T: FromStr>(text: &str) -> Option<T> {
    text.trim().parse().ok()
}

/// Error text for a kernel file that holds no number.
pub fn to_no_number_text(path: &str, text: &str) -> String {
    format!("{path}: {:?} is not a number", text.trim())
}

/// A number's decimal digits, written into the end of `room` without allocating.
pub fn write_digits(number: u32, room: &mut [u8; DIGITS]) -> &[u8] {
    let (mut at, mut left) = (DIGITS, number);
    loop {
        at -= 1;
        room[at] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            return &room[at..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_text_and_one_line() {
        assert_eq!(to_one_line("  Lives in\n\t Vienna.  "), "Lives in Vienna.");
        assert_eq!((to_one_line(""), to_one_line(" \n ")), (String::new(), String::new()));
        assert!(has_words(" Ja ") && !has_words(" \n") && !has_words(""));
    }

    #[test]
    fn matched_text() {
        assert_eq!(to_matched("  Dentist\n at  TEN "), "dentist at ten", "one line, lowercase");
    }

    #[test]
    fn sentence_end_places() {
        let ends = |text: &str| -> Vec<usize> {
            text.char_indices().map(|(at, _)| at).filter(|at| is_sentence_end(text, *at)).collect()
        };
        assert_eq!(ends("Ja. Und nun? Na\u{2026} Gut!\nSo."), [3, 12, 18, 23], "each sign, and none at the text's end");
        assert_eq!(ends("Am 16. Mai, z. B. um 3.50 Euro (a.b) "), [0; 0], "dates, abbreviations, decimals");
    }

    #[test]
    fn capitals() {
        assert_eq!(
            [to_capitalized("october"), to_capitalized("friday"), to_capitalized("\u{E4}rger"), to_capitalized("")],
            ["October", "Friday", "\u{C4}rger", ""]
        );
    }

    #[test]
    fn folded_text() {
        assert_eq!(
            ["\u{C4}RGER Wei\u{DF}", "\u{152}uvre", "\u{D1}and\u{FA}", "Zo\u{EB}-17", "\u{410}\u{43D}\u{43D}\u{430}"]
                .map(to_folded),
            ["arger weiss", "oeuvre", "nandu", "zoe-17", "\u{430}\u{43D}\u{43D}\u{430}"],
            "lowercase, accents as their plain letters, every other character as it is"
        );
    }

    #[test]
    fn word_listing() {
        assert_eq!(to_listing([""; 0], AND), "");
        assert_eq!(to_listing(["witty"], AND), "witty");
        assert_eq!(to_listing(["witty", "warm"], AND), "witty and warm");
        assert_eq!(to_listing(["witty", "warm", "dry"], AND), "witty, warm and dry");
        assert_eq!(to_listing([1, 2, 5], OR), "1, 2 or 5");
    }

    #[test]
    fn tenths_with_sign() {
        assert_eq!(
            [to_tenths(0), to_tenths(7), to_tenths(125), to_tenths(-125), to_tenths(-3)],
            ["0.0", "0.7", "12.5", "-12.5", "-0.3"]
        );
    }

    #[test]
    fn gib_in_tenths() {
        assert_eq!(
            [0, 1 << 30, 115_320_339_660, (1 << 30) - BYTES_PER_TENTH_GIB].map(to_gib_text),
            ["0.0", "1.0", "107.4", "0.9"]
        );
    }

    #[test]
    fn parses_hex_and_decimal() {
        assert_eq!(
            [parse_number("0x40000"), parse_number("4096"), parse_number("0xd03"), parse_number("0")],
            [Some(262_144), Some(4096), Some(0xd03), Some(0)]
        );
        assert_eq!(
            [parse_number("much"), parse_number("0x"), parse_number("0xfg"), parse_number(""), parse_number("-1")],
            [None; 5]
        );
    }

    #[test]
    fn kernel_text() {
        assert_eq!(
            [parse_trimmed(" -352\n"), parse_trimmed(""), parse_trimmed("1.5")],
            [Some(-352), None, None],
            "what a kernel's file holds"
        );
        assert_eq!(parse_trimmed::<u8>("300"), None, "and what it is read as cannot hold");
        assert_eq!(to_kernel_text(" 4.19\n"), "4.19");
    }
}
