use crate::domain::paper::markdown::{self, Block};
use alloc::string::String;
use alloc::vec::Vec;

const SENTENCE_ENDS: [char; 4] = ['.', '!', '?', '\u{2026}'];
const MIN_STOP_LETTERS: usize = 2;
const SCHEMES: [&str; 2] = ["https://", "http://"];

fn is_address(word: &str) -> bool {
    let text = word.trim_start_matches(['(', '<']);
    SCHEMES.iter().any(|scheme| text.starts_with(scheme))
}

// Where the words go on behind a citation, brackets about links alone, whose first link stands at `at` or behind blanks.
fn citation_end(characters: &[char], at: usize) -> Option<usize> {
    let skip = |at: usize, is_skipped: fn(char) -> bool| {
        at + characters[at..].iter().take_while(|character| is_skipped(**character)).count()
    };
    let (mut at, mut has_link) = (skip(at, char::is_whitespace), false);
    while characters.get(at)? != &')' {
        if characters[at] != '[' {
            return None;
        }
        let (_, end) = markdown::link_ends(characters, at + 1)?;
        let mark = skip(end + 1, char::is_whitespace);
        at = skip(skip(mark, |character| matches!(character, ',' | ';')), char::is_whitespace);
        has_link = true;
    }
    has_link.then_some(at + 1)
}

fn to_unlinked(line: &str) -> String {
    let characters: Vec<char> = line.chars().collect();
    let (mut text, mut at) = (String::with_capacity(line.len()), 0);
    while let Some(&character) = characters.get(at) {
        at += 1;
        match character {
            '(' if let Some(end) = citation_end(&characters, at) => {
                text.truncate(text.trim_end_matches(' ').len());
                at = end;
            }
            '[' if let Some((close, end)) = markdown::link_ends(&characters, at) => {
                text.extend(&characters[at..close]);
                at = end + 1;
            }
            _ => text.push(character),
        }
    }
    text
}

fn to_plain(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = to_unlinked(line);
        let words: Vec<&str> = line.split_whitespace().filter(|word| !is_address(word)).collect();
        lines.extend(markdown::parse(&words.join(" ")).first().and_then(Block::to_voice_text));
    }
    lines.join(" ")
}

fn passage_end(text: &str, is_first: bool) -> Option<usize> {
    let mut depth = 0i32;
    let mut letters = 0usize;
    for (at, character) in text.char_indices() {
        let end = at + character.len_utf8();
        match character {
            '\n' => return Some(end),
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            _ => {}
        }
        let is_stop = SENTENCE_ENDS.contains(&character) && text[end..].starts_with(char::is_whitespace);
        if is_first && depth <= 0 && is_stop && letters >= MIN_STOP_LETTERS {
            return Some(end);
        }
        letters = if character.is_alphabetic() { letters + 1 } else { 0 };
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) struct Passages {
    offset: usize,
    count: usize,
}

impl Passages {
    /// The next passage as far as `reply` has grown, the rest too where `is_end`.
    pub fn next(&mut self, reply: &str, is_end: bool) -> Option<String> {
        loop {
            let rest = reply.get(self.offset..)?;
            let end = passage_end(rest, self.count == 0);
            let cut = end.or((is_end && !rest.trim().is_empty()).then_some(rest.len()))?;
            self.offset += cut;
            let passage = to_plain(&rest[..cut]);
            if !passage.is_empty() {
                self.count += 1;
                return Some(passage);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn all(reply: &str) -> Vec<String> {
        let mut passages = Passages::default();
        core::iter::from_fn(|| passages.next(reply, true)).collect()
    }

    #[test]
    fn first_sentence_then_lines() {
        let mut passages = Passages::default();
        assert_eq!(passages.next("Hallo", false), None);
        assert_eq!(passages.next("Hallo du. Wie", false).as_deref(), Some("Hallo du."));
        assert_eq!(passages.next("Hallo du. Wie geht es?", false), None);
        assert_eq!(passages.next("Hallo du. Wie geht es?\nGut", false).as_deref(), Some("Wie geht es?"));
        assert_eq!(passages.next("Hallo du. Wie geht es?\nGut", true).as_deref(), Some("Gut"));
        assert_eq!(passages.next("Hallo du. Wie geht es?\nGut", true), None);
    }

    #[test]
    fn short_word_stop() {
        assert_eq!(all("Am 16. Oktober, z. B. morgen."), vec![String::from("Am 16. Oktober, z. B. morgen.")]);
    }

    #[test]
    fn marks_links_citations_dropped() {
        assert_eq!(
            all("Das **ist** [hier](https://a.at) gut ([a](https://a.at), [b](https://b.at)).\n"),
            vec![String::from("Das ist hier gut.")]
        );
        assert_eq!(all("Siehe https://a.at dort.\n"), vec![String::from("Siehe dort.")]);
        assert_eq!(all("---\n\n"), Vec::<String>::new());
    }

    #[test]
    fn lists_said_tables_not() {
        assert_eq!(
            all("Du brauchst:\n- **Mehl**\n2. Eier\n"),
            vec![String::from("Du brauchst:"), String::from("Mehl"), String::from("Eier")],
            "a list is said item by item, without its marks"
        );
        assert_eq!(
            all("Das Pixel ist billiger.\n\n| Modell | Preis |\n|---|---|\n| Pixel | 699 |\n\nMehr nicht."),
            vec![String::from("Das Pixel ist billiger."), String::from("Mehr nicht.")],
            "a table is shown and not said"
        );
    }
}
