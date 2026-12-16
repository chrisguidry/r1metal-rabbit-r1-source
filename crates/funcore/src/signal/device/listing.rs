use super::{Device, Peer};
use crate::signal::account::Notify;
use crate::signal::content;
use crate::signal::storage::ListState;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct ListStatus {
    pub(crate) pinned: Option<usize>,
    pub(crate) is_archived: bool,
    pub(crate) is_marked: bool,
    pub(crate) is_muted: bool,
}

impl Device {
    // Whether a muted conversation tells mentions, replies and calls: its own word, else the account's (`getNotifyWhileMuted`).
    fn notify_while_muted(&self, peer: &Peer) -> Notify<bool> {
        let own = self.conversations.get(peer).map_or(Notify::default(), |conversation| conversation.notify);
        let account = self.account.listing.notify;
        Notify {
            mentions: own.mentions.unwrap_or(account.mentions),
            replies: own.replies.unwrap_or(account.replies),
            calls: own.calls.unwrap_or(account.calls),
        }
    }

    fn is_muted(&self, peer: &Peer, now: u64) -> bool {
        self.conversations.get(peer).is_some_and(|conversation| conversation.is_muted(now))
    }

    pub(super) fn is_noticed(&self, peer: &Peer, text: &content::Text, now: u64) -> bool {
        let own = self.account.aci();
        if !self.is_muted(peer, now) {
            return true;
        }
        let Notify { mentions, replies, .. } = self.notify_while_muted(peer);
        let is_mention = text.mentions.iter().any(|mention| mention.aci == own);
        let is_reply = text.quote.as_ref().is_some_and(|quote| quote.author == own);
        (is_mention && mentions) || (is_reply && replies)
    }

    // A call of a muted conversation that does not tell calls tells itself not (`handleIncomingCall`, `handleGroupCallRingUpdate`).
    pub(super) fn is_call_muted(&self, peer: &Peer, now: u64) -> bool {
        self.is_muted(peer, now) && !self.notify_while_muted(peer).calls
    }

    pub(crate) fn list_status(&self, peer: &Peer, now: u64) -> ListStatus {
        let conversation = self.conversations.get(peer);
        ListStatus {
            pinned: self.account.listing.pinned.iter().position(|pinned| pinned == peer),
            is_archived: conversation.is_some_and(|conversation| conversation.archived.is_set),
            is_marked: conversation.is_some_and(|conversation| conversation.marked_unread.is_set),
            is_muted: conversation.is_some_and(|conversation| conversation.is_muted(now)),
        }
    }

    pub(super) fn apply_list_state(&mut self, peer: Peer, state: ListState) {
        let held = self.conversations.get(&peer);
        let held =
            held.map(|conversation| (conversation.archived, conversation.marked_unread, conversation.muted_until));
        if held.is_none() && state == ListState::default() {
            return;
        }
        let (mut archived, mut marked_unread, _) = held.unwrap_or_default();
        archived.apply_record(state.archived);
        marked_unread.apply_record(state.marked_unread);
        let listed = (archived, marked_unread, state.muted_until);
        if held != Some(listed) {
            let conversation = self.conversation_mut(peer);
            (conversation.archived, conversation.marked_unread, conversation.muted_until) = listed;
        }
    }
}
