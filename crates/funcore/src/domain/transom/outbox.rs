//! What the owner did that the server has not taken yet: answers, messages of their own, ends and read marks, kept in a file until it has, and beside them the answers and messages it did not take, until the owner lets go of them.

use super::exchange::{Answer, Party};
use super::message::{Contact, Message, is_handle};
use super::screens::{Farewell, Loss, Posted, Unused};
use super::service::{Request, is_id};
use super::session::Session;
use crate::base::json::{escape, is_object, items, number_at, text_at, unescape, value_at};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

// The most read marks one request carries.
const MAX_READS: usize = 100;
// What a message goes by for which no key could be drawn: it is never sent.
const KEYLESS: &str = "keyless";

/// One thing to tell the server.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Deed {
    // An answer to the revision the owner saw, which goes out the same however often it is sent.
    Answer { revision: u64, answer: Answer },
    End,
    Mark(bool),
    // A message of the owner's own. Its item goes by the key the server takes it once under, and by no id until that is drawn.
    Send(Message),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) id: String,
    pub(super) deed: Deed,
}

// A message the server did not take, and where its recipient moved to, as `Posted` tells it.
#[derive(Clone, PartialEq, Eq)]
struct Refused {
    message: Message,
    moved: Option<String>,
}

/// What of the outbox goes out in one request.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Parcel {
    One(Item),
    // The marks of all these exchanges as read.
    Reads(Vec<String>),
}

/// The things to tell the server, the oldest first, and what it did not take, by its exchange.
#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Outbox {
    items: Vec<Item>,
    unused: BTreeMap<String, Unused>,
    // The messages the server did not take, by their keys.
    refused: BTreeMap<String, Refused>,
    // The server could not take what is no read mark, and the read marks have not had their turn since.
    is_reads_turn: bool,
}

// The words of the file for why an answer was not taken.
const LOSSES: [(Loss, &str); 4] = [
    (Loss::AnsweredFirst, "answered-first"),
    (Loss::Changed, "changed"),
    (Loss::Closed, "closed"),
    (Loss::Refused, "refused"),
];

fn to_unused(document: &str) -> Option<(String, Unused)> {
    let Item { id, deed } = Item::parse(document)?;
    let word = text_at(document, &["loss"])?;
    let (loss, _) = *LOSSES.iter().find(|(_, name)| *name == word)?;
    let answer = match deed {
        Deed::Answer { answer, .. } => Some(answer),
        Deed::End => None,
        Deed::Mark(_) | Deed::Send(_) => return None,
    };
    Some((id, Unused { loss, answer }))
}

