//! The page of a message the owner writes: whom it goes to, all it says, and what a click sends, changes or lets go of.

use super::{
    CLICK_TO_LET_GO, CLICK_TO_SEND, CLICK_TO_TRY, Draft, LET_GO, NOT_SENT_YET, RECORDING_WAITS, Stop, UNSENT_NOTE,
    words,
};
use crate::base::text::{has_words, to_one_line};
use crate::domain::asked::Reply;
use crate::domain::chat::tools::Destination;
use crate::domain::transom::drafts::{self, Chore};
use crate::domain::transom::exchange::{Answer, Party, Standing, Urgency, subject_of};
use crate::domain::transom::message::Message;
use crate::domain::transom::robot::{OWNERS_WORDS, Opening};
use crate::domain::transom::screens::{Command, Part, Posted, Row, Sent};
use crate::domain::uses::Use;
use crate::domain::voice::Bid;
use crate::gfx::portrait::Portrait;
use crate::ui::robot::Reaction;
use crate::ui::screen::transom::TransomPage;
use crate::ui::screen::{FORWARD, Screen};
use crate::ui::textroom::talk::{Line, LineKind};
use crate::ui::words::{HOLD_TO_TALK, cause_word};
use crate::ui::{Action, Ui};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

const TYPE_A_MESSAGE: &str = "TYPE A MESSAGE";
const CLICK_TO_TYPE: &str = "CLICK TO TYPE";
const CLICK_TO_SWITCH: &str = "CLICK TO SWITCH";
const NOT_TAKEN: &str = "NOT TAKEN";
const EMPTY_NOTE: &str = "hold the button and say it, or touch the robot to type it";

const ASKS: &str = "It asks for an answer";
const ASKS_NOTE: &str = "a click has it only tell";
const TELLS: &str = "It only tells";
const TELLS_NOTE: &str = "a click has it ask for an answer";
const EDIT: &str = "Change the words";
const EDIT_NOTE: &str = "with the keys, or say it all again";
const FORGOTTEN_NOTE: &str = "the message above is forgotten";

/// A message that is not at the server as far as the screens know.
pub(in crate::ui::screen::transom) struct Compose {
    // What its page goes by: whom it is to, or the key it is sent under.
    pub(in crate::ui::screen::transom) id: String,
    to: Party,
    words: String,
    is_question: bool,
    // The key of the message this one takes the place of, which the server did not take.
    refused: Option<String>,
    // Why that one was not taken; whom this one is to is then who its recipient goes by now.
    fault: String,
    // The owner sent it, and it is changed no more unless the server does not take it.
    is_sent: bool,
    // All it says is the robot's: the owner has neither changed nor sent it.
    is_robots: bool,
}

impl Compose {
    fn new(to: Party) -> Compose {
        let id = to.handle.clone();
        let (words, is_question, refused, fault) = (String::new(), true, None, String::new());
        Compose { id, to, words, is_question, refused, fault, is_sent: false, is_robots: false }
    }

    // Stands to be changed and sent anew, since the server did not take it: to the name its recipient goes by now, which only a click sends it to.
    fn come_back(&mut self, posted: &Posted) {
        let (to, moved) = (&posted.message.to, posted.moved.as_deref());
        (self.is_sent, self.refused) = (false, Some(posted.key.clone()));
        self.fault = words::refused_line(to, moved);
        self.to = to.moved_to(moved);
    }

    // True where letting go of it would lose something.
    pub(super) fn has_any(&self) -> bool {
        self.is_sent || self.refused.is_some() || has_words(&self.words)
    }

    pub(super) fn is_refused(&self) -> bool {
        self.refused.is_some()
    }

    pub(super) fn title(&self) -> String {
        words::name_of(&self.to).to_uppercase()
    }

    // The line of the inbox of a message begun; none of one that is empty, or that the threads tell of.
    pub(in crate::ui::screen::transom) fn to_row(&self, picture: Option<Arc<Portrait>>) -> Option<Row> {
        let is_begun = has_words(&self.words) && !self.is_sent && self.refused.is_none();
        is_begun.then(|| Row {
            id: self.id.clone(),
            part: Part::Recent,
            standing: Standing::Open,
            party: self.to.clone(),
            picture,
            is_sent: true,
            subject: subject_of("", &self.words),
            urgency: Urgency::Normal,
            at_ms: None,
            is_unread: false,
            is_unsent: false,
            is_unused: false,
            is_draft: true,
        })
    }

