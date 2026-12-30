//! When a message sounds: once for each revision its server says sounds, an answer to the owner once too, and never what was there before the R1 was paired.

use super::exchange::{Exchange, Urgency};
use crate::base::json::{escape, is_object, members, number_at};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

// What of an exchange has sounded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Heard {
    revision: u64,
    repeats: u64,
}

/// What has sounded, kept in a file, so that nothing sounds twice.
#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Notices {
    // The latest change among the exchanges of the first list, by the server's own clock; none before that list.
    since_ms: Option<u64>,
    // Each exchange that calls for a notice, or that an answer is on its way to.
    heard: BTreeMap<String, Heard>,
}

/// An exchange as the notices look at it: whether the owner has it unread, and whether an answer of theirs is on its way.
pub(super) struct Candidate<'a> {
    pub(super) exchange: &'a Exchange,
    pub(super) is_unread: bool,
    pub(super) is_answered: bool,
    /// True for one the owner sent: what is news in it is the reply someone gave.
    pub(super) is_sent: bool,
}

impl Candidate<'_> {
    fn calls(&self, since_ms: u64, now_ms: u64) -> bool {
        let exchange = self.exchange;
        if self.is_sent {
            let replied_ms = exchange.reply.as_ref().map(|reply| reply.at_ms.unwrap_or(exchange.updated_ms));
            return self.is_unread && replied_ms.is_some_and(|at| at > since_ms);
        }
        self.is_unread
            && !self.is_answered
            && exchange.is_open()
            && exchange.urgency > Urgency::VeryLow
            && exchange.expires_ms.is_none_or(|at| at > now_ms)
            && (exchange.is_question || exchange.updated_ms > since_ms)
    }
}

impl Notices {
    pub(super) fn parse(text: &str) -> Notices {
        if !is_object(text) {
            return Notices::default();
        }
        let heard = members(text, &["heard"]).filter_map(|(id, value)| {
            let heard = Heard { revision: number_at(value, &["revision"])?, repeats: number_at(value, &["repeats"])? };
            Some((id.into(), heard))
        });
        Notices { since_ms: number_at(text, &["since"]), heard: heard.collect() }
    }

