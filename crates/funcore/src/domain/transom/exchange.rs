//! An exchange as transom's server tells it: a message, and the reply to it where there is one.

use super::message::is_handle;
use super::service::{is_id, is_plain_word};
use super::time::parse_ms;
use crate::base::json::{is_object, items, number_at, text_at, unescape, value_at, words_at};
use crate::base::text::{has_words, to_one_line};
use crate::domain::paper::markdown::to_opening;
use crate::gfx::glyph::cells_of;
use alloc::string::String;
use alloc::vec::Vec;

// The most of a text and of a list the R1 keeps: what a message may hold is the server's to say, and the R1 holds some two hundred of them.
const MAX_TEXT: usize = 64 << 10;
const MAX_LINE: usize = 1 << 10;
const MAX_ITEMS: usize = 64;
// The letters of a body that stand for its subject, more than a line of the inbox shows.
const MAX_SUBJECT: usize = 256;

/// How much a message presses, the least first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub(crate) enum Urgency {
    VeryLow,
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

impl Urgency {
    // One this firmware does not know is normal.
    fn parse(word: &str) -> Urgency {
        match word {
            "very-low" => Urgency::VeryLow,
            "low" => Urgency::Low,
            "high" => Urgency::High,
            "urgent" => Urgency::Urgent,
            _ => Urgency::Normal,
        }
    }
}

/// How an exchange stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Standing {
    // Held until its recipient allows the sender.
    Pending,
    Open,
    Replied,
    Expired,
    Withdrawn,
    Declined,
    // A later message took its place.
    Replaced,
    // An ongoing exchange that is over.
    Ended,
    // Closed in a way this firmware does not know.
    Closed,
}

impl Standing {
    fn parse(word: &str) -> Standing {
        match word {
            "pending" => Standing::Pending,
            "open" => Standing::Open,
            "replied" => Standing::Replied,
            "expired" => Standing::Expired,
            "withdrawn" => Standing::Withdrawn,
            "declined" => Standing::Declined,
            "replaced" => Standing::Replaced,
            "ended" => Standing::Ended,
            _ => Standing::Closed,
        }
    }
}

/// Someone an exchange names: the handle, as `@sam`, and the name they go by where they set one.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Party {
    pub(crate) handle: String,
    pub(crate) name: Option<String>,
    // The address of their picture, which names its version.
    pub(crate) picture: Option<String>,
}

impl Party {
    /// The same one by the name they go by now, where that is told; what they are called besides is not known of it.
    pub(crate) fn moved_to(&self, name: Option<&str>) -> Party {
        match name.filter(|name| is_handle(name)) {
            Some(name) => Party { handle: name.into(), ..Party::default() },
            None => self.clone(),
        }
    }
}

/// One of the answers a question offers.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Choice {
    /// What an answer names it by.
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) description: Option<String>,
}

/// A page a message points to.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub(crate) address: String,
    pub(crate) title: Option<String>,
}

/// An answer of the owner's: one of the choices, by its key, or words, never both.
#[derive(Clone, PartialEq, Eq)]
pub enum Answer {
    Choice(String),
    Text(String),
}

/// The reply an exchange has.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Reply {
    pub(crate) by: Party,
    pub(crate) at_ms: Option<u64>,
    /// The key of the choice made, which one of the exchange's choices names.
    pub(crate) choice: Option<String>,
    pub(crate) text: Option<String>,
}

