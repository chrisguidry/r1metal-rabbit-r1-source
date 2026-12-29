//! JSON values read out of a document by path.

use super::text::has_words;
use alloc::string::String;
use core::fmt::Write;
use core::iter;
use core::str::{Chars, FromStr};

const HIGH_SURROGATES: core::ops::RangeInclusive<u32> = 0xD800..=0xDBFF;
const LOW_SURROGATES: core::ops::RangeInclusive<u32> = 0xDC00..=0xDFFF;
const SURROGATE_PAYLOAD_BITS: u32 = 10;
const FIRST_SUPPLEMENTARY: u32 = 0x1_0000;
const ESCAPE_DIGITS: usize = 4;
const ESCAPE_RADIX: u32 = 16;
// The deepest nesting `is_object` and `is_array` follow.
const DEEPEST: usize = 64;

fn string_length(bytes: &[u8]) -> Option<usize> {
    let mut at = 1;
    loop {
        match *bytes.get(at)? {
            b'\\' => at += 2,
            b'"' => return Some(at + 1),
            _ => at += 1,
        }
    }
}

fn nested_length(bytes: &[u8]) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = 0;
    loop {
        match *bytes.get(at)? {
            b'"' => at += string_length(&bytes[at..])?,
            b'{' | b'[' => {
                depth += 1;
                at += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                at += 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => at += 1,
        }
    }
}

fn bare_length(bytes: &[u8]) -> Option<usize> {
    let is_end = |byte: &u8| byte.is_ascii_whitespace() || matches!(byte, b',' | b'}' | b']');
    bytes.iter().position(is_end).filter(|length| *length > 0)
}

fn value_length(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    match bytes.first()? {
        b'"' => string_length(bytes),
        b'{' | b'[' => nested_length(bytes),
        _ => bare_length(bytes),
    }
}

fn split_value(text: &str) -> Option<(&str, &str)> {
    let (value, rest) = text.split_at(value_length(text)?);
    let rest = rest.trim_start();
    Some((value, rest.strip_prefix(',').unwrap_or(rest).trim_start()))
}

fn member<'a>(value: &'a str, name: &str) -> Option<&'a str> {
    let value = value.strip_prefix('[').unwrap_or(value).trim_start();
    let mut rest = value.strip_prefix('{')?.trim_start();
    while rest.starts_with('"') {
        let (key, tail) = rest.split_at(value_length(rest)?);
        let body = tail.trim_start().strip_prefix(':')?.trim_start();
        if key[1..key.len() - 1] == *name {
            return Some(body);
        }
        rest = split_value(body)?.1;
    }
    None
}

fn walk<'a>(document: &'a str, path: &[&str]) -> Option<&'a str> {
    let mut value = document.trim_start();
    for name in path {
        value = member(value, name)?;
    }
    Some(value)
}

/// The text at a path, escapes kept; none for any other value.
pub fn text_at<'a>(document: &'a str, path: &[&str]) -> Option<&'a str> {
    let value = value_at(document, path)?;
    value.strip_prefix('"')?.strip_suffix('"')
}

// The text at a path with its escapes resolved, where it holds more than blanks.
pub(crate) fn words_at(document: &str, path: &[&str]) -> Option<String> {
    text_at(document, path).map(unescape).filter(|text| has_words(text))
}

/// The source text of the value at a path.
pub fn value_at<'a>(document: &'a str, path: &[&str]) -> Option<&'a str> {
    split_value(walk(document, path)?).map(|(value, _)| value)
}

/// The number at a path.
pub fn number_at<T: FromStr>(document: &str, path: &[&str]) -> Option<T> {
    value_at(document, path)?.parse().ok()
}

/// The source text of each value of the array at a path.
pub fn items<'a>(document: &'a str, path: &[&str]) -> impl Iterator<Item = &'a str> {
    let body = walk(document, path).and_then(|value| value.strip_prefix('['));
    let mut rest = body.unwrap_or_default().trim_start();
    iter::from_fn(move || {
        let (item, tail) = split_value(rest)?;
        rest = tail;
        Some(item)
    })
}

// The name, escapes kept, and the source text of each member of the object at a path.
pub(crate) fn members<'a>(document: &'a str, path: &[&str]) -> impl Iterator<Item = (&'a str, &'a str)> {
    let body = walk(document, path).and_then(|value| value.strip_prefix('{'));
    let mut rest = body.unwrap_or_default().trim_start();
    iter::from_fn(move || {
        if !rest.starts_with('"') {
            return None;
        }
        let (name, tail) = rest.split_at(value_length(rest)?);
        let (value, next) = split_value(tail.trim_start().strip_prefix(':')?.trim_start())?;
        rest = next;
        Some((&name[1..name.len() - 1], value))
    })
}