    fn message(&self) -> Message {
        Message { to: self.to.clone(), text: self.words.trim().into(), is_question: self.is_question }
    }
}

impl Ui {
    pub(in crate::ui::screen::transom) fn composed(&self) -> Option<&Compose> {
        self.transom.messages.iter().find(|message| message.id == self.transom.open.id)
    }

    fn composed_mut(&mut self) -> Option<&mut Compose> {
        self.transom.messages.iter_mut().find(|message| message.id == self.transom.open.id)
    }

    // True where the page that shows is of a message that may still be written.
    pub(super) fn can_compose(&self) -> bool {
        self.composed().is_some_and(|message| !message.is_sent)
    }

    // The words of the message that shows, which the keys rise with.
    pub(super) fn composed_words(&self) -> Option<&str> {
        self.composed().map(|message| message.words.as_str())
    }

    // Opens the page of a message to someone, as it was left.
    pub(in crate::ui::screen::transom) fn open_message(&mut self, to: Party) {
        let id = to.handle.clone();
        // One that is on its way goes by its key once that is drawn, and another to the same begins.
        if self.transom.messages.iter().all(|message| message.id != id) {
            self.transom.messages.push(Compose::new(to));
        }
        self.open_exchange(id);
    }

    // Opens the page of a line of the inbox: an exchange's, or that of a message that is not at the server.
    pub(in crate::ui::screen::transom) fn open_entry(&mut self, id: String) {
        let Some(posted) = self.transom.status.posted.iter().find(|posted| posted.key == id) else {
            return self.open_exchange(id);
        };
        let known =
            self.transom.messages.iter().find(|message| message.id == id || message.refused.as_ref() == Some(&id));
        let page = known.map(|message| message.id.clone()).unwrap_or_else(|| id.clone());
        if known.is_none() {
            let Message { to, text, is_question } = posted.message.clone();
            let mut message = Compose { id: page.clone(), words: text, is_question, is_sent: true, ..Compose::new(to) };
            if posted.is_refused {
                message.come_back(posted);
            }
            self.transom.messages.push(message);
        }
        self.open_exchange(page);
    }

    // Follows the messages sent: one that goes by its key now, one the server did not take, which may be written on, and one it took, whose exchange takes its page's place.
    pub(in crate::ui::screen::transom) fn follow_messages(&mut self, sent: &[Sent]) {
        let mut opened = None;
        let mut messages = core::mem::take(&mut self.transom.messages);
        messages.retain_mut(|message| {
            if !message.is_sent {
                return true;
            }
            let (written, is_open) = (message.message(), message.id == self.transom.open.id);
            if let Some(taken) = sent.iter().find(|taken| taken.message == written) {
                if is_open && self.does_exchange_show() {
                    opened = Some(taken.exchange.clone());
                }
                return false;
            }
            if let Some(posted) = self.transom.status.posted.iter().rev().find(|posted| posted.message == written) {
                if is_open {
                    self.transom.open.id.clone_from(&posted.key);
                }
                message.id.clone_from(&posted.key);
                if posted.is_refused {
                    message.come_back(posted);
                }
            }
            true
        });
        self.transom.messages = messages;
        match opened {
            Some(Some(exchange)) => self.open_exchange(exchange),
            // The feed brings its exchange, which the inbox shows then.
            Some(None) => self.go_back_to_inbox(),
            None if self.does_exchange_show() && self.composed().is_some() => self.lay_exchange(),
            None => {}
        }
    }

    // True where words of the owner's own stand, or are being typed, where the robot's draft would.
    fn holds_owners_words(&self, opening: &Opening) -> bool {
        let id = match opening {
            Opening::Message(message) => &message.to.handle,
            Opening::Answer { id, .. } => id,
        };
        let is_typed = self.transom.is_typing && self.transom.open.id == *id;
        let is_message = |message: &Compose| message.id == *id && !message.is_robots && message.has_any();
        let is_answer = |draft: &Draft| draft.id == *id && !draft.is_robots;
        is_typed || self.transom.messages.iter().any(is_message) || self.transom.drafts.iter().any(is_answer)
    }