/// An exchange as the owner sees it.
#[derive(Clone, PartialEq, Eq)]
pub struct Exchange {
    pub(crate) id: String,
    pub(crate) standing: Standing,
    pub(crate) is_question: bool,
    /// True for a situation that lasts until it ends, whose message changes meanwhile.
    pub(crate) is_ongoing: bool,
    pub from: Party,
    pub(crate) to: Party,
    pub(crate) is_to_group: bool,
    pub(crate) summary: String,
    /// The message's body as it was written, in Markdown.
    pub(crate) body: String,
    pub(crate) prompt: Option<String>,
    pub(crate) choices: Vec<Choice>,
    pub(crate) links: Vec<Link>,
    /// How many files are attached, which the R1 does not show.
    pub(crate) attachments: usize,
    pub(crate) urgency: Urgency,
    pub(crate) reply: Option<Reply>,
    pub(crate) revision: u64,
    pub(crate) created_ms: u64,
    pub(crate) updated_ms: u64,
    pub(crate) started_ms: Option<u64>,
    /// The end its sender expects, which stays once it is over.
    pub(crate) until_ms: Option<u64>,
    pub(crate) ended_ms: Option<u64>,
    /// Who ended it: `sender`, `deadline`, or the handle of the recipient who did.
    pub(crate) ended_by: Option<String>,
    pub(crate) expires_ms: Option<u64>,
    // True where it waits on the owner, by the server's own rule.
    pub(super) is_waiting: bool,
    // True where the owner may reply now, by the server's own rule.
    pub(super) is_replyable: bool,
    // The latest revision that sounded, when it was written, and how often an urgent one was repeated since.
    pub(super) alerted: u64,
    pub(super) alerted_ms: u64,
    pub(super) repeats: u64,
    // The exchange this one took the place of.
    pub(super) replaces: Option<String>,
    // Whether the owner has read it, or, of one they sent, the reply someone else gave it; none where the server does not say.
    pub(super) is_read: Option<bool>,
}

// What people write one another, and who, is told by no log.
macro_rules! hide {
    ($($kind:ident),*) => {
        $(impl core::fmt::Debug for $kind {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct(stringify!($kind)).finish_non_exhaustive()
            }
        })*
    };
}

hide!(Party, Choice, Link, Answer, Reply);

impl core::fmt::Debug for Exchange {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Exchange")
            .field("standing", &self.standing)
            .field("revision", &self.revision)
            .field("is_read", &self.is_read)
            .finish_non_exhaustive()
    }
}

/// What a message is told by where its text does not stand: its summary, or the first line of a body that comes without one.
pub(crate) fn subject_of(summary: &str, body: &str) -> String {
    if !summary.is_empty() {
        return summary.into();
    }
    body.lines().map(|line| to_opening(line, MAX_SUBJECT)).find(|line| has_words(line)).unwrap_or_default()
}

pub(super) fn clip(mut text: String, most: usize) -> String {
    if text.len() > most {
        let end = (0..=most).rev().find(|at| text.is_char_boundary(*at)).unwrap_or_default();
        text.truncate(end);
        // What was cut off is not held on to.
        text.shrink_to_fit();
    }
    text
}

// A line of characters that are all drawn as nothing is none.
pub(super) fn line_at(document: &str, path: &[&str]) -> Option<String> {
    let line = words_at(document, path).map(|text| clip(to_one_line(&text), MAX_LINE))?;
    line.split(' ').any(|word| cells_of(word) > 0).then_some(line)
}

fn is_true_at(document: &str, path: &[&str]) -> bool {
    value_at(document, path) == Some("true")
}

fn time_at(document: &str, path: &[&str]) -> Option<u64> {
    text_at(document, path).and_then(parse_ms)
}

fn to_choice(document: &str) -> Option<Choice> {
    // A choice whose label shows nothing is offered by its key.
    let label = line_at(document, &["label"]).or_else(|| {
        text_at(document, &["label"])?;
        line_at(document, &["id"])
    })?;
    // The key goes back as it came, so one too long to keep is no choice.
    let written = text_at(document, &["id"]).or_else(|| text_at(document, &["label"]))?;
    let key = Some(unescape(written)).filter(|key| !key.is_empty() && key.len() <= MAX_LINE)?;
    Some(Choice { key, label, description: words_at(document, &["description"]).map(|text| clip(text, MAX_LINE)) })
}

fn to_link(document: &str) -> Option<Link> {
    Some(Link { address: line_at(document, &["href"])?, title: line_at(document, &["title"]) })
}

pub(super) fn to_reply(document: &str) -> Option<Reply> {
    document.starts_with('{').then(|| Reply {
        by: Party {
            handle: line_at(document, &["by"]).unwrap_or_default(),
            name: line_at(document, &["by_name"]),
            picture: None,
        },
        at_ms: time_at(document, &["at"]),
        choice: words_at(document, &["choice"]).map(|key| clip(key, MAX_LINE)),
        text: words_at(document, &["text"]).map(|text| clip(text, MAX_TEXT)),
    })
}

