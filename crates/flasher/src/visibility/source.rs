//! What the sources of a crate say of visibility: every visibility token with the item it opens and the module it lies in, what is compiled on some platforms alone, the names the traits' methods take, and the paths a `use` takes.

use super::syntax::{self, Leaf, closing, fields, impl_header, opening, pieces, text_at, use_leaves};
use std::ops::Range;

// The words of a `cfg` that name the platform a build is for: what such a `cfg` holds is compiled on some platforms alone.
const PLATFORM: [&str; 8] = [
    "target_os",
    "target_arch",
    "target_env",
    "target_family",
    "target_vendor",
    "target_pointer_width",
    "unix",
    "windows",
];

// How far an item reaches as its token says it; `pub(in …)` and `pub(self)` are left as they are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Vis {
    Private,
    Super,
    Crate,
    Pub,
}

impl Vis {
    // From the narrowest to the widest.
    pub(super) const LADDER: [Vis; 4] = [Vis::Private, Vis::Super, Vis::Crate, Vis::Pub];

    // The token that says it, none for private.
    pub(super) const fn token(self) -> &'static str {
        match self {
            Vis::Private => "",
            Vis::Super => "pub(super)",
            Vis::Crate => "pub(crate)",
            Vis::Pub => "pub",
        }
    }

    // As a report names it.
    pub(super) const fn named(self) -> &'static str {
        match self {
            Vis::Private => "private",
            other => other.token(),
        }
    }
}

// What a visibility token opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Fn,
    Struct,
    Enum,
    Union,
    Trait,
    Type,
    Const,
    Static,
    Mod,
    Use,
    Field,
    TupleField,
    Method,
    AssocConst,
    AssocType,
}

impl Kind {
    // True for what a module holds by its name, as a path names it.
    pub(super) const fn in_module(self) -> bool {
        matches!(
            self,
            Kind::Fn
                | Kind::Struct
                | Kind::Enum
                | Kind::Union
                | Kind::Trait
                | Kind::Type
                | Kind::Const
                | Kind::Static
                | Kind::Mod
                | Kind::Use
        )
    }

    // True for what an `impl` holds, which a trait's method of the same name could stand in for where it reached less.
    pub(super) const fn associated(self) -> bool {
        matches!(self, Kind::Method | Kind::AssocConst | Kind::AssocType)
    }
}

// An item with a visibility token: where the token lies in its file and what it says, what it opens, its name, the type it belongs to, and the module it lies in.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Item {
    pub(super) offset: usize,
    pub(super) end: usize,
    pub(super) vis: Vis,
    pub(super) kind: Kind,
    // For a tuple's field its place, for a `use` the tree it takes as written without blanks.
    pub(super) name: String,
    pub(super) owner: Option<String>,
    pub(super) module: Vec<String>,
}

// What one file says.
#[derive(Default, Debug)]
pub(super) struct Scanned {
    pub(super) items: Vec<Item>,
    // The bytes compiled on some platforms alone.
    pub(super) gated: Vec<Range<usize>>,
    // The modules declared from here on some platforms alone, by their paths.
    pub(super) gated_modules: Vec<Vec<String>>,
    // The methods the file's traits declare.
    pub(super) trait_methods: Vec<String>,
}

// A piece of a source's code: what it is, its text and where it lies.
struct Token<'a> {
    kind: syntax::Kind,
    text: &'a str,
    range: Range<usize>,
}

impl AsRef<str> for Token<'_> {
    fn as_ref(&self) -> &str {
        self.text
    }
}

// A source's code in its tokens, its comments left out.
fn tokens(source: &str) -> Vec<Token<'_>> {
    let pieces = pieces(source).into_iter().filter(|(kind, _)| *kind != syntax::Kind::Comment);
    pieces.map(|(kind, range)| Token { kind, text: &source[range.clone()], range }).collect()
}

