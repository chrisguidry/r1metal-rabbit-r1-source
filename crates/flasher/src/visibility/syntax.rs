//! Rust source as the workspace's own checks read it, `r1 visibility` and the architecture test, which takes this file in by its path: a source's pieces, a bracket's closing, where an item's body opens, a path, an `impl`'s header, a list's fields, what the paths of a `use` tree end in, and the module a file makes.

use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Comment,
    Word,
    // A string of any prefix.
    Text,
    // A character or a byte between quotes.
    Character,
    // A lifetime or a number.
    Other,
    Mark,
}

// A piece of a source: what it is and where it lies.
type Piece = (Kind, Range<usize>);

// True for a byte of a name: a letter, a digit, `_`, or a byte of a character past ASCII, which a name may hold.
const fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn name_end(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(|byte| is_name_byte(*byte)) {
        at += 1;
    }
    at
}

// Where what is quoted from `at` on ends, its closing quote with it; a backslash takes the byte behind it.
fn quoted_end(bytes: &[u8], mut at: usize, quote: u8) -> usize {
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'\\' => at += 2,
            _ if byte == quote => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

fn hash_count(bytes: &[u8], at: usize) -> usize {
    bytes[at..].iter().take_while(|byte| **byte == b'#').count()
}

fn is_raw(bytes: &[u8], at: usize) -> bool {
    bytes.get(at + hash_count(bytes, at)) == Some(&b'"')
}

// Where the raw string whose hashes begin at `at` ends.
fn raw_end(source: &str, at: usize) -> usize {
    let hashes = hash_count(source.as_bytes(), at);
    let closing = format!("\"{}", "#".repeat(hashes));
    let text = at + hashes + 1;
    source[text..].find(&closing).map_or(source.len(), |found| text + found + closing.len())
}

// What the quote at `at` opens, a character or a lifetime, and where it ends.
fn quote_end(source: &str, at: usize) -> (Kind, usize) {
    let rest = &source[at + 1..];
    if rest.starts_with('\\') {
        return (Kind::Character, quoted_end(source.as_bytes(), at + 1, b'\''));
    }
    match rest.chars().next() {
        Some(first) if rest[first.len_utf8()..].starts_with('\'') => (Kind::Character, at + 1 + first.len_utf8() + 1),
        _ => (Kind::Other, name_end(source.as_bytes(), at + 1)),
    }
}

fn number_end(bytes: &[u8], at: usize) -> usize {
    let mut end = name_end(bytes, at);
    while bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        end = name_end(bytes, end + 1);
    }
    end
}

fn block_end(bytes: &[u8], mut at: usize) -> usize {
    let mut depth = 0;
    while at + 1 < bytes.len() {
        match &bytes[at..at + 2] {
            b"/*" => (depth, at) = (depth + 1, at + 2),
            b"*/" if depth == 1 => return at + 2,
            b"*/" => (depth, at) = (depth - 1, at + 2),
            _ => at += 1,
        }
    }
    bytes.len()
}

// A source's pieces in their order, its blanks left out.
pub(super) fn pieces(source: &str) -> Vec<Piece> {
    let bytes = source.as_bytes();
    let (mut at, mut pieces) = (0, Vec::new());
    while at < bytes.len() {
        let (byte, next_byte) = (bytes[at], bytes.get(at + 1).copied());
        if byte.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        let (kind, end) = match byte {
            b'/' if next_byte == Some(b'/') => {
                (Kind::Comment, source[at..].find('\n').map_or(bytes.len(), |found| at + found))
            }
            b'/' if next_byte == Some(b'*') => (Kind::Comment, block_end(bytes, at)),
            b'"' => (Kind::Text, quoted_end(bytes, at + 1, b'"')),
            b'r' if is_raw(bytes, at + 1) => (Kind::Text, raw_end(source, at + 1)),
            b'b' | b'c' if next_byte == Some(b'"') => (Kind::Text, quoted_end(bytes, at + 2, b'"')),
            b'b' | b'c' if next_byte == Some(b'r') && is_raw(bytes, at + 2) => (Kind::Text, raw_end(source, at + 2)),
            b'b' if next_byte == Some(b'\'') => quote_end(source, at + 1),
            b'\'' => quote_end(source, at),
            _ if is_name_byte(byte) && !byte.is_ascii_digit() => (Kind::Word, name_end(bytes, at)),
            _ if byte.is_ascii_digit() => (Kind::Other, number_end(bytes, at)),
            b':' if next_byte == Some(b':') => (Kind::Mark, at + 2),
            _ => (Kind::Mark, at + source[at..].chars().next().map_or(1, char::len_utf8)),
        };
        pieces.push((kind, at..end));
        at = end;
    }
    pieces
}

// True for a piece that is a name, not a literal or a number.
fn is_name(text: &str) -> bool {
    text.bytes().next().is_some_and(|first| !first.is_ascii_digit()) && text.bytes().all(is_name_byte)
}