fn past_blanks(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\n', '\r'])
}

fn past_string(text: &str) -> Option<&str> {
    let mut rest = text.strip_prefix('"')?.chars();
    loop {
        match rest.next()? {
            '"' => return Some(rest.as_str()),
            '\\' => match rest.next()? {
                'u' => drop(read_escape_number(&mut rest)?),
                '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' => {}
                _ => return None,
            },
            '\0'..='\x1F' => return None,
            _ => {}
        }
    }
}

fn past_digits(text: &str) -> Option<&str> {
    let rest = text.trim_start_matches(|digit: char| digit.is_ascii_digit());
    (rest.len() < text.len()).then_some(rest)
}

fn past_number(text: &str) -> Option<&str> {
    let text = text.strip_prefix('-').unwrap_or(text);
    let mut rest = text.strip_prefix('0').or_else(|| past_digits(text))?;
    if let Some(fraction) = rest.strip_prefix('.') {
        rest = past_digits(fraction)?;
    }
    match rest.strip_prefix(['e', 'E']) {
        Some(power) => past_digits(power.strip_prefix(['+', '-']).unwrap_or(power)),
        None => Some(rest),
    }
}

fn past_list<'a>(text: &'a str, close: char, past_entry: impl Fn(&'a str) -> Option<&'a str>) -> Option<&'a str> {
    let mut rest = past_blanks(text);
    if let Some(rest) = rest.strip_prefix(close) {
        return Some(rest);
    }
    loop {
        rest = past_blanks(past_entry(rest)?);
        if let Some(rest) = rest.strip_prefix(close) {
            return Some(rest);
        }
        rest = past_blanks(rest.strip_prefix(',')?);
    }
}

// What follows the value a text begins with; none where that is no JSON to the letter, or nests deeper than `depth`.
fn past_value(text: &str, depth: usize) -> Option<&str> {
    let past_nested = |rest| past_value(rest, depth - 1);
    match text.chars().next()? {
        '"' => past_string(text),
        '{' | '[' if depth == 0 => None,
        '{' => past_list(&text[1..], '}', |rest| {
            past_nested(past_blanks(past_blanks(past_string(rest)?).strip_prefix(':')?))
        }),
        '[' => past_list(&text[1..], ']', past_nested),
        _ => ["true", "false", "null"].iter().find_map(|word| text.strip_prefix(word)).or_else(|| past_number(text)),
    }
}

fn is_one_value(text: &str, open: char) -> bool {
    let text = past_blanks(text);
    text.starts_with(open) && past_value(text, DEEPEST).is_some_and(|rest| past_blanks(rest).is_empty())
}

// True where a text is one JSON object to the letter and nothing else, which the readers above do not ask.
pub(crate) fn is_object(text: &str) -> bool {
    is_one_value(text, '{')
}

// As `is_object`, for one JSON array.
pub(crate) fn is_array(text: &str) -> bool {
    is_one_value(text, '[')
}

fn read_escape_number(digits: &mut Chars<'_>) -> Option<u32> {
    let mut number = 0;
    for _ in 0..ESCAPE_DIGITS {
        number = number * ESCAPE_RADIX + digits.next()?.to_digit(ESCAPE_RADIX)?;
    }
    Some(number)
}

fn take_low_surrogate(rest: &mut Chars<'_>) -> Option<u32> {
    let mut probe = rest.clone();
    let is_escape = probe.next() == Some('\\') && probe.next() == Some('u');
    let low = read_escape_number(&mut probe).filter(|low| is_escape && LOW_SURROGATES.contains(low))?;
    *rest = probe;
    Some(low)
}

fn read_number_escape(rest: &mut Chars<'_>) -> Option<char> {
    let number = read_escape_number(rest)?;
    if !HIGH_SURROGATES.contains(&number) {
        return char::from_u32(number);
    }
    let low = take_low_surrogate(rest)?;
    let high_bits = (number - HIGH_SURROGATES.start()) << SURROGATE_PAYLOAD_BITS;
    char::from_u32(FIRST_SUPPLEMENTARY + high_bits + (low - LOW_SURROGATES.start()))
}

fn read_escape(rest: &mut Chars<'_>) -> Option<char> {
    match rest.next()? {
        'n' => Some('\n'),
        't' => Some('\t'),
        'r' => Some('\r'),
        'b' => Some('\u{8}'),
        'f' => Some('\u{C}'),
        'u' => read_number_escape(rest),
        same @ ('"' | '\\' | '/') => Some(same),
        _ => None,
    }
}