impl Exchange {
    /// Reads an exchange out of the server's JSON: what it does not say has a plain value, and none is read of what names no exchange.
    pub(super) fn parse(document: &str) -> Option<Exchange> {
        if !is_object(document) {
            return None;
        }
        let id = text_at(document, &["id"]).filter(|id| is_id(id))?.into();
        let party = |handle: &str, name: &str, picture: &str| Party {
            handle: line_at(document, &[handle]).unwrap_or_default(),
            name: line_at(document, &[name]),
            picture: text_at(document, &[picture]).map(unescape).filter(|address| is_plain_word(address)),
        };
        let message = |name: &str| words_at(document, &["message", name]);
        let created_ms = time_at(document, &["created"]).unwrap_or_default();
        let updated_ms = time_at(document, &["updated"]).unwrap_or(created_ms);
        let revision = number_at(document, &["revision"]).unwrap_or(1);
        Some(Exchange {
            id,
            standing: Standing::parse(text_at(document, &["state"]).unwrap_or_default()),
            is_question: is_true_at(document, &["question"]),
            is_ongoing: is_true_at(document, &["ongoing"]),
            from: party("from", "from_name", "from_picture"),
            to: party("to", "to_name", "to_picture"),
            is_to_group: is_true_at(document, &["to_group"]),
            summary: line_at(document, &["message", "summary"]).unwrap_or_default(),
            body: message("body").map(|body| clip(body, MAX_TEXT)).unwrap_or_default(),
            prompt: line_at(document, &["message", "prompt"]),
            choices: items(document, &["message", "choices"]).filter_map(to_choice).take(MAX_ITEMS).collect(),
            links: items(document, &["message", "link"]).filter_map(to_link).take(MAX_ITEMS).collect(),
            attachments: items(document, &["message", "attachments"]).count(),
            urgency: Urgency::parse(text_at(document, &["message", "urgency"]).unwrap_or_default()),
            reply: value_at(document, &["reply"]).and_then(to_reply),
            revision,
            created_ms,
            updated_ms,
            started_ms: time_at(document, &["started"]),
            until_ms: time_at(document, &["until"]),
            ended_ms: time_at(document, &["ended"]),
            ended_by: line_at(document, &["ended_by"]),
            expires_ms: time_at(document, &["expires"]),
            is_waiting: is_true_at(document, &["waiting"]),
            is_replyable: is_true_at(document, &["replyable"]),
            alerted: number_at(document, &["alerted"]).unwrap_or(revision),
            alerted_ms: time_at(document, &["alerted_at"]).unwrap_or(updated_ms),
            repeats: number_at(document, &["repeats"]).unwrap_or_default(),
            replaces: text_at(document, &["replaces"]).filter(|id| is_id(id)).map(String::from),
            is_read: match value_at(document, &["read"]) {
                Some("true") => Some(true),
                Some("false") => Some(false),
                _ => None,
            },
        })
    }

    /// What it is about, empty where it has no words.
    pub(super) fn subject(&self) -> String {
        subject_of(&self.summary, &self.body)
    }

    /// True while it asks or lasts, by its standing alone.
    pub(super) fn is_open(&self) -> bool {
        self.standing == Standing::Open
    }

    // True where the reply it has is this one, made by the owner.
    pub(super) fn has_reply(&self, by: &str, answer: &Answer) -> bool {
        self.reply.as_ref().is_some_and(|reply| {
            reply.by.handle == by
                && match answer {
                    Answer::Choice(key) => reply.choice.as_ref() == Some(key) && reply.text.is_none(),
                    Answer::Text(text) => reply.text.as_ref() == Some(text) && reply.choice.is_none(),
                }
        })
    }
}