// Every name and number the code of `source` holds within `ranges`, what its strings and characters hold left out.
pub(super) fn names_in(source: &str, ranges: &[Range<usize>]) -> Vec<String> {
    let is_within = |token: &Token| ranges.iter().any(|range| range.contains(&token.range.start));
    let is_literal = |token: &Token| matches!(token.kind, syntax::Kind::Text | syntax::Kind::Character);
    tokens(source)
        .iter()
        .filter(|token| !is_literal(token) && is_within(token))
        .flat_map(|token| token.text.split(|c: char| !(c.is_alphanumeric() || c == '_')))
        .filter(|name| !name.is_empty())
        .map(String::from)
        .collect()
}

// The token behind the attributes that begin at `at`, `#[…]` and `#![…]`.
fn past_attributes(tokens: &[Token], mut at: usize) -> usize {
    while text_at(tokens, at) == "#" {
        at = closing(tokens, at + 1 + usize::from(text_at(tokens, at + 1) == "!")) + 1;
    }
    at
}

// How far an item reaches by the visibility token at `at`, none for one that is left as it is, and the token behind it.
fn visibility(tokens: &[Token], at: usize) -> (Option<Vis>, usize) {
    if text_at(tokens, at + 1) != "(" {
        return (Some(Vis::Pub), at + 1);
    }
    let close = closing(tokens, at + 1);
    let vis = match tokens[at + 2..close] {
        [Token { text: "crate", .. }] => Some(Vis::Crate),
        [Token { text: "super", .. }] => Some(Vis::Super),
        _ => None,
    };
    (vis, close + 1)
}

// What an item begins with behind its attributes and its visibility.
fn head_of<'a, 'b>(tokens: &'a [Token<'b>]) -> &'a [Token<'b>] {
    let at = past_attributes(tokens, 0);
    &tokens[if text_at(tokens, at) == "pub" { visibility(tokens, at).1 } else { at }..]
}

// The name of a type as a path writes it: its last part, without its parameters.
pub(super) fn type_name(path: &str) -> String {
    let bare = path.split('<').next().unwrap_or_default().trim().trim_start_matches('&').trim();
    bare.rsplit("::").next().unwrap_or_default().trim().to_string()
}

// What a block opened by a brace or a parenthesis is, by what stands before it.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Block {
    Impl { owner: String, of_trait: bool },
    Trait,
    Mod(String),
    Struct(String),
    Tuple(String),
    Other,
}

// What a brace opens, by the tokens since the statement before it.
fn braced(before: &[Token]) -> Block {
    let head = head_of(before);
    let at = usize::from(text_at(head, 0) == "unsafe");
    match (text_at(head, at), text_at(head, at + 1)) {
        ("impl", _) => {
            let (owner, of_trait, _) = impl_header(head, at);
            Block::Impl { owner, of_trait: of_trait.is_some() }
        }
        ("trait", _) => Block::Trait,
        ("mod", name) => Block::Mod(name.to_string()),
        ("struct" | "union", name) => Block::Struct(name.to_string()),
        _ => Block::Other,
    }
}

// What a parenthesis opens: the fields of a tuple struct, by the tokens since the statement before it.
fn parenthesised(before: &[Token]) -> Block {
    match head_of(before) {
        [Token { text: "struct", .. }, name, ..] => Block::Tuple(name.text.to_string()),
        _ => Block::Other,
    }
}

// The tree of the `use` whose tokens these are, each run of blanks in it one.
fn tree_of(tokens: &[Token]) -> String {
    let (mut tree, mut end) = (String::new(), None);
    for token in tokens {
        if end.is_some_and(|end| end < token.range.start) {
            tree.push(' ');
        }
        tree.push_str(token.text);
        end = Some(token.range.end);
    }
    tree
}