// The text of the token at `at`, empty past the last.
pub(super) fn text_at<T: AsRef<str>>(tokens: &[T], at: usize) -> &str {
    tokens.get(at).map_or("", AsRef::as_ref)
}

// True where the `>` at `at` closes a generic's `<`: the `>` of an arrow closes nothing.
pub(super) fn closes_angle<T: AsRef<str>>(tokens: &[T], at: usize) -> bool {
    text_at(tokens, at) == ">" && (at == 0 || text_at(tokens, at - 1) != "-")
}

// Where the bracket or the generic's `<` at `open` closes; the last token where it does not.
pub(super) fn closing<T: AsRef<str>>(tokens: &[T], open: usize) -> usize {
    let opening = text_at(tokens, open);
    let close = match opening {
        "(" => ")",
        "[" => "]",
        "<" => ">",
        _ => "}",
    };
    let mut depth = 0;
    for at in open..tokens.len() {
        let text = text_at(tokens, at);
        if text == opening {
            depth += 1;
        } else if text == close && (close != ">" || closes_angle(tokens, at)) {
            depth -= 1;
            if depth == 0 {
                return at;
            }
        }
    }
    tokens.len().saturating_sub(1)
}

// Where the item whose head goes on at `at` opens its body or ends: the first `{` or `;` outside the head's brackets, or past the last token where neither stands.
pub(super) fn opening<T: AsRef<str>>(tokens: &[T], mut at: usize) -> usize {
    let mut depth = 0i32;
    while at < tokens.len() {
        match text_at(tokens, at) {
            "(" | "[" => depth += 1,
            ")" | "]" => depth -= 1,
            "{" | ";" if depth == 0 => return at,
            _ => {}
        }
        at += 1;
    }
    at
}

// The path that begins at `at`, past the words of a reference or a trait object, by its names, and the token behind it and its generic arguments.
fn path_at<T: AsRef<str>>(tokens: &[T], mut at: usize) -> (Vec<String>, usize) {
    while matches!(text_at(tokens, at), "&" | "dyn" | "mut") {
        at += 1;
    }
    let mut names = Vec::new();
    while is_name(text_at(tokens, at)) {
        names.push(text_at(tokens, at).to_string());
        at += 1;
        if text_at(tokens, at) != "::" {
            break;
        }
        at += 1;
    }
    if text_at(tokens, at) == "<" {
        at = closing(tokens, at) + 1;
    }
    (names, at)
}

// What the `impl` at `at` is of: the type it is for, the path of the trait it implements where it implements one, and the token behind them.
pub(super) fn impl_header<T: AsRef<str>>(tokens: &[T], at: usize) -> (String, Option<Vec<String>>, usize) {
    let start = if text_at(tokens, at + 1) == "<" { closing(tokens, at + 1) + 1 } else { at + 1 };
    let (mut names, end) = path_at(tokens, start);
    if text_at(tokens, end) != "for" {
        return (names.pop().unwrap_or_default(), None, end);
    }
    let (mut kind, behind) = path_at(tokens, end + 1);
    (kind.pop().unwrap_or_default(), Some(names), behind)
}

