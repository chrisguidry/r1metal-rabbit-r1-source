//! What the screens and the call layer ask of a stay on the socket.

use super::address::{Peer, ServiceId};
use super::attachment::Enclosure;
use super::call::{Kind, Signal};
use alloc::string::String;
use alloc::vec::Vec;

/// A message to send to a conversation, with the files it carries.
#[derive(Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub(crate) peer: Peer,
    pub(crate) body: String,
    pub(crate) is_robot: bool,
    pub(crate) enclosures: Vec<Enclosure>,
}

impl core::fmt::Debug for Outgoing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Outgoing").field("robot", &self.is_robot).finish_non_exhaustive()
    }
}

// Whom a call's signal goes to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Target {
    // Every device of a contact.
    Contact(ServiceId),
    // Every member of a group but the owner.
    Group(Peer),
    // These members of a group.
    Members(Peer, Vec<ServiceId>),
    // The account's other devices.
    Own,
}

/// A call's signal to send, written for one device of its recipient's alone where it names one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Outbound {
    pub(crate) target: Target,
    pub(crate) device: Option<u32>,
    pub(crate) signal: Signal,
}

/// What became of a call, as the call layer tells it (Signal-Desktop's `LocalCallEvent`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Course {
    // A group's call seen begun, or one the owner joined that rings nobody.
    Started,
    // Ringing, in or out: a one-to-one call's offer, a group's ring.
    Ringing,
    // Answered, here or on another device; a group's call joined.
    Accepted,
    Declined,
    // Hung up here: an incoming call declined, an outgoing one missed.
    Hangup,
    // Hung up by the far side: an incoming call missed, an outgoing one declined.
    RemoteHangup,
    Missed,
}

/// A call as the log knows it: its conversation and id, its kind, whether the owner began it, who rang or began a group's where known, and when, ms of the wall clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Note {
    pub(crate) peer: Peer,
    pub(crate) call: u64,
    pub(crate) kind: Kind,
    pub(crate) is_outgoing: bool,
    pub(crate) ringer: Option<ServiceId>,
    pub(crate) at: u64,
}

/// What the screens and the call layer ask of a stay.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Command {
    Send(Outgoing),
    // The conversation shows: its messages are read.
    Read(Peer),
    // Auto mode for a contact's conversation, or none.
    Auto(Option<ServiceId>),
    // A call's signal, sent at once or never.
    Signal(Outbound),
    // What became of a call, for the log.
    Course(Note, Course),
    // The call log shows: its calls count as seen.
    Seen,
    // The relays of a one-to-one call.
    Relays,
    // The token of a group's call.
    Token(Peer),
}