// What a module's or an `impl`'s item behind a visibility token is: its kind and its name, a `use` its tree.
fn item_at(tokens: &[Token], mut at: usize) -> Option<(Kind, String)> {
    loop {
        let (word, next) = (text_at(tokens, at), text_at(tokens, at + 1));
        at += 1;
        let kind = match word {
            "async" | "unsafe" | "default" => continue,
            "extern" => {
                at += usize::from(tokens.get(at).is_some_and(|token| token.kind == syntax::Kind::Text));
                continue;
            }
            "const" if matches!(next, "fn" | "unsafe" | "async" | "extern") => continue,
            "fn" => Kind::Fn,
            "struct" => Kind::Struct,
            "enum" => Kind::Enum,
            "union" => Kind::Union,
            "trait" => Kind::Trait,
            "type" => Kind::Type,
            "const" => Kind::Const,
            "static" => Kind::Static,
            "mod" => Kind::Mod,
            "use" => {
                let end = tokens[at..].iter().position(|token| token.text == ";").map_or(tokens.len(), |end| at + end);
                return Some((Kind::Use, tree_of(&tokens[at..end])));
            }
            _ => return None,
        };
        let name = if next == "mut" { tokens.get(at + 1)? } else { tokens.get(at)? };
        return Some((kind, name.text.to_string()));
    }
}

// The last token of the item that begins at or after `from`: its closing brace or its semicolon.
fn item_end(tokens: &[Token], from: usize) -> usize {
    let open = opening(tokens, past_attributes(tokens, from));
    if text_at(tokens, open) == "{" { closing(tokens, open) } else { open.min(tokens.len().saturating_sub(1)) }
}

// The module a place lies in: the file's, and the modules written inline around the place.
fn module_here(module: &[String], open: &[(Block, Vec<usize>)]) -> Vec<String> {
    let inline = open.iter().filter_map(|(block, _)| match block {
        Block::Mod(name) => Some(name.clone()),
        _ => None,
    });
    module.iter().cloned().chain(inline).collect()
}

// True for an attribute, its tokens from `#` on, that compiles what it stands on for some platforms alone.
fn for_platforms(attribute: &[Token]) -> bool {
    matches!(attribute, [_, _, Token { text: "cfg", .. }, Token { text: "(", .. }, predicate @ ..]
        if predicate.iter().any(|token| token.kind == syntax::Kind::Word && PLATFORM.contains(&token.text)))
}