/// Text of `text_at` with its escapes resolved; an invalid escape becomes the replacement character.
pub fn unescape(escaped: &str) -> String {
    let mut text = String::with_capacity(escaped.len());
    let mut rest = escaped.chars();
    while let Some(character) = rest.next() {
        let resolved = if character == '\\' { read_escape(&mut rest) } else { Some(character) };
        text.push(resolved.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    text
}

pub(crate) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '"' | '\\' => {
                escaped.push('\\');
                escaped.push(character);
            }
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ if character.is_control() => {
                let _ = write!(escaped, "\\u{:04x}", u32::from(character));
            }
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn reads_by_path() {
        let document = r#" { "a" : { "n" : 1, "s" : "x\"}y" , "deep": [ {"n": 7} , {"n": 8} ] }, "b": {"n": 2, "list": [1, [2, 3], {"n": 9}]}, "n": 3 } "#;
        let number = |path: &[&str]| number_at::<u64>(document, path);
        assert_eq!((number(&["n"]), number(&["a", "n"]), number(&["b", "n"])), (Some(3), Some(1), Some(2)));
        assert_eq!((text_at(document, &["a", "s"]), number(&["a", "deep", "n"])), (Some(r#"x\"}y"#), Some(7)));
        assert_eq!(
            (number(&["a", "s"]), text_at(document, &["n"]), number(&["c"]), number(&["b", "list", "n"])),
            (None, None, None, None)
        );
        assert_eq!(
            (value_at(document, &["b", "list"]), value_at(document, &["n"]), value_at(document, &["c"])),
            (Some(r#"[1, [2, 3], {"n": 9}]"#), Some("3"), None)
        );
        assert_eq!(
            (number_at::<i64>("{\"n\": -12600}", &["n"]), number_at::<u64>("{\"n\": -1}", &["n"])),
            (Some(-12_600), None)
        );
        assert_eq!(
            (
                value_length("12, "),
                value_length("\"a\\\\\" "),
                value_length("[1, {\"a\": \"]\"}] x"),
                value_length("{\"a\": [1, 2"),
                value_length("\"open"),
                value_length("12"),
                value_length("")
            ),
            (Some(2), Some(5), Some(15), None, None, None, None)
        );
        assert_eq!(
            (value_length("}"), value_length("]"), value_length(", 1"), value_at("{\"n\": }", &["n"])),
            (None, None, None, None)
        );
    }

    #[test]
    fn words_by_path() {
        let document = r#"{"a": " \"Ja\"\n", "b": " \n", "c": "", "d": null, "e": 3}"#;
        assert_eq!(
            ["a", "b", "c", "d", "e", "f"].map(|name| words_at(document, &[name])),
            [Some(" \"Ja\"\n".into()), None, None, None, None, None],
            "a text as it stands, and none of blanks alone, escaped ones too"
        );
    }

    #[test]
    fn array_items() {
        let document = r#"{"output": [ {"type": "reasoning", "summary": []}, 7 , "a]b", [1, 2], {"type": "message", "content": [{"text": "x"}]} ], "none": [], "n": 3}"#;
        let listed: Vec<&str> = items(document, &["output"]).collect();
        assert_eq!(
            listed,
            [
                r#"{"type": "reasoning", "summary": []}"#,
                "7",
                r#""a]b""#,
                "[1, 2]",
                r#"{"type": "message", "content": [{"text": "x"}]}"#
            ]
        );
        let message = items(document, &["output"]).find(|item| text_at(item, &["type"]) == Some("message"));
        assert_eq!(message.and_then(|message| text_at(message, &["content", "text"])), Some("x"));
        assert_eq!(
            (items(document, &["none"]).count(), items(document, &["n"]).count(), items(document, &["gone"]).count()),
            (0, 0, 0)
        );
        assert_eq!(items("[1, 2", &[]).collect::<Vec<_>>(), ["1"]);
        assert_eq!(
            (
                items("[1, 2}", &[]).collect::<Vec<_>>(),
                items("[{\"a\": 1}}]", &[]).collect::<Vec<_>>(),
                items("[1,, 2]", &[]).collect::<Vec<_>>()
            ),
            (vec!["1", "2"], vec!["{\"a\": 1}"], vec!["1"])
        );
    }

    #[test]
    fn object_members() {
        let document = r#"{"headers": { "a" : "x,y" , "b\"": [1, {"c": 2}], "d": 3 }, "empty": {}, "n": 4}"#;
        let listed: Vec<(&str, &str)> = members(document, &["headers"]).collect();
        assert_eq!(listed, [("a", r#""x,y""#), (r#"b\""#, r#"[1, {"c": 2}]"#), ("d", "3")]);
        assert_eq!(
            (
                members(document, &["empty"]).count(),
                members(document, &["n"]).count(),
                members(document, &["x"]).count()
            ),
            (0, 0, 0)
        );
        assert_eq!(members(r#"{"a": 1, "b""#, &[]).collect::<Vec<_>>(), [("a", "1")], "up to what is whole");
        assert_eq!(
            (
                value_at("\n {\"a\": 1} ", &[]),
                number_at::<u64>(" 7 ", &[]),
                items(" [1, 2]", &[]).collect::<Vec<_>>(),
                members(" {\"a\": 1}", &[]).collect::<Vec<_>>()
            ),
            (Some("{\"a\": 1}"), Some(7), vec!["1", "2"], vec![("a", "1")]),
            "a document read whole may begin with blanks, as one read by a path may"
        );
    }

    #[test]
    fn one_whole_object() {
        for text in [
            "{}",
            " {\n} ",
            r#"{"a": [1, -0.5e+3, {"b": null}, []], "c": "\u00e4 \"}{\"", "d": true}"#,
            "{\"\u{E4}\":\"\u{1F407}\"}",
        ] {
            assert!(is_object(text), "{text}");
        }
        for text in [
            "",
            "[]",
            "\"x\"",
            "null",
            r#"{"a": "b"#,
            r#"{"a": 1"#,
            r#"{"a": 1} {}"#,
            r#"{"a": 1}x"#,
            r#"{"a" 1}"#,
            r#"{"a": }"#,
            r#"{"a": 1,}"#,
            r#"{a: 1}"#,
            r#"{'a': 1}"#,
            r#"{"a": 01}"#,
            r#"{"a": 1.}"#,
            r#"{"a": tru}"#,
            r#"{"a": "\x"}"#,
            r#"{"a": "\u12"}"#,
            "{\"a\": \"\n\"}",
            "{\"a\": [1 2]}",
        ] {
            assert!(!is_object(text), "{text}");
        }
        assert!(!is_object(&"{\"a\":".repeat(100_000)), "nor does a deep one use up the stack");
    }

    #[test]
    fn one_whole_array() {
        let whole = r#"[{"a": [1, "]"]}, "b\"", -2.5, null, []]"#;
        assert!(is_array(whole) && is_array("[]") && is_array(" [ ]\n"));
        for end in 0..whole.len() {
            assert!(!is_array(&whole[..end]), "cut: {}", &whole[..end]);
        }
        for text in [format!("{whole} and more"), format!("{whole}]"), format!("{whole}{whole}"), "{}".into()] {
            assert!(!is_array(&text), "{text}");
        }
        let nested = |depth: usize| ["[".repeat(depth), "]".repeat(depth)].concat();
        assert!(is_array(&nested(DEEPEST)) && !is_array(&nested(DEEPEST + 1)) && !is_array(&nested(100_000)));
    }

    #[test]
    fn long_array_walked_once() {
        extern crate std;
        let entry = r#"{"name": "example/Model-1", "price": 0.25, "tags": ["a", "b"]}"#;
        let list = format!("[{}]", vec![entry; 8_000].join(","));
        assert!(list.len() > 500_000);
        let start = std::time::Instant::now();
        assert!(is_array(&list) && !is_array(&list[..list.len() - 1]));
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "a walk for each entry would take minutes");
    }

    #[test]
    fn escape_round_trip() {
        let text = "She said \"no\\yes\"\n\tK\u{E4}se \u{1F407} \u{1}\r";
        let escaped = escape(text);
        assert_eq!(escaped, "She said \\\"no\\\\yes\\\"\\n\\tK\u{E4}se \u{1F407} \\u0001\\r");
        assert_eq!(unescape(&escaped), text);
        let numbered = ["a\\/b \\", "u00e4 \\", "uD83D\\", "uDC07 \\b\\f"].concat();
        assert_eq!(unescape(&numbered), "a/b \u{E4} \u{1F407} \u{8}\u{C}");
        assert_eq!(unescape(r"\uD83D x \uDC07 \u12 \q \"), "\u{FFFD} x \u{FFFD} \u{FFFD}\u{FFFD} \u{FFFD}");
        let document = format!("{{\"text\": \"{escaped}\"}}");
        assert_eq!(text_at(&document, &["text"]).map(unescape).as_deref(), Some(text));
    }
}