fn unused_text((id, unused): (&String, &Unused)) -> String {
    // The revision an answer was to is of no use any more.
    let deed = unused.answer.clone().map_or(Deed::End, |answer| Deed::Answer { revision: 0, answer });
    let item = Item { id: id.clone(), deed }.to_text();
    let word = LOSSES.iter().find(|(loss, _)| *loss == unused.loss).map_or("", |(_, word)| word);
    format!(r#"{{"loss":"{word}",{}"#, &item[1..])
}

fn to_refused(document: &str) -> Option<(String, Refused)> {
    let (key, message) = Item::parse(document)?.into_message()?;
    Some((key, Refused { message, moved: text_at(document, &["moved"]).map(unescape) }))
}

fn refused_text((key, refused): (&String, &Refused)) -> String {
    let item = Item { id: key.clone(), deed: Deed::Send(refused.message.clone()) }.to_text();
    match &refused.moved {
        Some(moved) => format!(r#"{{"moved":"{}",{}"#, escape(moved), &item[1..]),
        None => item,
    }
}

/// The file's text once a sign-in ended with answers the server never took: how many, and nothing of what they said.
pub(super) fn farewell_text(farewell: Farewell) -> String {
    format!(r#"{{"over":{},"dropped":{}}}"#, farewell.is_over, farewell.dropped)
}

pub(super) fn parse_farewell(text: &str) -> Option<Farewell> {
    let dropped = is_object(text).then(|| number_at::<usize>(text, &["dropped"])).flatten()?;
    Some(Farewell { is_over: value_at(text, &["over"]) == Some("true"), dropped })
}

impl Item {
    fn parse(document: &str) -> Option<Item> {
        let id = text_at(document, &["id"]).filter(|id| is_id(id))?.into();
        let field = |name: &str| text_at(document, &[name]).map(unescape);
        let revision = || number_at(document, &["revision"]);
        let deed = match text_at(document, &["kind"])? {
            "choice" => Deed::Answer { revision: revision()?, answer: Answer::Choice(field("choice")?) },
            "text" => Deed::Answer { revision: revision()?, answer: Answer::Text(field("text")?) },
            "end" => Deed::End,
            "read" => Deed::Mark(value_at(document, &["read"])? == "true"),
            "message" => Deed::Send(Message {
                to: Party { handle: field("to").filter(|to| is_handle(to))?, name: field("name"), picture: None },
                text: field("text")?,
                is_question: value_at(document, &["question"]) == Some("true"),
            }),
            _ => return None,
        };
        Some(Item { id, deed })
    }

    fn to_text(&self) -> String {
        let deed = match &self.deed {
            Deed::Answer { revision, answer: Answer::Choice(key) } => {
                format!(r#""kind":"choice","choice":"{}","revision":{revision}"#, escape(key))
            }
            Deed::Answer { revision, answer: Answer::Text(text) } => {
                format!(r#""kind":"text","text":"{}","revision":{revision}"#, escape(text))
            }
            Deed::End => r#""kind":"end""#.into(),
            Deed::Mark(is_read) => format!(r#""kind":"read","read":{is_read}"#),
            Deed::Send(Message { to, text, is_question }) => {
                let name = to.name.as_ref().map(|name| format!(r#""name":"{}","#, escape(name))).unwrap_or_default();
                let (to, text) = (escape(&to.handle), escape(text));
                format!(r#""kind":"message","to":"{to}",{name}"text":"{text}","question":{is_question}"#)
            }
        };
        format!(r#"{{"id":"{}",{deed}}}"#, escape(&self.id))
    }

    fn into_message(self) -> Option<(String, Message)> {
        match self.deed {
            Deed::Send(message) => Some((self.id, message)),
            _ => None,
        }
    }

    fn is_kind_of(&self, id: &str, deed: &Deed) -> bool {
        self.id == id && core::mem::discriminant(&self.deed) == core::mem::discriminant(deed)
    }
}

impl Outbox {
    /// Reads the outbox kept for `session`; one of another session's is none.
    pub(super) fn parse(text: &str, session: &Session) -> Outbox {
        let is_own = is_object(text) && text_at(text, &["session"]).map(unescape) == Some(binding(session));
        if !is_own {
            return Outbox::default();
        }
        Outbox {
            items: items(text, &["items"]).filter_map(Item::parse).collect(),
            unused: items(text, &["unused"]).filter_map(to_unused).collect(),
            refused: items(text, &["refused"]).filter_map(to_refused).collect(),
            is_reads_turn: false,
        }
    }

    pub(super) fn to_text(&self, session: &Session) -> String {
        let items: Vec<String> = self.items.iter().map(Item::to_text).collect();
        let unused: Vec<String> = self.unused.iter().map(unused_text).collect();
        let refused = self.refused.iter().map(refused_text).collect::<Vec<_>>().join(",");
        // Said only where there is one.
        let refused = if refused.is_empty() { refused } else { format!(r#""refused":[{refused}],"#) };
        let session = escape(&binding(session));
        format!(r#"{{"session":"{session}","unused":[{}],{refused}"items":[{}]}}"#, unused.join(","), items.join(","))
    }

    /// Adds what the owner did; false where nothing changes, as an answer stands until the server has settled it. A mark takes the place of an earlier one.
    pub(super) fn put(&mut self, item: Item) -> bool {
        let earlier = self.items.iter().position(|kept| kept.is_kind_of(&item.id, &item.deed));
        match (earlier, &item.deed) {
            (Some(at), Deed::Mark(_)) if self.items[at] != item => drop(self.items.remove(at)),
            (Some(_), _) => return false,
            (None, _) => {}
        }
        self.items.push(item);
        true
    }

    /// Adds a message, whose key is yet to be drawn.
    pub(super) fn post(&mut self, message: Message) {
        self.items.push(Item { id: String::new(), deed: Deed::Send(message) });
    }

    /// True while a message waits for its key.
    pub(super) fn needs_key(&self) -> bool {
        self.items.iter().any(|item| item.id.is_empty())
    }

    /// Gives the message that waits for one the key just drawn; where none could be, it stands as not taken.
    pub(super) fn take_key(&mut self, key: Option<String>) {
        let Some(at) = self.items.iter().position(|item| item.id.is_empty()) else { return };
        match key {
            Some(key) => self.items[at].id = key,
            None => {
                if let Some((_, message)) = self.items.remove(at).into_message() {
                    self.refuse(KEYLESS.into(), message, None);
                }
            }
        }
    }

    /// Notes that the server did not take a message, which stands for the owner to change or to let go of; `moved` as `Posted` tells it.
    pub(super) fn refuse(&mut self, key: String, message: Message, moved: Option<String>) {
        self.refused.insert(key, Refused { message, moved });
    }

    /// The owner's messages that are not at the server: those it did not take, then those on their way.
    pub(super) fn posted(&self) -> Vec<Posted> {
        let refused = self.refused.iter().map(|(key, refused)| Posted {
            key: key.clone(),
            message: refused.message.clone(),
            is_refused: true,
            moved: refused.moved.clone(),
        });
        let sending = self.items.iter().filter_map(|item| match &item.deed {
            Deed::Send(message) if !item.id.is_empty() => {
                Some(Posted { key: item.id.clone(), message: message.clone(), is_refused: false, moved: None })
            }
            _ => None,
        });
        refused.chain(sending).collect()
    }

    /// Whom the messages that are not at the server are to, whom the last one is to first; one who goes by another name now by that.
    pub(super) fn people(&self) -> Vec<Contact> {
        let mut people: Vec<Contact> = Vec::new();
        for Posted { message, moved, .. } in self.posted().into_iter().rev() {
            let party = message.to.moved_to(moved.as_deref());
            if is_handle(&party.handle) && people.iter().all(|known| known.party.handle != party.handle) {
                people.push(Contact { party, is_group: false, picture: None });
            }
        }
        people
    }

    /// Takes away what the server settled; a mark made anew meanwhile stays.
    pub(super) fn settle(&mut self, parcel: &Parcel) {
        self.is_reads_turn = false;
        self.items.retain(|item| match parcel {
            Parcel::One(settled) => item != settled,
            Parcel::Reads(ids) => item.deed != Deed::Mark(true) || !ids.contains(&item.id),
        });
    }

    /// Has the exchanges of a parcel wait behind all others, which the server could not take now; what is of one exchange keeps its order.
    pub(super) fn defer(&mut self, parcel: &Parcel) {
        self.is_reads_turn = matches!(parcel, Parcel::One(_));
        let is_of = |item: &Item| match parcel {
            Parcel::One(late) => item.id == late.id,
            Parcel::Reads(ids) => ids.contains(&item.id),
        };
        self.items.sort_by_key(is_of);
    }

    /// Notes that the server did not take what the owner did.
    pub(super) fn note_unused(&mut self, id: String, unused: Unused) {
        self.unused.insert(id, unused);
    }

    /// Lets go of an answer or a message that was not taken; true where there was one.
    pub(super) fn let_go(&mut self, id: &str) -> bool {
        self.unused.remove(id).is_some() || self.refused.remove(id).is_some()
    }

    pub(super) fn unused_of(&self, id: &str) -> Option<&Unused> {
        self.unused.get(id)
    }

    /// The exchanges whose answers were not taken.
    pub(super) fn all_unused(&self) -> impl Iterator<Item = &String> {
        self.unused.keys()
    }

    /// The next to send: the oldest that is no read mark, else the read marks together, which go first after one the server could not take.
    pub(super) fn next(&self) -> Option<Parcel> {
        let is_read = |item: &&Item| item.deed == Deed::Mark(true);
        let reads: Vec<String> =
            self.items.iter().filter(is_read).take(MAX_READS).map(|item| item.id.clone()).collect();
        let reads = (!reads.is_empty()).then_some(Parcel::Reads(reads));
        let one = self.items.iter().find(|item| !is_read(item)).cloned().map(Parcel::One);
        if self.is_reads_turn { reads.or(one) } else { one.or(reads) }
    }

    /// The answer to the exchange on its way.
    pub(super) fn answer_to(&self, id: &str) -> Option<&Answer> {
        self.items.iter().filter(|item| item.id == id).find_map(|item| match &item.deed {
            Deed::Answer { answer, .. } => Some(answer),
            _ => None,
        })
    }

    pub(super) fn is_ending(&self, id: &str) -> bool {
        self.items.iter().any(|item| item.id == id && item.deed == Deed::End)
    }

    /// Whether the owner marked the exchange read or unread since the server last heard, which counts before what the server says.
    pub(super) fn mark_of(&self, id: &str) -> Option<bool> {
        self.items.iter().filter(|item| item.id == id).find_map(|item| match item.deed {
            Deed::Mark(is_read) => Some(is_read),
            _ => None,
        })
    }

    /// True where an answer or an end of the exchange is on its way.
    pub(super) fn has_word_of(&self, id: &str) -> bool {
        self.answer_to(id).is_some() || self.is_ending(id)
    }

    /// How many answers, messages and ends are on their way.
    pub(super) fn unsent(&self) -> usize {
        self.items.iter().filter(|item| !matches!(item.deed, Deed::Mark(_))).count()
    }
}

// What an outbox belongs to: the server, and the id made for this one sign-in there, which is one person's.
fn binding(session: &Session) -> String {
    format!("{} {}", session.server.to_origin(), session.device)
}

impl Parcel {
    pub(super) const fn is_message(&self) -> bool {
        matches!(self, Parcel::One(Item { deed: Deed::Send(_), .. }))
    }

    pub(super) fn to_request(&self, session: &Session) -> Request {
        match self {
            Parcel::Reads(ids) => Request::mark_read(session, ids.iter().map(String::as_str)),
            Parcel::One(Item { id, deed }) => match deed {
                Deed::Answer { revision, answer } => Request::reply(session, id, *revision, answer),
                Deed::End => Request::end(session, id),
                Deed::Mark(true) => Request::mark_read(session, core::iter::once(id.as_str())),
                Deed::Mark(false) => Request::mark_unread(session, id),
                Deed::Send(message) => Request::send(session, id, message),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::transom::message::tests::message;
    use crate::domain::transom::session::DEVICE_BYTES;
    use crate::domain::transom::session::tests::session;

    fn choice(id: &str, key: &str) -> Item {
        Item { id: id.into(), deed: Deed::Answer { revision: 2, answer: Answer::Choice(key.into()) } }
    }

    fn item(id: &str, deed: Deed) -> Item {
        Item { id: id.into(), deed }
    }

    fn filled(items: impl IntoIterator<Item = Item>) -> Outbox {
        let mut outbox = Outbox::default();
        for item in items {
            assert!(outbox.put(item));
        }
        outbox
    }

    #[test]
    fn outbox_reads_back() {
        let words = Deed::Answer { revision: 1, answer: Answer::Text("At \"noon\"\n\u{1F355}".into()) };
        let outbox = filled([
            choice("a", "yes"),
            item("b", words),
            item("c", Deed::End),
            item("c", Deed::Mark(true)),
            item("d", Deed::Mark(false)),
        ]);
        assert!(Outbox::parse(&outbox.to_text(&session()), &session()) == outbox);
        assert!(Outbox::parse("", &session()) == Outbox::default() && Outbox::parse("{", &session()).next().is_none());
    }

    #[test]
    fn unused_answers_read_back() {
        let mut outbox = Outbox::default();
        for ((loss, _), id) in LOSSES.into_iter().zip(["a", "b", "c", "d"]) {
            outbox.note_unused(id.into(), Unused { loss, answer: Some(Answer::Text("At \"noon\"".into())) });
        }
        outbox.note_unused("e".into(), Unused { loss: Loss::Closed, answer: None });
        outbox.note_unused("f".into(), Unused { loss: Loss::Closed, answer: Some(Answer::Choice("yes".into())) });
        assert!(Outbox::parse(&outbox.to_text(&session()), &session()) == outbox);
        assert!(outbox.let_go("a") && !outbox.let_go("a") && outbox.unused_of("a").is_none());
        let farewell = Farewell { is_over: false, dropped: 3 };
        assert_eq!(parse_farewell(&farewell_text(farewell)), Some(farewell));
        assert_eq!(parse_farewell(&outbox.to_text(&session())), None);
    }

    #[test]
    fn messages_read_back() {
        let mut outbox = filled([choice("a", "yes")]);
        assert!(
            !outbox.to_text(&session()).contains("refused"),
            "a file without a refused message says nothing of one"
        );
        outbox.post(message("@kay", "Lunch \"now\"?\n", true));
        outbox.post(message("@ops", "Done.", false));
        assert!(outbox.needs_key() && outbox.posted().is_empty());
        outbox.take_key(Some("k1".into()));
        outbox.take_key(None);
        assert!(!outbox.needs_key());
        let posted = outbox.posted();
        let told: Vec<_> = posted.iter().map(|it| (it.key.as_str(), it.message.text.as_str(), it.is_refused)).collect();
        assert_eq!(told, [("keyless", "Done.", true), ("k1", "Lunch \"now\"?\n", false)]);
        outbox.refuse("k2".into(), message("@kay", "Supper?", true), Some("@kaye".into()));
        assert!(Outbox::parse(&outbox.to_text(&session()), &session()) == outbox);
        assert_eq!(outbox.posted()[0].moved.as_deref(), Some("@kaye"), "why it was not taken outlasts a restart");
        assert_eq!(outbox.unsent(), 2, "the answer and the message on its way");
        assert!(outbox.let_go("keyless") && !outbox.let_go("k1"), "one on its way is not taken back");
    }

    #[test]
    fn message_to_no_name_is_not_read() {
        let mut outbox = Outbox::default();
        outbox.post(message("@../exchanges", "Lunch?", true));
        outbox.take_key(Some("k1".into()));
        assert!(Outbox::parse(&outbox.to_text(&session()), &session()).next().is_none());
    }

    #[test]
    fn deferred_exchange_waits_behind_the_others() {
        let mut outbox = filled([item("a", Deed::Mark(false)), choice("a", "yes"), choice("b", "no")]);
        let first = outbox.next().unwrap();
        outbox.defer(&first);
        let mut ids = Vec::new();
        while let Some(Parcel::One(item)) = outbox.next() {
            ids.push(item.id.clone());
            outbox.settle(&Parcel::One(item));
        }
        assert_eq!(ids, ["b", "a", "a"]);
    }

    #[test]
    fn outbox_of_another_session_is_none() {
        let text = filled([choice("a", "yes")]).to_text(&session());
        let again = Session::new(session().server, session().token, [8; DEVICE_BYTES]);
        assert_eq!(Outbox::parse(&text, &again).unsent(), 0, "a sign-in made anew, whoever it is of");
        let elsewhere =
            Session { server: super::super::pairing::to_server("https://other.example.com").unwrap(), ..session() };
        assert_eq!(Outbox::parse(&text, &elsewhere).unsent(), 0);
        let renamed = Session { name: Some("samuel".into()), ..session() };
        assert_eq!(Outbox::parse(&text, &renamed).unsent(), 1, "the same person by another name");
    }

    #[test]
    fn first_answer_stands_and_last_mark() {
        let mut outbox = filled([choice("a", "yes"), item("a", Deed::End), item("a", Deed::Mark(true))]);
        assert!(!outbox.put(choice("a", "no")) && !outbox.put(item("a", Deed::End)));
        assert!(!outbox.put(item("a", Deed::Mark(true))), "the same mark is no change");
        assert!(outbox.put(item("a", Deed::Mark(false))) && outbox.put(choice("b", "no")));
        assert!(outbox.answer_to("a") == Some(&Answer::Choice("yes".into())) && outbox.answer_to("c").is_none());
        assert_eq!((outbox.mark_of("a"), outbox.mark_of("b")), (Some(false), None));
        assert!(outbox.is_ending("a") && !outbox.is_ending("b") && outbox.has_word_of("b") && !outbox.has_word_of("c"));
        assert_eq!(outbox.unsent(), 3, "marks are no answers");
    }

    #[test]
    fn oldest_first_reads_together() {
        let reads = ["a", "b"].map(|id| item(id, Deed::Mark(true)));
        let mut outbox = filled(reads.into_iter().chain([item("c", Deed::Mark(false)), choice("a", "yes")]));
        let mut sent = Vec::new();
        while let Some(parcel) = outbox.next() {
            sent.push(parcel.to_request(&session()).target.path);
            outbox.settle(&parcel);
        }
        assert_eq!(sent, ["/exchanges/c/@sam", "/exchanges/a/reply", "/@sam/read"]);
    }

    #[test]
    fn mark_made_meanwhile_stays() {
        let mut outbox = filled([item("a", Deed::Mark(true))]);
        let parcel = outbox.next().unwrap();
        assert!(outbox.put(item("a", Deed::Mark(false))));
        outbox.settle(&parcel);
        assert_eq!(outbox.mark_of("a"), Some(false));
    }

    #[test]
    fn many_reads_in_parts() {
        let ids: Vec<String> = (0..=MAX_READS).map(|number| format!("e{number}")).collect();
        let mut outbox = filled(ids.iter().map(|id| item(id, Deed::Mark(true))));
        let first = outbox.next().unwrap();
        outbox.settle(&first);
        assert!(outbox.next() == Some(Parcel::Reads(ids[MAX_READS..].to_vec())));
    }
}
