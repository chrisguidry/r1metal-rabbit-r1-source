//! A message of the owner's own, and whom they can write one to.

use super::exchange::{Party, line_at};
use super::service::{is_name, is_plain_word};
use crate::base::json::{is_object, items, text_at, unescape, value_at};
use crate::gfx::portrait::Portrait;
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Who the server's own requests come from, such as an invitation into a group: nobody writes to it.
pub(crate) const SERVER: &str = "@transom";

/// A message the owner writes: whom it goes to, all it says, and whether it asks for an answer or only tells.
#[derive(Clone, PartialEq, Eq)]
pub struct Message {
    pub(crate) to: Party,
    pub(crate) text: String,
    pub(crate) is_question: bool,
}

/// Someone, or a group, the owner can write to.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Contact {
    pub(crate) party: Party,
    pub(crate) is_group: bool,
    /// Their picture, where the inbox has it.
    pub(crate) picture: Option<Arc<Portrait>>,
}

// Whom the owner writes to, and what, is told by no log.
impl core::fmt::Debug for Message {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Message").field("is_question", &self.is_question).finish_non_exhaustive()
    }
}

impl core::fmt::Debug for Contact {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Contact").field("is_group", &self.is_group).finish_non_exhaustive()
    }
}

/// True for a handle, as `@sam`, that goes into a request's path as it is.
pub(crate) fn is_handle(handle: &str) -> bool {
    handle.strip_prefix('@').is_some_and(is_name)
}

fn to_contact(document: &str) -> Option<Contact> {
    let handle = format!("@{}", text_at(document, &["name"]).map(unescape)?);
    let picture = text_at(document, &["picture"]).map(unescape).filter(|address| is_plain_word(address));
    is_handle(&handle).then(|| Contact {
        party: Party { handle, name: line_at(document, &["display_name"]), picture },
        is_group: text_at(document, &["kind"]) == Some("group"),
        picture: None,
    })
}

/// Reads the server's list of whom the owner can write to, in its order; none where the answer is no such list.
pub(super) fn parse_contacts(document: &str) -> Option<Vec<Contact>> {
    let is_list = is_object(document) && value_at(document, &["contacts"]).is_some_and(|list| list.starts_with('['));
    is_list.then(|| items(document, &["contacts"]).filter_map(to_contact).collect())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in super::super) fn message(handle: &str, text: &str, is_question: bool) -> Message {
        Message { to: Party { handle: handle.into(), ..Party::default() }, text: text.into(), is_question }
    }

    #[test]
    fn contacts_read() {
        let list = r#"{"contacts":[{"name":"review-bot","kind":"individual","display_name":"Review Bot","picture":"/@review-bot/picture?v=1"},{"name":"ops","kind":"group","display_name":null,"picture":null},{"name":"../x"},{"kind":"group"}]}"#;
        let contacts = parse_contacts(list).unwrap();
        let read: Vec<_> =
            contacts.iter().map(|it| (it.party.handle.as_str(), it.party.name.as_deref(), it.is_group)).collect();
        assert_eq!(read, [("@review-bot", Some("Review Bot"), false), ("@ops", None, true)]);
        assert_eq!(contacts[0].party.picture.as_deref(), Some("/@review-bot/picture?v=1"));
        for other in ["", "[]", "{}", r#"{"error":"no"}"#, r#"{"contacts":null}"#] {
            assert_eq!(parse_contacts(other), None, "{other}");
        }
        assert_eq!(parse_contacts(r#"{"contacts":[]}"#), Some(Vec::new()));
    }

    #[test]
    fn debug_hides_words_and_names() {
        assert_eq!(format!("{:?}", message("@kay", "secret", true)), "Message { is_question: true, .. }");
    }
}
