//! What transom and its screens tell each other: the screen that shows and what the owner asks there, and the report of what there is to show.

use super::exchange::{Answer, Exchange, Party, Standing, Urgency};
use super::message::{Contact, Message};
use super::pairing::Pairing;
use super::settings::Interval;
use crate::domain::cause::Cause;
use crate::gfx::portrait::Portrait;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// The transom screen that shows.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum View {
    // None of transom's: the feed goes on all the same.
    #[default]
    Nothing,
    // Where a code is scanned, and where a pairing that failed is told.
    Pairing,
    Inbox,
    // The exchange of that id, which the owner has read by it.
    Exchange(String),
    // A message the owner writes, by whom it goes to or by the key it is sent under.
    Message(String),
}

impl View {
    pub(super) fn exchange(&self) -> Option<&str> {
        match self {
            View::Exchange(id) => Some(id),
            _ => None,
        }
    }

    /// What words said now are for: the exchange they answer, or the message they are.
    pub fn talked_to(&self) -> Option<&str> {
        match self {
            View::Exchange(id) | View::Message(id) => Some(id),
            _ => None,
        }
    }
}

/// What the screens ask.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Command {
    Pair(Pairing),
    Unpair,
    // An answer to the exchange of that id, with the revision its screen showed.
    Answer { id: String, revision: u64, answer: Answer },
    // Marks an exchange the owner received read or unread.
    Mark { id: String, is_read: bool },
    // Ends an ongoing exchange for everyone it went to.
    End(String),
    // Sends a message, in the place of the one not taken that goes by that key.
    Send { message: Message, refused: Option<String> },
    // Lets go of an answer to the exchange of that id, or an end of it, or of the message of that key, that was not taken.
    LetGo(String),
    SetInterval(Interval),
}

/// Whom the R1 is signed in as, for the screens.
#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    /// The server's host, with its port where that is not the usual one.
    pub(crate) host: String,
    /// The owner's name there, as `@sam`.
    pub(crate) handle: String,
}

impl core::fmt::Debug for Account {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Account").finish_non_exhaustive()
    }
}

/// Why the R1 is signed in no more.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Farewell {
    /// True where the server ended the session, false where the owner unpaired.
    pub(crate) is_over: bool,
    /// How many answers, messages and ends had not reached the server, and never will.
    pub(crate) dropped: usize,
}

/// How the R1 stands with a server.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum Link {
    // The files are not read yet.
    #[default]
    Reading,
    // With how the last sign-in ended, where one did since the start.
    Unpaired(Option<Farewell>),
    // The files could not be read: a sign-in, and answers of the owner's, may be in them, and a pairing takes their place.
    Unreadable,
    // A code is being traded for a session, and the R1 registered under it: nothing is paired before both.
    Pairing,
    // A pairing came to nothing: its code is spent, and another is scanned for the next.
    Failed(Cause),
    Paired(Account),
}

/// The part of the inbox a row stands in, in the order the parts are shown.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Part {
    // It waits on the owner.
    Waiting,
    // An answer to the owner that they have not read.
    Answered,
    // A situation that goes on.
    Ongoing,
    Recent,
}

/// A row of the inbox.
#[derive(Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub(crate) part: Part,
    pub(crate) standing: Standing,
    /// Who sent it, or, of one the owner sent, whom it went to.
    pub(crate) party: Party,
    /// Their picture, once it is there.
    pub(crate) picture: Option<Arc<Portrait>>,
    pub(crate) is_sent: bool,
    /// What it is about, empty where it has no words.
    pub(crate) subject: String,
    pub(crate) urgency: Urgency,
    /// None of a message that is not at the server.
    pub(crate) at_ms: Option<u64>,
    pub(crate) is_unread: bool,
    /// True while an answer or an end of it is not at the server yet.
    pub(crate) is_unsent: bool,
    /// True where an answer to it was not taken, which its screen tells the reason of.
    pub(crate) is_unused: bool,
    /// True where words to it wait for the owner's click, which the screens alone know of.
    pub(crate) is_draft: bool,
}

impl core::fmt::Debug for Row {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Row").field("part", &self.part).field("is_unread", &self.is_unread).finish_non_exhaustive()
    }
}

/// Why an answer or an end was not taken.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Loss {
    // Someone else answered first: the exchange holds their reply.
    AnsweredFirst,
    // The message changed before the answer reached the server, and may be answered again.
    Changed,
    // It is over, or takes no answer now.
    Closed,
    Refused,
}

/// An answer that was not taken, none for an end, and why.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Unused {
    pub(crate) loss: Loss,
    pub(crate) answer: Option<Answer>,
}

/// A message of the owner's that is not at the server: on its way, or not taken.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Posted {
    pub(crate) key: String,
    pub(crate) message: Message,
    pub(crate) is_refused: bool,
    /// Where its recipient goes by another name now, that name, empty where the server does not tell it.
    pub(crate) moved: Option<String>,
}

/// A message the server took, and the exchange it is now, none where its answer was too large to read.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Sent {
    pub(crate) message: Message,
    pub(crate) exchange: Option<String>,
}

/// The exchange whose screen shows, with what the owner may do about it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Detail {
    pub(crate) exchange: Exchange,
    pub(super) is_unread: bool,
    pub can_answer: bool,
    pub(crate) can_end: bool,
    /// The owner's answer that is not at the server yet.
    pub(crate) sending: Option<Answer>,
    pub(crate) is_ending: bool,
    pub(crate) unused: Option<Unused>,
}

/// What the screen of an exchange has to show.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Opened {
    Here(Box<Detail>),
    // The R1 holds the exchange no more, with the owner's answer to it that was not taken.
    Gone(Option<Unused>),
}

/// transom's status for the screens.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Status {
    pub link: Link,
    /// True while the live feed is open.
    pub is_connected: bool,
    /// Why the last request came to nothing, until one goes through.
    pub(crate) failure: Option<Cause>,
    /// True once the inbox was read from the server, which nothing is known of before.
    pub(crate) is_listed: bool,
    /// How many exchanges wait on the owner.
    pub(crate) waiting: usize,
    /// How many answers to the owner they have not read.
    pub(crate) answered: usize,
    /// How many answers, messages and ends are not at the server yet.
    pub(crate) unsent: usize,
    /// The exchanges the R1 holds no more whose answers were not taken: no row tells of them.
    pub(crate) lost: Vec<String>,
    /// The owner's messages that are not at the server.
    pub(crate) posted: Vec<Posted>,
    pub(crate) interval: Interval,
}

/// transom's report for the main loop.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Report {
    /// The inbox, when it changed: all of its rows, in their order.
    pub rows: Option<Vec<Row>>,
    /// The exchange whose screen shows, when it changed.
    pub opened: Option<Opened>,
    /// Whom the owner can write to, when that changed: those they wrote to last first.
    pub(crate) contacts: Option<Vec<Contact>>,
    /// The owner's messages the server took since the last report.
    pub(crate) sent: Vec<Sent>,
    /// True where a message came that sounds.
    pub has_notice: bool,
    pub status: Status,
}