// Everything a file says, its module being `module`.
pub(super) fn scan(source: &str, module: &[String]) -> Scanned {
    let tokens = tokens(source);
    let mut scanned = Scanned::default();
    // What each bracket that is open opens, and for a tuple's fields where each begins.
    let mut open: Vec<(Block, Vec<usize>)> = Vec::new();
    // Where the statement or the part being read began, at every depth.
    let mut began = vec![0usize];
    let mut at = 0;
    while at < tokens.len() {
        let text = tokens[at].text;
        match text {
            "#" if text_at(&tokens, at + 1) == "[" => {
                let close = closing(&tokens, at + 1);
                if for_platforms(&tokens[at..=close]) {
                    let end = item_end(&tokens, close + 1);
                    scanned.gated.push(tokens[at].range.start..tokens[end].range.end);
                    if let [Token { text: "mod", .. }, name, Token { text: ";", .. }] = head_of(&tokens[at..=end]) {
                        let mut path = module_here(module, &open);
                        path.push(name.text.to_string());
                        scanned.gated_modules.push(path);
                    }
                }
            }
            "(" | "[" | "{" => {
                let before = &tokens[*began.last().unwrap_or(&0)..at];
                let block = match text {
                    "{" => braced(before),
                    "(" => parenthesised(before),
                    _ => Block::Other,
                };
                let starts = if matches!(block, Block::Tuple(_)) {
                    let parts = fields(&tokens, at..closing(&tokens, at) + 1, false);
                    parts.into_iter().map(|(_, part)| part.start).collect()
                } else {
                    Vec::new()
                };
                open.push((block, starts));
                began.push(at + 1);
            }
            ")" | "]" | "}" => {
                if open.pop().is_some() {
                    began.pop();
                    if let ("}", Some(last)) = (text, began.last_mut()) {
                        *last = at + 1;
                    }
                }
            }
            ";" => began.last_mut().into_iter().for_each(|last| *last = at + 1),
            "," if !open.is_empty() => began.last_mut().into_iter().for_each(|last| *last = at + 1),
            "fn" if matches!(open.last(), Some((Block::Trait, _))) => {
                let name = tokens.get(at + 1).filter(|name| name.kind == syntax::Kind::Word);
                scanned.trait_methods.extend(name.map(|name| name.text.to_string()));
            }
            "pub" => {
                let (vis, behind) = visibility(&tokens, at);
                let item = match open.last() {
                    None | Some((Block::Mod(_), _)) => item_at(&tokens, behind),
                    Some((Block::Impl { of_trait: false, .. }, _)) => {
                        item_at(&tokens, behind).and_then(|(kind, name)| {
                            let kind = match kind {
                                Kind::Fn => Kind::Method,
                                Kind::Const => Kind::AssocConst,
                                Kind::Type => Kind::AssocType,
                                _ => return None,
                            };
                            Some((kind, name))
                        })
                    }
                    Some((Block::Struct(_), _)) => {
                        (text_at(&tokens, behind + 1) == ":").then(|| (Kind::Field, tokens[behind].text.to_string()))
                    }
                    Some((Block::Tuple(_), starts)) => {
                        let place = starts.iter().filter(|start| **start <= at).count().saturating_sub(1);
                        Some((Kind::TupleField, place.to_string()))
                    }
                    _ => None,
                };
                if let (Some(vis), Some((kind, name))) = (vis, item) {
                    let owner = match open.last() {
                        Some((Block::Impl { owner, .. } | Block::Struct(owner) | Block::Tuple(owner), _)) => {
                            Some(owner.clone())
                        }
                        _ => None,
                    };
                    scanned.items.push(Item {
                        offset: tokens[at].range.start,
                        end: tokens[behind - 1].range.end,
                        vis,
                        kind,
                        name,
                        owner,
                        module: module_here(module, &open),
                    });
                }
                at = behind;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    scanned
}

// Every path a `use` tree takes, as its parts, the name it takes last, `*` for a glob and `self` for the module before it.
pub(super) fn use_paths(tree: &str) -> Vec<Vec<String>> {
    let tokens: Vec<&str> = tokens(tree).into_iter().map(|token| token.text).collect();
    let ended = |(mut path, leaf, _): (Vec<String>, Leaf, Option<String>)| {
        path.push(match leaf {
            Leaf::Name(name) => name,
            Leaf::Module => "self".to_string(),
            Leaf::Glob => "*".to_string(),
        });
        path
    };
    use_leaves(&tokens).into_iter().map(ended).collect()
}

#[cfg(test)]
mod tests {
    use super::super::syntax::module_path;
    use super::*;

    const SOURCE: &str = r##"//! pub fn in_a_comment() {}
use std::io;
pub(crate) const LIMIT: &str = "pub fn in_a_string() { ";
pub(super) static mut COUNT: u32 = 0;
pub const fn made() -> char { '{' }
pub(crate) struct Pair<'a> {
    pub(super) left: &'a str,
    right: u32,
}
pub struct Word(pub(crate) u32, pub u8);
impl<'a> Pair<'a> {
    pub(crate) fn left(&self) -> &str { self.left }
    pub(super) const MOST: u32 = 7;
}
impl core::fmt::Debug for Pair<'_> {
    fn fmt(&self, told: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { let raw = r#"pub fn no() {"#; Ok(()) }
}
pub(crate) trait Told {
    fn told(&self) -> u32;
}
pub(crate) mod inner {
    pub(in crate::inner) fn hidden() {}
    pub(super) use super::{Pair, inner as nested, io::*};
    fn body() { pub struct Local; }
}
#[cfg(target_os = "macos")]
pub(crate) fn mac_only() {}
#[cfg(not(target_os = "macos"))]
mod serial;
"##;

    #[test]
    fn visibility_tokens() {
        let scanned = scan(SOURCE, &["link".to_string()]);
        let found: Vec<(Vis, Kind, &str, Option<&str>, String)> = scanned
            .items
            .iter()
            .map(|item| (item.vis, item.kind, item.name.as_str(), item.owner.as_deref(), item.module.join("::")))
            .collect();
        let link = || "link".to_string();
        assert_eq!(
            found,
            [
                (Vis::Crate, Kind::Const, "LIMIT", None, link()),
                (Vis::Super, Kind::Static, "COUNT", None, link()),
                (Vis::Pub, Kind::Fn, "made", None, link()),
                (Vis::Crate, Kind::Struct, "Pair", None, link()),
                (Vis::Super, Kind::Field, "left", Some("Pair"), link()),
                (Vis::Pub, Kind::Struct, "Word", None, link()),
                (Vis::Crate, Kind::TupleField, "0", Some("Word"), link()),
                (Vis::Pub, Kind::TupleField, "1", Some("Word"), link()),
                (Vis::Crate, Kind::Method, "left", Some("Pair"), link()),
                (Vis::Super, Kind::AssocConst, "MOST", Some("Pair"), link()),
                (Vis::Crate, Kind::Trait, "Told", None, link()),
                (Vis::Crate, Kind::Mod, "inner", None, link()),
                (Vis::Super, Kind::Use, "super::{Pair, inner as nested, io::*}", None, "link::inner".to_string()),
                (Vis::Crate, Kind::Fn, "mac_only", None, link()),
            ]
        );
        let token =
            |name: &str| scanned.items.iter().find(|item| item.name == name).map(|item| &SOURCE[item.offset..item.end]);
        assert_eq!((token("LIMIT"), token("made"), token("0")), (Some("pub(crate)"), Some("pub"), Some("pub(crate)")));
        assert_eq!(scanned.trait_methods, ["told"]);
        let mac = scanned.items.iter().find(|item| item.name == "mac_only").unwrap();
        assert!(scanned.gated.iter().any(|gated| gated.contains(&mac.offset)), "compiled on some platforms alone");
        assert_eq!(
            scanned.gated_modules,
            [vec!["link".to_string(), "serial".to_string()]],
            "and so is a module declared so"
        );
    }

    #[test]
    fn impl_owner_past_arrows() {
        assert_eq!(
            braced(&tokens("impl<W: Write, F: FnMut(&u8) -> io::Result<W>> Video<W, F>")),
            Block::Impl { owner: "Video".into(), of_trait: false },
            "a closure's bound in the parameters ends them nowhere: the type behind them owns the block"
        );
        assert_eq!(
            braced(&tokens("impl<F: Fn() -> u8> Told for Word<F>")),
            Block::Impl { owner: "Word".into(), of_trait: true }
        );
    }

    #[test]
    fn names_within_ranges() {
        let source = "fn a() {} // b\nfn c() { d(self.0.1, \"e\", 'f') }";
        let second = source.find("fn c").expect("the second function")..source.len();
        assert_eq!(
            names_in(source, std::slice::from_ref(&second)),
            ["fn", "c", "d", "self", "0", "1"],
            "a tuple's fields by their places, and nothing of a comment or a literal"
        );
    }

    #[test]
    fn use_tree_paths() {
        assert_eq!(
            use_paths("super::{Pair, inner as nested, io::*}"),
            [vec!["super", "Pair"], vec!["super", "inner"], vec!["super", "io", "*"]],
            "a path names what it takes, not the name the use gives it"
        );
        assert_eq!(
            use_paths("crate::a::{self, b::{C, D}}"),
            [vec!["crate", "a", "self"], vec!["crate", "a", "b", "C"], vec!["crate", "a", "b", "D"]]
        );
        assert_eq!(
            (module_path("lib.rs"), module_path("ui/mod.rs"), module_path("ui/keys.rs")),
            (vec![], vec!["ui".to_string()], vec!["ui".to_string(), "keys".to_string()])
        );
        assert_eq!(
            (type_name("Pair<'a>"), type_name("crate::gfx::Rect"), type_name("&Word")),
            ("Pair".into(), "Rect".into(), "Word".into())
        );
    }
}
