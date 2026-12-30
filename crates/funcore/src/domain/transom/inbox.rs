//! The exchanges the R1 holds, and the rows its inbox shows of them.

use super::exchange::{Exchange, Party, Standing, Urgency};
use super::message::{Contact, SERVER, is_handle};
use super::outbox::Outbox;
use super::screens::{Part, Row};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;

// The most exchanges held: the three lists whole, and some the feed told since.
const MAX_HELD: usize = 300;

/// The exchanges held, by their ids.
#[derive(Default)]
pub(super) struct Inbox {
    held: BTreeMap<String, Exchange>,
}

/// Whether the owner has it unread: what they marked here counts before what the server said.
pub(super) fn is_unread(exchange: &Exchange, outbox: &Outbox) -> bool {
    outbox.mark_of(&exchange.id).or(exchange.is_read) == Some(false)
}

/// True while it waits on the owner and no answer is on its way.
pub(super) fn is_waiting(exchange: &Exchange, outbox: &Outbox) -> bool {
    exchange.is_waiting && exchange.is_open() && outbox.answer_to(&exchange.id).is_none()
}

/// True where the owner may answer it now.
pub(super) fn can_answer(exchange: &Exchange, outbox: &Outbox) -> bool {
    exchange.is_replyable && exchange.is_open() && outbox.answer_to(&exchange.id).is_none()
}

/// True where the owner may end it now: an ongoing exchange they sent or received.
pub(super) fn can_end(exchange: &Exchange, outbox: &Outbox, me: &str) -> bool {
    let is_party = exchange.from.handle == me || exchange.is_read.is_some();
    is_party && exchange.is_ongoing && exchange.is_open() && !outbox.is_ending(&exchange.id)
}

/// True where someone else answered what the owner sent.
pub(super) fn is_answered_to(exchange: &Exchange, me: &str) -> bool {
    exchange.from.handle == me && exchange.reply.as_ref().is_some_and(|reply| reply.by.handle != me)
}

/// True where the owner has not read what someone answered them.
pub(super) fn is_news(exchange: &Exchange, outbox: &Outbox, me: &str) -> bool {
    exchange.standing == Standing::Replied && is_answered_to(exchange, me) && is_unread(exchange, outbox)
}

/// Who sent it, or, of one the owner sent, whom it went to.
pub(super) fn party_of<'a>(exchange: &'a Exchange, me: &str) -> &'a Party {
    if exchange.from.handle == me { &exchange.to } else { &exchange.from }
}

impl Inbox {
    pub(super) fn get(&self, id: &str) -> Option<&Exchange> {
        self.held.get(id)
    }

    pub(super) fn get_mut(&mut self, id: &str) -> Option<&mut Exchange> {
        self.held.get_mut(id)
    }

    pub(super) fn remove(&mut self, id: &str) {
        self.held.remove(id);
    }

    pub(super) fn all(&self) -> impl Iterator<Item = &Exchange> {
        self.held.values()
    }

    /// Takes a copy of an exchange, unless a later revision of it is held; true where the copy is of a later revision than the one held.
    pub(super) fn merge(&mut self, mut copy: Exchange) -> bool {
        let earlier = self.held.get(&copy.id);
        if earlier.is_some_and(|held| held.revision > copy.revision) {
            return false;
        }
        let is_later = earlier.is_some_and(|held| held.revision < copy.revision);
        copy.is_read = copy.is_read.or(earlier.and_then(|held| held.is_read));
        self.held.insert(copy.id.clone(), copy);
        if self.held.len() > MAX_HELD {
            let oldest = self.held.values().min_by_key(|exchange| (exchange.is_open(), exchange.updated_ms));
            if let Some(id) = oldest.map(|exchange| exchange.id.clone()) {
                self.held.remove(&id);
            }
        }
        is_later
    }

    /// Whom the owner's exchanges are with, the newest first: those they can write to as far as the inbox tells.
    pub(super) fn people(&self, me: &str) -> Vec<Contact> {
        let mut held: Vec<&Exchange> = self.held.values().collect();
        held.sort_by_key(|exchange| Reverse(exchange.updated_ms));
        let mut people: Vec<Contact> = Vec::new();
        for exchange in held {
            let party = party_of(exchange, me);
            let is_known = people.iter().any(|known| known.party.handle == party.handle);
            if !is_known && ![me, SERVER].contains(&party.handle.as_str()) && is_handle(&party.handle) {
                let is_group = exchange.is_to_group && exchange.from.handle == me;
                people.push(Contact { party: party.clone(), is_group, picture: None });
            }
        }
        people
    }