/// Reads the exchanges of a list's answer, those that do not read left out; none where the answer is no list.
pub(super) fn parse_list(document: &str) -> Option<Vec<Exchange>> {
    is_object(document).then(|| items(document, &["exchanges"]).filter_map(Exchange::parse).collect())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use alloc::format;

    pub(in super::super) const QUESTION: &str = r#"{"id":"01HV-q","url":"https://transom.example.com/exchanges/01HV-q","state":"open","question":true,"created":"2026-10-16T14:02:00Z","message":{"summary":"Deploy the\nsite?","body":"The *build* passed.","prompt":"Shall I?","choices":[{"label":"Yes","id":"yes","description":"Now"},{"label":"Later \"tonight\""},{"id":"nameless"}],"link":[{"href":"https://ci.example.com/7","title":"Build 7"},{"title":"no address"}],"urgency":"high","disposition":"question","attachments":null},"reply":null,"waiting":true,"replyable":true,"from":"@deployer","from_name":"Deploy Agent","from_picture":null,"to":"@sam","to_name":"Sam","to_picture":null,"to_group":false,"expires":"2026-10-16T15:02:00Z","ongoing":false,"started":"2026-10-16T14:02:00Z","updated":"2026-10-16T14:02:00Z","revision":1,"until":null,"ended":null,"ended_by":null,"alerted":1,"alerted_at":"2026-10-16T14:02:00Z","read":false}"#;

    // An exchange as `fields` say, each a member of its JSON, from `@deployer` to `@sam`.
    pub(in super::super) fn exchange(id: &str, fields: &str) -> Exchange {
        let comma = if fields.is_empty() { "" } else { "," };
        let document = format!(r#"{{"id":"{id}","from":"@deployer","to":"@sam"{comma}{fields}}}"#);
        Exchange::parse(&document).unwrap()
    }

    #[test]
    fn question_read() {
        let question = Exchange::parse(QUESTION).unwrap();
        assert_eq!(
            (question.id.as_str(), question.standing, question.urgency),
            ("01HV-q", Standing::Open, Urgency::High)
        );
        assert!(question.is_question && question.is_waiting && question.is_replyable && !question.is_ongoing);
        assert_eq!((question.from.handle.as_str(), question.from.name.as_deref()), ("@deployer", Some("Deploy Agent")));
        assert_eq!((question.summary.as_str(), question.body.as_str()), ("Deploy the site?", "The *build* passed."));
        assert_eq!(question.prompt.as_deref(), Some("Shall I?"));
        assert_eq!(
            question.choices,
            [
                Choice { key: "yes".into(), label: "Yes".into(), description: Some("Now".into()) },
                Choice { key: "Later \"tonight\"".into(), label: "Later \"tonight\"".into(), description: None }
            ],
            "a choice's key is its id, else its label, and one without a label is none"
        );
        assert_eq!(
            question.links,
            [Link { address: "https://ci.example.com/7".into(), title: Some("Build 7".into()) }]
        );
        assert_eq!((question.created_ms, question.expires_ms), (1_792_159_320_000, Some(1_792_162_920_000)));
        assert_eq!((question.reply.is_none(), question.until_ms, question.attachments), (true, None, 0));
        assert_eq!((question.revision, question.alerted, question.is_read), (1, 1, Some(false)));
    }

    #[test]
    fn little_said_reads_plain() {
        let little = Exchange::parse(r#"{"id":"a","state":"mislaid","message":{"urgency":"dire"},"new":[1]}"#).unwrap();
        assert_eq!(
            (little.standing, little.urgency),
            (Standing::Closed, Urgency::Normal),
            "words to come are tolerated"
        );
        assert_eq!((little.revision, little.alerted, little.updated_ms, little.is_read), (1, 1, 0, None));
        assert!(!little.is_waiting && !little.is_replyable && little.choices.is_empty() && little.links.is_empty());
        let odd =
            r#"{"id":"a","state":7,"message":[],"reply":"yes","revision":-1,"from":{},"read":"true","created":"now"}"#;
        assert_eq!(Exchange::parse(odd).map(|odd| (odd.reply, odd.revision, odd.is_read)), Some((None, 1, None)));
    }

    #[test]
    fn unreadable_is_none() {
        for text in ["", "null", "[]", "{", "{}", r#"{"id":7}"#, r#"{"id":"../a"}"#, r#"{"id":""}"#, r#"{"id":"a"} x"#]
        {
            assert_eq!(Exchange::parse(text), None, "{text}");
        }
        let deep = format!(r#"{{"id":"a","x":{}{}}}"#, "[".repeat(100_000), "]".repeat(100_000));
        assert_eq!(Exchange::parse(&deep), None, "nested past what is followed");
    }

    #[test]
    fn long_texts_clipped() {
        let body = "\u{E9}".repeat(MAX_TEXT);
        let long = exchange("a", &format!(r#""message":{{"body":"{body}","summary":"{body}"}}"#));
        assert!(long.body.len() <= MAX_TEXT && long.summary.len() <= MAX_LINE && body.starts_with(&long.body));
        let choices = format!(r#""message":{{"choices":[{}{{}}]}}"#, r#"{"label":"a"},"#.repeat(MAX_ITEMS + 1));
        assert_eq!(exchange("a", &choices).choices.len(), MAX_ITEMS);
        let long_key = format!(r#""message":{{"choices":[{{"label":"a","id":"{body}"}}]}}"#);
        assert!(exchange("a", &long_key).choices.is_empty(), "a key is sent back whole or not at all");
    }

    #[test]
    fn list_read() {
        let list = parse_list(&format!(r#"{{"exchanges":[{QUESTION},{{"id":7}},{{"id":"b"}}]}}"#)).unwrap();
        assert_eq!(list.iter().map(|exchange| exchange.id.as_str()).collect::<Vec<_>>(), ["01HV-q", "b"]);
        assert_eq!(parse_list(r#"{"exchanges":null}"#), Some(Vec::new()));
        assert_eq!((parse_list("[]"), parse_list("<html>")), (None, None));
    }

    #[test]
    fn own_reply_known() {
        let replied = |reply: &str| exchange("a", &format!(r#""state":"replied","reply":{reply}"#));
        let (yes, words) = (Answer::Choice("yes".into()), Answer::Text("At noon".into()));
        assert!(replied(r#"{"by":"@sam","choice":"yes"}"#).has_reply("@sam", &yes));
        assert!(replied(r#"{"by":"@sam","text":"At noon"}"#).has_reply("@sam", &words));
        assert!(!replied(r#"{"by":"@sam","choice":"no"}"#).has_reply("@sam", &yes), "another answer");
        assert!(!replied(r#"{"by":"@alex","choice":"yes"}"#).has_reply("@sam", &yes), "another's answer");
        assert!(!replied("null").has_reply("@sam", &yes));
    }

    #[test]
    fn debug_hides_words() {
        let mut question = Exchange::parse(QUESTION).unwrap();
        question.reply = to_reply(r#"{"by":"@sam","text":"secret"}"#);
        assert_eq!(format!("{question:?}"), "Exchange { standing: Open, revision: 1, is_read: Some(false), .. }");
        assert_eq!(
            format!("{:?} {:?} {:?}", question.reply, question.choices[0], Answer::Text("secret".into())),
            "Some(Reply { .. }) Choice { .. } Answer { .. }"
        );
    }

    #[test]
    fn long_texts_are_let_go_of_whole() {
        let long = "x".repeat(1_000_000);
        let clipped = exchange("a", &format!(r#""message":{{"body":"{long}","summary":"{long}"}}"#));
        assert!(clipped.body.capacity() <= MAX_TEXT && clipped.summary.capacity() <= MAX_LINE);
    }

    #[test]
    fn lines_that_show_nothing_are_none() {
        let hidden = exchange(
            "a",
            r#""from":"@sam","from_name":"\u200b \u202e","message":{"summary":"\u200b","choices":[{"id":"yes","label":"\u2060"},{"id":"nameless"}]}"#,
        );
        assert_eq!((hidden.from.name, hidden.summary.as_str()), (None, ""));
        let labels: Vec<&str> = hidden.choices.iter().map(|choice| choice.label.as_str()).collect();
        assert_eq!(labels, ["yes"], "a choice is offered by its key where its label shows nothing");
    }
}