    /// What the robot is told of a draft of its: that it is none where words of the owner's own stand in its place, which open all the same.
    pub fn keep_owners_words(&self, reply: Reply<Opening>) -> Reply<Opening> {
        match &reply.found {
            Some(opening) if self.holds_owners_words(opening) => Reply { told: OWNERS_WORDS.into(), ..reply },
            _ => reply,
        }
    }

    // Opens what the robot drafted as a hand would open it, for a click to send, or the owner's own words where such stand there; nothing opens while the R1 is not paired.
    pub(in crate::ui::screen) fn open_transom_draft(&mut self, opening: Opening, now_ns: u64) -> Option<Action> {
        let has_owners_words = self.holds_owners_words(&opening);
        // What is being typed on the page that shows is kept before another takes its place.
        self.leave_exchange();
        let action = self.reach(&|content| content.runs(Use::Open(Destination::Transom)), true, now_ns);
        if self.screen != Some(Screen::Transom(TransomPage::Inbox)) {
            return action;
        }
        self.depart(FORWARD);
        match opening {
            Opening::Message(Message { to, text, is_question }) => {
                self.open_message(to);
                if let Some(message) = self.composed_mut().filter(|_| !has_owners_words) {
                    (message.words, message.is_question, message.is_robots) = (text, is_question, true);
                    self.show_to(Stop::Send, now_ns);
                }
            }
            Opening::Answer { id, revision, answer } => {
                self.open_exchange(id);
                if !has_owners_words {
                    self.transom.open.awaited = Some((revision, answer));
                    self.place_awaited(now_ns);
                }
            }
        }
        action
    }

    // The answer the robot drafted stands on its exchange's page once that is there, and is chosen where the message is the one it was drafted to.
    pub(super) fn place_awaited(&mut self, now_ns: u64) {
        if !self.can_answer() {
            return;
        }
        let Some((revision, answer)) = self.transom.open.awaited.take() else { return };
        // Words of the owner's that came back stand there as their draft.
        if self.draft().is_some() && self.kept_draft().is_none_or(|draft| !draft.is_robots) {
            return;
        }
        let Some(detail) = &self.transom.open.detail else { return };
        let exchange = &detail.exchange;
        let is_current = exchange.revision == revision;
        let stop = match answer {
            Answer::Choice(key) => exchange.choices.iter().position(|choice| choice.key == key).map(Stop::Choice),
            Answer::Text(words) => {
                let id = exchange.id.clone();
                self.keep_draft(Draft { id, revision, words, is_robots: true });
                Some(Stop::Draft)
            }
        };
        match stop.filter(|_| is_current) {
            Some(stop) => self.show_to(stop, now_ns),
            None => self.lay_exchange(),
        }
    }

    // Takes the words typed as all the message says; one the keys only showed keeps the ends of its lines, which they hold none of.
    pub(super) fn write_message(&mut self, typed: String) {
        if let Some(message) = self.composed_mut().filter(|message| to_one_line(&message.words) != typed) {
            (message.words, message.is_robots) = (typed, false);
        }
    }

    // Takes a message said, whichever page shows by now.
    pub(super) fn take_said_message(&mut self, draft: drafts::Draft, now_ns: u64) {
        let drafts::Draft { exchange: id, words } = draft;
        let Some(message) = self.transom.messages.iter_mut().find(|message| message.id == id) else { return };
        if message.is_sent {
            return;
        }
        (message.words, message.is_robots) = (words, false);
        if self.does_exchange_show() && self.transom.open.id == id && !self.transom.is_typing {
            self.show_to(Stop::Send, now_ns);
            self.react(Reaction::Nod, now_ns);
        }
    }