    /// Takes the lists just read as all there is, but for the exchanges that are kept for the owner's sake, which stay.
    pub(super) fn replace(&mut self, lists: Vec<Exchange>, is_kept: impl Fn(&str) -> bool) {
        let listed: BTreeSet<String> = lists.iter().map(|exchange| exchange.id.clone()).collect();
        self.held.retain(|id, _| listed.contains(id) || is_kept(id));
        for exchange in lists {
            self.merge(exchange);
        }
    }

    /// The rows in their order: by their parts, the newest first, and of what goes on the urgent and the unread before it; `me` is the owner's handle, and an exchange an answer to which was not taken shows whatever became of it.
    pub(super) fn rows(&self, me: &str, outbox: &Outbox) -> Vec<Row> {
        let replaced: BTreeSet<&String> =
            self.held.values().filter_map(|exchange| exchange.replaces.as_ref()).collect();
        let is_shown = |exchange: &&Exchange| {
            let is_settled = !exchange.is_open() || outbox.answer_to(&exchange.id).is_some();
            let is_past = exchange.standing == Standing::Replaced
                || replaced.contains(&exchange.id)
                || exchange.from.handle == SERVER && is_settled;
            !is_past || outbox.unused_of(&exchange.id).is_some()
        };
        let to_row = |exchange: &Exchange| Row {
            id: exchange.id.clone(),
            part: if is_waiting(exchange, outbox) {
                Part::Waiting
            } else if is_news(exchange, outbox, me) {
                Part::Answered
            } else if exchange.is_ongoing && exchange.is_open() {
                Part::Ongoing
            } else {
                Part::Recent
            },
            standing: exchange.standing,
            party: party_of(exchange, me).clone(),
            picture: None,
            is_sent: exchange.from.handle == me,
            subject: exchange.subject(),
            urgency: exchange.urgency,
            at_ms: Some(exchange.updated_ms),
            is_unread: is_unread(exchange, outbox),
            is_unsent: outbox.has_word_of(&exchange.id),
            is_unused: outbox.unused_of(&exchange.id).is_some(),
            is_draft: false,
        };
        let mut rows: Vec<Row> = self.held.values().filter(is_shown).map(to_row).collect();
        rows.sort_by_key(|row| {
            let presses = row.part == Part::Ongoing;
            let (is_urgent, is_unread) = (row.urgency == Urgency::Urgent, row.is_unread);
            (row.part, Reverse((presses && is_urgent, presses && is_unread, row.at_ms)))
        });
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::transom::exchange::Answer;
    use crate::domain::transom::exchange::tests::exchange;
    use crate::domain::transom::outbox::{Deed, Item};
    use crate::domain::transom::screens::{Loss, Unused};
    use alloc::format;

    const ME: &str = "@sam";

    fn holding(exchanges: impl IntoIterator<Item = Exchange>) -> Inbox {
        let mut inbox = Inbox::default();
        inbox.replace(exchanges.into_iter().collect(), |_| false);
        inbox
    }

    fn at(id: &str, hour: u8, fields: &str) -> Exchange {
        exchange(id, &format!(r#""state":"open","updated":"2026-10-16T{hour:02}:00:00Z"{fields}"#))
    }

    fn answered(id: &str) -> Outbox {
        let mut outbox = Outbox::default();
        outbox.put(Item { id: id.into(), deed: Deed::Answer { revision: 1, answer: Answer::Choice("yes".into()) } });
        outbox
    }

    fn ids(inbox: &Inbox, outbox: &Outbox) -> Vec<(Part, String)> {
        inbox.rows(ME, outbox).into_iter().map(|row| (row.part, row.id)).collect()
    }

    #[test]
    fn row_order() {
        let ongoing = r#","ongoing":true"#;
        let inbox = holding([
            at("told", 9, ""),
            at("older", 7, ""),
            at("lasts", 8, ongoing),
            at("lasts-unread", 6, r#","ongoing":true,"read":false"#),
            at("lasts-urgent", 5, r#","ongoing":true,"message":{"urgency":"urgent"}"#),
            at("asks", 4, r#","waiting":true,"message":{"urgency":"low"}"#),
            at("asks-later", 5, r#","waiting":true"#),
        ]);
        let order: Vec<(Part, String)> = [
            (Part::Waiting, "asks-later"),
            (Part::Waiting, "asks"),
            (Part::Ongoing, "lasts-urgent"),
            (Part::Ongoing, "lasts-unread"),
            (Part::Ongoing, "lasts"),
            (Part::Recent, "told"),
            (Part::Recent, "older"),
        ]
        .map(|(part, id)| (part, id.into()))
        .into();
        assert_eq!(ids(&inbox, &Outbox::default()), order);
        assert_eq!(ids(&inbox, &answered("asks"))[1].1, "lasts-urgent", "answered here, it waits no more");
    }

    #[test]
    fn hidden_rows() {
        let inbox = holding([
            at("new", 9, r#","replaces":"old""#),
            at("old", 8, ""),
            exchange("gone", r#""state":"replaced""#),
            exchange("invitation", r#""state":"open","from":"@transom""#),
        ]);
        assert_eq!(ids(&inbox, &Outbox::default()).len(), 2 + usize::from(false));
        assert_eq!(ids(&inbox, &Outbox::default())[0].1, "new");
    }

    #[test]
    fn row_of_a_sent_message() {
        let inbox = holding([exchange("a", r#""state":"replied","from_name":"x""#)]);
        let mut outbox = answered("a");
        outbox.note_unused("a".into(), Unused { loss: Loss::Changed, answer: None });
        let rows = inbox.rows("@deployer", &outbox);
        assert_eq!((rows[0].party.handle.as_str(), rows[0].is_sent), ("@sam", true), "it names whom it went to");
        assert!(rows[0].is_unsent && rows[0].is_unused && !rows[0].is_unread);
        assert_eq!(format!("{:?}", rows[0]), "Row { part: Recent, is_unread: false, .. }");
    }

    #[test]
    fn merge_by_revision() {
        let mut inbox = holding([at("a", 9, r#","revision":2,"read":false"#)]);
        assert!(!inbox.merge(at("a", 9, r#","revision":1,"read":true"#)), "an earlier one is let go");
        assert_eq!(inbox.get("a").map(|held| held.is_read), Some(Some(false)));
        assert!(!inbox.merge(exchange("a", r#""state":"replied","revision":2"#)), "the same one, with its reply");
        assert_eq!(inbox.get("a").map(|held| (held.standing, held.is_read)), Some((Standing::Replied, Some(false))));
        assert!(inbox.merge(at("a", 9, r#","revision":3"#)));
        assert!(!inbox.merge(at("b", 9, "")), "a new exchange has no revision before it");
    }

    #[test]
    fn lists_replace_what_was_held() {
        let mut inbox = holding([at("a", 9, ""), at("b", 9, ""), at("c", 9, r#","revision":4"#)]);
        inbox.replace(alloc::vec![at("c", 9, r#","revision":3"#), at("d", 9, "")], |id| id == "a");
        assert_eq!(inbox.all().map(|held| held.id.as_str()).collect::<Vec<_>>(), ["a", "c", "d"]);
        assert_eq!(inbox.get("c").map(|held| held.revision), Some(4), "a list read before a later revision came");
    }

    #[test]
    fn held_within_bounds() {
        let told = (0..MAX_HELD).map(|number| exchange(&format!("t{number}"), r#""state":"replied""#));
        let mut inbox = holding(told.chain([at("open", 1, "")]));
        inbox.merge(at("newer", 9, ""));
        assert_eq!(inbox.all().count(), MAX_HELD);
        assert!(inbox.get("open").is_some() && inbox.get("newer").is_some(), "what is closed goes first");
    }

    #[test]
    fn answerable_and_endable() {
        let none = Outbox::default();
        let question = at("a", 9, r#","replyable":true,"waiting":true"#);
        assert!(can_answer(&question, &none) && is_waiting(&question, &none));
        assert!(!can_answer(&question, &answered("a")) && !is_waiting(&question, &answered("a")));
        assert!(!can_answer(&exchange("a", r#""state":"mislaid","replyable":true"#), &none));
        let lasting = |fields: &str| at("a", 9, &format!(r#","ongoing":true{fields}"#));
        assert!(can_end(&lasting(""), &none, "@deployer") && can_end(&lasting(r#","read":true"#), &none, ME));
        assert!(!can_end(&lasting(""), &none, ME), "neither sent nor received");
        assert!(!can_end(&question, &none, "@deployer"), "it ends by itself");
        let mut ending = Outbox::default();
        ending.put(Item { id: "a".into(), deed: Deed::End });
        assert!(!can_end(&lasting(""), &ending, "@deployer"));
    }
}