    pub(super) fn to_text(&self) -> String {
        let heard = self.heard.iter().map(|(id, heard)| {
            format!(r#""{}":{{"revision":{},"repeats":{}}}"#, escape(id), heard.revision, heard.repeats)
        });
        let since = self.since_ms.map(|since| format!(r#""since":{since},"#)).unwrap_or_default();
        format!(r#"{{{since}"heard":{{{}}}}}"#, heard.collect::<Vec<String>>().join(","))
    }

    /// Goes over all of the inbox; true where something in it sounds now. The first look since the sign-in only takes in what is there.
    pub(super) fn look(&mut self, inbox: &[Candidate<'_>], now_ms: u64) -> bool {
        let is_first = self.since_ms.is_none();
        let since_ms = *self.since_ms.get_or_insert_with(|| {
            inbox.iter().map(|candidate| candidate.exchange.updated_ms).max().unwrap_or_default()
        });
        let mut does_sound = false;
        let mut heard = BTreeMap::new();
        for candidate in inbox {
            let exchange = candidate.exchange;
            let earlier = self.heard.get(&exchange.id).copied();
            if !candidate.calls(since_ms, now_ms) {
                // What sounded does not sound again as it is marked unread, or as the server refuses an answer to it.
                if let Some(earlier) =
                    earlier.filter(|_| candidate.is_answered || candidate.is_sent || exchange.is_open())
                {
                    heard.insert(exchange.id.clone(), earlier);
                }
                continue;
            }
            if candidate.is_sent {
                // A reply that lasts is to a revision, and the next one may have another.
                does_sound |= !is_first && earlier.is_none_or(|earlier| exchange.revision > earlier.revision);
                heard.insert(exchange.id.clone(), Heard { revision: exchange.revision, repeats: 0 });
                continue;
            }
            let is_news = match earlier {
                Some(earlier) => exchange.alerted > earlier.revision || exchange.repeats > earlier.repeats,
                // One this device has no record of sounds only by the revision that shows.
                None => exchange.revision == exchange.alerted && exchange.alerted_ms > since_ms,
            };
            does_sound |= is_news && !is_first && exchange.urgency > Urgency::Low;
            heard.insert(exchange.id.clone(), Heard { revision: exchange.alerted, repeats: exchange.repeats });
        }
        self.heard = heard;
        does_sound
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::transom::exchange::tests::exchange;

    const NOW_MS: u64 = 1_792_159_320_000;
    const EARLY: &str = "2026-10-16T13:00:00Z";
    const LATE: &str = "2026-10-16T14:00:00Z";

    fn message(id: &str, at: &str, fields: &str) -> Exchange {
        exchange(id, &format!(r#""state":"open","updated":"{at}"{fields}"#))
    }

    fn look(notices: &mut Notices, exchanges: &[Exchange]) -> bool {
        let candidate = |exchange| Candidate { exchange, is_unread: true, is_answered: false, is_sent: false };
        notices.look(&exchanges.iter().map(candidate).collect::<Vec<_>>(), NOW_MS)
    }

    // The notices of a device whose first list held one message, of `EARLY`.
    fn begun() -> Notices {
        let mut notices = Notices::default();
        assert!(!look(&mut notices, &[message("old", EARLY, "")]), "what was there before sounds nothing");
        notices
    }

    #[test]
    fn new_message_sounds_once() {
        let mut notices = begun();
        let inbox = [message("old", EARLY, ""), message("new", LATE, "")];
        assert!(look(&mut notices, &inbox) && !look(&mut notices, &inbox));
        let mut kept = Notices::parse(&notices.to_text());
        assert!(kept == notices && !look(&mut kept, &inbox), "nor after a restart");
    }

    #[test]
    fn first_message_ever_sounds() {
        let mut notices = Notices::default();
        assert!(!look(&mut notices, &[]) && look(&mut notices, &[message("new", EARLY, "")]));
    }

    #[test]
    fn silent_messages() {
        for (fields, reason) in [
            (r#","message":{"urgency":"low"}"#, "low"),
            (r#","message":{"urgency":"very-low"}"#, "very low"),
            (r#","expires":"2026-10-16T14:01:00Z""#, "past its deadline"),
            (r#","revision":3,"alerted":2"#, "a quiet revision of what this device never heard"),
        ] {
            assert!(!look(&mut begun(), &[message("new", LATE, fields)]), "{reason}");
        }
        assert!(!look(&mut begun(), &[exchange("new", r#""state":"replied","updated":"2026-10-16T14:00:00Z""#)]));
        let new = message("new", LATE, "");
        let read = Candidate { exchange: &new, is_unread: false, is_answered: false, is_sent: false };
        assert!(!begun().look(&[read], NOW_MS), "read elsewhere");
    }

    #[test]
    fn revisions_and_repeats_sound() {
        let mut notices = begun();
        assert!(look(&mut notices, &[message("a", LATE, "")]));
        assert!(!look(&mut notices, &[message("a", LATE, r#","revision":2,"alerted":1"#)]), "a quiet revision");
        assert!(look(&mut notices, &[message("a", LATE, r#","revision":3,"alerted":3"#)]));
        let repeated = message("a", LATE, r#","revision":3,"alerted":3,"repeats":1"#);
        assert!(look(&mut notices, core::slice::from_ref(&repeated)) && !look(&mut notices, &[repeated]));
    }

    #[test]
    fn refused_answer_sounds_nothing() {
        let mut notices = begun();
        let new = message("a", LATE, "");
        assert!(look(&mut notices, core::slice::from_ref(&new)));
        let answered = Candidate { exchange: &new, is_unread: true, is_answered: true, is_sent: false };
        assert!(!notices.look(&[answered], NOW_MS));
        assert!(!look(&mut notices, &[new]), "the message is back as the answer is refused");
    }

    #[test]
    fn answer_to_the_owner_sounds_once() {
        let answered = |at: &str| {
            let fields =
                format!(r#""state":"replied","updated":"{at}","reply":{{"by":"@kay","at":"{at}","text":"One"}}"#);
            exchange("a", &fields)
        };
        let looked = |notices: &mut Notices, exchange: &Exchange, is_unread| {
            notices.look(&[Candidate { exchange, is_unread, is_answered: false, is_sent: true }], NOW_MS)
        };
        let (new, old, waiting) = (answered(LATE), answered(EARLY), message("a", LATE, ""));
        let mut notices = begun();
        assert!(!looked(&mut notices, &waiting, false), "nobody answered yet");
        assert!(looked(&mut notices, &new, true) && !looked(&mut notices, &new, true));
        assert!(!looked(&mut notices, &new, false) && !looked(&mut notices, &new, true), "nor as it is marked unread");
        assert!(!looked(&mut begun(), &old, true), "answered before the pairing");
        assert!(!looked(&mut begun(), &new, false), "read elsewhere");
        assert!(!looked(&mut Notices::default(), &new, true), "the first look takes in what is there");
    }

    #[test]
    fn unreadable_file_begins_anew() {
        assert!(Notices::parse("") == Notices::default() && Notices::parse("[]") == Notices::default());
    }
}