// The fields between the brackets that `range` begins and ends with, split where no bracket or generic inside them is open: each by its name with where its type lies, or a tuple's by its place.
pub(super) fn fields<T: AsRef<str>>(tokens: &[T], range: Range<usize>, is_named: bool) -> Vec<(String, Range<usize>)> {
    if range.len() < 2 {
        return Vec::new();
    }
    let (mut parts, mut start, mut depth) = (Vec::new(), range.start + 1, 0i32);
    for at in range.start + 1..range.end - 1 {
        match text_at(tokens, at) {
            "(" | "[" | "<" | "{" => depth += 1,
            ">" if !closes_angle(tokens, at) => {}
            ")" | "]" | ">" | "}" => depth -= 1,
            "," if depth == 0 => {
                parts.push(start..at);
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(start..range.end - 1);
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .enumerate()
        .filter_map(|(place, part)| {
            if !is_named {
                return Some((place.to_string(), part));
            }
            let colon = part.clone().find(|&at| text_at(tokens, at) == ":").filter(|&colon| colon > part.start)?;
            Some((text_at(tokens, colon - 1).to_string(), colon + 1..part.end))
        })
        .collect()
}

// What a path of a `use` tree ends in: a name, the module before it (`self`), or a glob.
pub(super) enum Leaf {
    Name(String),
    Module,
    Glob,
}

// Every path a `use` tree takes: the parts before its end, what it ends in, and the name the `use` gives that where it gives one; `tokens` are the tree's own, from behind `use` to before its semicolon.
pub(super) fn use_leaves(tokens: &[&str]) -> Vec<(Vec<String>, Leaf, Option<String>)> {
    let text = |at: usize| tokens.get(at).copied().unwrap_or("");
    let (mut path, mut groups, mut leaves) = (Vec::<String>::new(), Vec::new(), Vec::new());
    for (at, token) in tokens.iter().enumerate() {
        let given = (text(at + 1) == "as").then(|| text(at + 2).to_string());
        let is_name = token.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_');
        match *token {
            "{" => groups.push(path.len()),
            "}" => path.truncate(groups.pop().unwrap_or(0)),
            "," => path.truncate(groups.last().copied().unwrap_or(0)),
            "*" => leaves.push((path.clone(), Leaf::Glob, None)),
            "self" if text(at + 1) != "::" => leaves.push((path.clone(), Leaf::Module, given)),
            _ if !is_name || *token == "as" || at > 0 && text(at - 1) == "as" => {}
            _ if text(at + 1) == "::" => path.push((*token).to_string()),
            _ => leaves.push((path.clone(), Leaf::Name((*token).to_string()), given)),
        }
    }
    leaves
}

// The module a file of a crate's sources makes, by its path from their root: `lib.rs` and `main.rs` the crate's root, a `mod.rs` its directory's module.
pub(super) fn module_path(from_src: &str) -> Vec<String> {
    let mut parts: Vec<String> = from_src.trim_end_matches(".rs").split('/').map(String::from).collect();
    if matches!(parts.as_slice(), [only] if only == "lib" || only == "main") {
        return Vec::new();
    }
    if parts.last().is_some_and(|last| last == "mod") {
        parts.pop();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(source: &str) -> Vec<&str> {
        pieces(source).into_iter().map(|(_, range)| &source[range]).collect()
    }

    #[test]
    fn literals_and_comments_whole() {
        let source = "a /* b /* c */ d */ \"e\\\"f\" 'g' '\\n' 'é' b'h' x<'a> r#\"i\"j\"# // k\nl";
        let kinds: Vec<(Kind, &str)> = pieces(source).into_iter().map(|(kind, range)| (kind, &source[range])).collect();
        assert_eq!(
            kinds,
            [
                (Kind::Word, "a"),
                (Kind::Comment, "/* b /* c */ d */"),
                (Kind::Text, "\"e\\\"f\""),
                (Kind::Character, "'g'"),
                (Kind::Character, "'\\n'"),
                (Kind::Character, "'é'"),
                (Kind::Character, "b'h'"),
                (Kind::Word, "x"),
                (Kind::Mark, "<"),
                (Kind::Other, "'a"),
                (Kind::Mark, ">"),
                (Kind::Text, "r#\"i\"j\"#"),
                (Kind::Comment, "// k"),
                (Kind::Word, "l"),
            ]
        );
    }

    #[test]
    fn body_past_brackets() {
        let head = texts("fn made(of: [u8; 3]) -> u8 { 1 }");
        assert_eq!(head[opening(&head, 0)], "{", "the length's semicolon ends nothing");
        assert_eq!((opening(&texts("mod serial; x"), 0), opening(&texts("x y"), 0)), (2, 2));
    }

    #[test]
    fn generics_past_arrows() {
        let header = texts("impl<F: Fn() -> u8> Told for Word<F> {");
        assert_eq!(header[closing(&header, 1)], ">", "the arrow's `>` closes nothing");
        assert_eq!(closing(&header, 1), 10);
        let (owner, of_trait, behind) = impl_header(&header, 0);
        assert_eq!(
            (owner.as_str(), of_trait, header[behind]),
            ("Word", Some(vec!["Told".to_string()]), "{"),
            "the type the impl is for, and its trait"
        );
        let plain = texts("impl<'a> crate::gfx::Pair<'a> {");
        assert_eq!(impl_header(&plain, 0), ("Pair".to_string(), None, 12));
        assert_eq!(path_at(&texts("&dyn a::B<C> x"), 0), (vec!["a".to_string(), "B".to_string()], 8));
    }

    #[test]
    fn fields_past_generics() {
        let tuple = texts("(pub HashMap<u8, u8>, pub u8)");
        let named = fields(&tuple, 0..tuple.len(), false);
        assert_eq!(
            named.iter().map(|(name, range)| (name.as_str(), tuple[range.start])).collect::<Vec<_>>(),
            [("0", "pub"), ("1", "pub")],
            "a generic's comma splits no field"
        );
        let record = texts("{ told: Box<dyn Fn() -> u8>, count: u8 }");
        assert_eq!(
            fields(&record, 0..record.len(), true).into_iter().map(|(name, _)| name).collect::<Vec<_>>(),
            ["told", "count"],
            "nor does an arrow's `>` inside one"
        );
    }

    #[test]
    fn names_past_ascii() {
        assert_eq!(texts("fn größe() {}"), ["fn", "größe", "(", ")", "{", "}"], "a name of letters past ASCII");
        assert!(is_name("größe") && is_name("_a1") && !is_name("1u8") && !is_name("r\"x\"") && !is_name("'a"));
    }
}