    pub(super) fn lay_message_page(
        &self,
        message: &Compose,
        lines: &mut Vec<Line>,
        blocks: &mut Vec<super::Block>,
        top: &mut i32,
    ) {
        let talk = self.talk_form();
        let note = (LineKind::Note, "");
        talk.lay(&words::message_line(&message.to), note, true, lines, top);
        // The keys hold the words while they are changed.
        if self.transom.is_typing {
            return;
        }
        if has_words(&message.words) {
            talk.lay(&message.words, (LineKind::Unsent, ""), false, lines, top);
        } else {
            talk.lay(EMPTY_NOTE, note, true, lines, top);
        }
        if message.is_sent {
            return talk.lay(UNSENT_NOTE, note, true, lines, top);
        }
        if message.refused.is_some() {
            talk.lay(&message.fault, note, true, lines, top);
        }
        let (kind, kind_note) = if message.is_question { (ASKS, ASKS_NOTE) } else { (TELLS, TELLS_NOTE) };
        if has_words(&message.words) {
            let verb = if message.is_question { "Ask" } else { "Tell" };
            let label = format!("{verb} {}", words::name_of(&message.to));
            self.push_stop(blocks, top, Stop::Send, (&label, Some("it goes as it stands above")));
            self.push_stop(blocks, top, Stop::Kind, (kind, Some(kind_note)));
            self.push_stop(blocks, top, Stop::Edit, (EDIT, Some(EDIT_NOTE)));
        } else {
            self.push_stop(blocks, top, Stop::Kind, (kind, Some(kind_note)));
        }
        self.push_kept(blocks, top);
        if message.refused.is_some() {
            self.push_stop(blocks, top, Stop::LetGo, (LET_GO, Some(FORGOTTEN_NOTE)));
        }
    }

    // What a click on a stop of the message's page does; the others are the exchange's too.
    pub(super) fn click_message_stop(&mut self, stop: Stop, now_ns: u64) {
        match stop {
            Stop::Send => self.post_message(now_ns),
            Stop::Kind => {
                if let Some(message) = self.composed_mut() {
                    message.is_question = !message.is_question;
                }
                self.lay_exchange();
            }
            Stop::Edit => self.toggle_exchange_keys(now_ns),
            _ => {}
        }
    }

    fn post_message(&mut self, now_ns: u64) {
        let Some(message) = self.composed_mut().filter(|message| !message.is_sent && has_words(&message.words)) else {
            return;
        };
        (message.is_sent, message.is_robots) = (true, false);
        let (id, refused, written) = (message.id.clone(), message.refused.take(), message.message());
        if self.transom.kept.as_ref().is_some_and(|kept| kept.exchange == id) {
            self.transom.bids.push(Bid::Job(Chore::LetGo));
        }
        self.transom.commands.push(Command::Send { message: written, refused });
        self.clear_choice();
        self.lay_exchange();
        // The foot of the page tells what became of it.
        self.transom.room.at = self.exchange_view().end;
        self.react(Reaction::Nod, now_ns);
    }

    // Lets go of the words of the message that shows; true where there were any.
    pub(super) fn drop_message(&mut self) -> bool {
        let Some(message) = self.composed_mut().filter(|message| !message.is_sent) else { return false };
        let (had_words, refused) = (has_words(&message.words), message.refused.take());
        message.is_robots = false;
        message.words.clear();
        let is_dropped = had_words || refused.is_some();
        self.transom.commands.extend(refused.map(Command::LetGo));
        if is_dropped {
            self.clear_choice();
            self.lay_exchange();
        }
        is_dropped
    }

    // What the bar tells of a message.
    pub(super) fn message_word(&self, message: &Compose) -> &'static str {
        match self.transom.open.chosen {
            _ if self.transom.is_typing => TYPE_A_MESSAGE,
            Some(Stop::Send) => CLICK_TO_SEND,
            Some(Stop::Kind) => CLICK_TO_SWITCH,
            Some(Stop::Edit) => CLICK_TO_TYPE,
            Some(Stop::Retry) => CLICK_TO_TRY,
            Some(Stop::Forget | Stop::LetGo) => CLICK_TO_LET_GO,
            _ if message.is_sent => self.transom.status.failure.map_or(NOT_SENT_YET, cause_word),
            _ if message.refused.is_some() => NOT_TAKEN,
            _ if self.has_other_kept() => RECORDING_WAITS,
            _ => HOLD_TO_TALK,
        }
    }
}
