//! State shared by transom's threads and the main loop.

use super::exchange::{Answer, Exchange, Party, Reply, Standing, Urgency, subject_of};
use super::feed::Event;
use super::inbox::{self, Inbox};
use super::message::{Contact, Message, SERVER, is_handle};
use super::notices::{Candidate, Notices};
use super::outbox::{self, Deed, Item, Outbox, Parcel};
use super::pairing::Pairing;
use super::pictures::{Outcome, Pictures};
use super::robot::{self, Opening, Question, Sight};
use super::screens::{Command, Detail, Farewell, Link, Loss, Opened, Part, Report, Row, Sent, Status, Unused, View};
use super::service::{LISTS, Request, Response, Verdict};
use super::session::{DEVICE_BYTES, Session};
use super::settings::Interval;
use crate::base::code::hex;
use crate::base::text::has_words;
use crate::base::time::{MILLIS_PER_SECOND, SECONDS_PER_MINUTE};
use crate::domain::asked::Reply as Told;
use crate::domain::cause::Cause;
use crate::openai::fault::Fault;
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;
use core::time::Duration;

// How long after the alarm, or after the device went to sleep with something still to be sent, a last errand may begin; with the half minute that errand is given, the longest the sleep is held off.
const WINDOW_MS: u64 = 45_000;
// The waits before the server is asked again, the last for every try after them.
const WAITS_S: [u64; 7] = [1, 2, 4, 8, 16, 32, 60];
// How long a live feed stands before the next that ends is no failure of the same kind.
const STANDING_MS: u64 = 60_000;
// Whom the owner can write to is read again no sooner than this.
const CONTACTS_MS: u64 = 60_000;
/// The log line of an alarm that fetches.
pub const FETCH_LINE: &str = "transom: the alarm fetches";

/// transom's files, in the order their texts are read and told.
pub const FILES: [&str; 5] = ["session", "outbox", "notices", "settings", "pictures"];
const SESSION: usize = 0;
const OUTBOX: usize = 1;
const NOTICES: usize = 2;
const SETTINGS: usize = 3;
const PICTURES: usize = 4;
/// The files without which nothing is known of a sign-in: one of them that cannot be read is no reason to begin anew over it.
pub const FATAL: [&str; 2] = [FILES[SESSION], FILES[OUTBOX]];
/// The files that go as the sign-in does: the settings are no part of it.
pub const FORGOTTEN: [&str; 4] = [FILES[SESSION], FILES[OUTBOX], FILES[NOTICES], FILES[PICTURES]];

/// The time as the threads read it: since the start, a sleep counted, and by the clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Now {
    pub up_ms: u64,
    pub utc_ms: u64,
}

impl Now {
    const fn utc_s(self) -> u64 {
        self.utc_ms / MILLIS_PER_SECOND
    }
}

/// What the sending thread asks the server in one go: its requests in their order, each made only once the one before it was answered.
pub struct Errand {
    pub requests: Vec<Request>,
    task: Task,
    generation: u64,
}

#[derive(Clone, PartialEq, Eq)]
enum Task {
    SignOut,
    Redeem(Pairing),
    Name,
    // Puts the R1 among the owner's devices, by which its session outlives the pairing.
    Register,
    // Reads an exchange again whose answer the server did not take, to say why.
    Reread(Item),
    Send(Parcel),
    Fetch,
    // Reads again whom the owner can write to.
    Contacts,
}

/// The sending thread's next step.
pub enum Step {
    // Takes the sign-in's files away.
    Forget,
    // Writes the files, each by its name.
    Save(Vec<(usize, String)>),
    Ask(Errand),
    // Draws the id a pairing registers under, a new one every time: two sessions under one id would leave the first with nothing to end it; or the key a message is sent under.
    Draw,
    // Tells the main loop, which holds the sleep off no longer.
    Tell,
    // Waits until it is handed something, for the time given at most, the alarm set for that UTC time or cleared.
    Wait { alarm_s: Option<u64>, limit: Option<Duration> },
}

/// The live feed's thread's next step.
pub enum FeedStep {
    Open(Following),
    // Waits until something changes, for the time given at most.
    Wait(Option<Duration>),
}

/// A feed to follow: the request that opens it, and those made once it is open.
pub struct Following {
    pub request: Request,
    pub opening: Vec<Request>,
    /// The sign-in it is of, by which what it tells is taken.
    pub generation: u64,
}

// The tries that came to nothing, and when the next is made.
#[derive(Default)]
struct Backoff {
    failures: usize,
    until_ms: Option<u64>,
}

impl Backoff {
    fn note_failure(&mut self, now: Now) {
        let wait_s = WAITS_S[self.failures.min(WAITS_S.len() - 1)];
        self.failures += 1;
        self.until_ms = Some(now.up_ms + wait_s * MILLIS_PER_SECOND);
    }

    // The time left, none where the next try is due.
    fn wait(&self, now: Now) -> Option<Duration> {
        self.until_ms.and_then(|until| until.checked_sub(now.up_ms)).filter(|ms| *ms > 0).map(Duration::from_millis)
    }
}

// The time asleep in which the server is asked.
#[derive(Clone, Copy)]
struct Window {
    until_ms: u64,
    is_fetch_due: bool,
}

// How far the note is that a picture's file is about to be read.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Note {
    #[default]
    Unwritten,
    Writing,
    Written,
    Failed,
}

/// A picture to fetch.
pub struct PictureErrand {
    pub request: Request,
    address: String,
    generation: u64,
}

pub struct State {
    link: Link,
    session: Option<Session>,
    // The id drawn for the pairing that waits.
    device: Option<[u8; DEVICE_BYTES]>,
    // Counts the sign-ins: what is told of an earlier one is let go.
    generation: u64,
    pairing: Option<Pairing>,
    // The session to end at the server, which the R1 has forgotten.
    leaving: Option<Session>,
    // How the last sign-in ended, and that the files could not be read, until another sign-in stands.
    farewell: Option<Farewell>,
    is_unreadable: bool,
    is_name_due: bool,
    // The server told the owner's name since it last refused a path with it.
    is_name_fresh: bool,
    // The name an exchange went to that is not the owner's as the R1 knows it, which is asked once.
    asked_handle: Option<String>,
    reread: Option<Item>,
    inbox: Inbox,
    // The lists were read since the start.
    is_listed: bool,
    // Whom the server says the owner can write to; none where it does not.
    contacts: Option<Vec<Contact>>,
    // They may be others by now, and when they were last asked for.
    are_contacts_due: bool,
    contacts_ms: u64,
    // The messages the server took, until the screens are told.
    sent: Vec<Sent>,
    outbox: Outbox,
    notices: Notices,
    pictures: Pictures,
    picture_note: Note,
    interval: Interval,
    is_forget_due: bool,
    // The files that say something else than the state, by their places in `FILES`.
    dirty: [bool; FILES.len()],
    view: View,
    is_awake: bool,
    has_radio: bool,
    is_asking: bool,
    window: Option<Window>,
    last_fetch_s: u64,
    sending: Backoff,
    following: Backoff,
    saving: Backoff,
    // The sending thread is there no more.
    is_ended: bool,
    is_connected: bool,
    // When the live feed that stands was opened.
    opened_ms: u64,
    failure: Option<Cause>,
    is_inbox_new: bool,
    is_opened_new: bool,
    are_contacts_new: bool,
    has_notice: bool,
}

impl Default for State {
    fn default() -> State {
        State {
            link: Link::Reading,
            session: None,
            device: None,
            generation: 0,
            pairing: None,
            leaving: None,
            farewell: None,
            is_unreadable: false,
            is_name_due: false,
            is_name_fresh: false,
            asked_handle: None,
            reread: None,
            inbox: Inbox::default(),
            is_listed: false,
            contacts: None,
            are_contacts_due: false,
            contacts_ms: 0,
            sent: Vec::new(),
            outbox: Outbox::default(),
            notices: Notices::default(),
            pictures: Pictures::default(),
            picture_note: Note::default(),
            interval: Interval::default(),
            is_forget_due: false,
            dirty: [false; FILES.len()],
            view: View::Nothing,
            is_awake: true,
            has_radio: false,
            is_asking: false,
            window: None,
            last_fetch_s: 0,
            sending: Backoff::default(),
            following: Backoff::default(),
            saving: Backoff::default(),
            is_ended: false,
            is_connected: false,
            opened_ms: 0,
            failure: None,
            is_inbox_new: false,
            is_opened_new: false,
            are_contacts_new: false,
            has_notice: false,
        }
    }
}

impl State {
    /// Takes the files' texts, or none of them where the sign-in's were not read. What is left of a sign-in without its session is taken away.
    pub fn take_files(&mut self, texts: Option<[Option<String>; FILES.len()]>) {
        let Some(texts) = texts else {
            self.is_unreadable = true;
            self.link = self.unpaired_link();
            return;
        };
        let text = |place: usize| texts[place].as_deref().unwrap_or_default();
        self.interval = Interval::parse(text(SETTINGS));
        self.session = Session::parse(text(SESSION));
        // A session that does not read is not taken for one that ended.
        self.is_unreadable = self.session.is_none() && texts[SESSION].is_some();
        match &self.session {
            Some(session) => {
                self.outbox = Outbox::parse(text(OUTBOX), session);
                self.notices = Notices::parse(text(NOTICES));
                self.pictures = Pictures::parse(text(PICTURES));
                // What waits to be sent shows before the server is reached.
                (self.is_inbox_new, self.are_contacts_new) = (true, true);
                self.link = Link::Pairing;
                self.generation += 1;
            }
            None => {
                self.farewell = outbox::parse_farewell(text(OUTBOX));
                let is_left = texts[NOTICES].is_some()
                    || texts[PICTURES].is_some()
                    || texts[OUTBOX].is_some() && self.farewell.is_none();
                self.is_forget_due = is_left && !self.is_unreadable;
                self.link = self.unpaired_link();
            }
        }
    }

    // What there is to tell where no one is signed in.
    const fn unpaired_link(&self) -> Link {
        if self.is_unreadable { Link::Unreadable } else { Link::Unpaired(self.farewell) }
    }

    /// Takes the screens' commands; true where a thread has something to do for them.
    pub fn take_commands(&mut self, commands: Vec<Command>) -> bool {
        let has_any = !commands.is_empty();
        for command in commands {
            match command {
                Command::Pair(pairing) => self.begin_pairing(pairing),
                Command::Unpair => {
                    if let Some(session) = self.end_session(false) {
                        self.leaving = Some(session);
                    }
                }
                Command::Answer { id, revision, answer } => self.answer(id, revision, answer),
                Command::Mark { id, is_read } => self.mark(&id, is_read),
                Command::End(id) => {
                    let me = self.me();
                    if self.inbox.get(&id).is_some_and(|exchange| inbox::can_end(exchange, &self.outbox, &me)) {
                        self.let_go(&id);
                        self.put(Item { id, deed: Deed::End });
                    }
                }
                Command::Send { message, refused } => self.post(message, refused),
                Command::LetGo(id) => self.let_go(&id),
                Command::SetInterval(interval) => {
                    self.dirty[SETTINGS] |= interval != self.interval;
                    self.interval = interval;
                }
            }
        }
        has_any
    }

    // A sign-in the server has not named or registered yet gives way to a new code.
    fn begin_pairing(&mut self, pairing: Pairing) {
        let is_paired = self.session.as_ref().is_some_and(Session::is_paired);
        if is_paired || matches!(self.link, Link::Reading | Link::Pairing) {
            return;
        }
        if let Some(session) = self.end_session(false) {
            (self.leaving, self.farewell) = (Some(session), None);
        }
        self.generation += 1;
        self.device = None;
        self.link = Link::Pairing;
        self.pairing = Some(pairing);
    }

    fn answer(&mut self, id: String, revision: u64, answer: Answer) {
        let answer = match answer {
            Answer::Text(text) if !has_words(&text) => return,
            Answer::Text(text) => Answer::Text(text.trim().into()),
            choice => choice,
        };
        if self.session.is_none() || self.outbox.answer_to(&id).is_some() {
            return;
        }
        if self.inbox.get(&id).is_some_and(|exchange| inbox::can_answer(exchange, &self.outbox)) {
            self.let_go(&id);
            self.put(Item { id, deed: Deed::Answer { revision, answer } });
        } else {
            // It closed as the owner answered: what they said is not lost for that.
            self.note_unused(id, Loss::Closed, Some(answer));
        }
    }

    // Takes a message to send, which goes to the disk with its key before it goes out.
    fn post(&mut self, message: Message, refused: Option<String>) {
        if !has_words(&message.text) || !self.session.as_ref().is_some_and(Session::is_paired) {
            return;
        }
        if let Some(key) = refused {
            self.let_go(&key);
        }
        self.outbox.post(Message { text: message.text.trim().into(), ..message });
        self.dirty[OUTBOX] = true;
        self.sending = Backoff::default();
        self.note_changed();
    }

    // What the server does not say whether the owner has read is not marked: a question of theirs nobody answered.
    fn mark(&mut self, id: &str, is_read: bool) {
        let is_told = self.inbox.get(id).is_some_and(|exchange| exchange.is_read.is_some());
        if is_told && self.inbox.get(id).is_some_and(|it| inbox::is_unread(it, &self.outbox) == is_read) {
            self.put(Item { id: id.into(), deed: Deed::Mark(is_read) });
        }
    }

    fn put(&mut self, item: Item) {
        if self.outbox.put(item) {
            self.dirty[OUTBOX] = true;
            self.sending = Backoff::default();
            self.note_changed();
        }
    }

    fn note_unused(&mut self, id: String, loss: Loss, answer: Option<Answer>) {
        self.outbox.note_unused(id, Unused { loss, answer });
        self.dirty[OUTBOX] = true;
        self.note_changed();
    }

    // The owner has read that an answer or a message was not taken, or does something else about it.
    fn let_go(&mut self, id: &str) {
        if self.outbox.let_go(id) {
            self.dirty[OUTBOX] = true;
            self.note_changed();
        }
    }

    fn note_changed(&mut self) {
        self.is_inbox_new = true;
        self.is_opened_new = true;
        self.are_contacts_new |= self.contacts.is_none();
    }

    // The owner's handle, empty while the server has not told it.
    fn me(&self) -> String {
        self.session.as_ref().filter(|session| session.is_paired()).map(Session::handle).unwrap_or_default()
    }

    // Lets go of the sign-in and all that came of it, and gives the session that ended.
    fn end_session(&mut self, is_over: bool) -> Option<Session> {
        let session = self.session.take()?;
        self.farewell = Some(Farewell { is_over, dropped: self.outbox.unsent() });
        self.link = self.unpaired_link();
        self.generation += 1;
        (self.is_name_due, self.is_name_fresh, self.is_listed, self.is_connected) = (false, false, false, false);
        (self.inbox, self.outbox, self.notices) = (Inbox::default(), Outbox::default(), Notices::default());
        self.pictures.clear();
        (self.contacts, self.are_contacts_due, self.sent) = (None, false, Vec::new());
        (self.reread, self.failure, self.has_notice, self.asked_handle) = (None, None, false, None);
        (self.sending, self.following) = (Backoff::default(), Backoff::default());
        // Once the files are gone, how many answers went with them is written in their place.
        self.dirty = [false, self.outbox_farewell().is_some(), false, self.dirty[SETTINGS], false];
        self.is_forget_due = true;
        self.note_changed();
        Some(session)
    }

    fn outbox_farewell(&self) -> Option<Farewell> {
        self.farewell.filter(|farewell| farewell.dropped > 0)
    }

    /// Takes the bytes drawn, as the key of the message that waits for one, else as the id of a pairing; without them no message is sent, and no code is spent.
    pub fn take_drawn(&mut self, bytes: Option<[u8; DEVICE_BYTES]>) {
        if self.outbox.needs_key() {
            self.outbox.take_key(bytes.map(|bytes| hex(&bytes)));
            self.dirty[OUTBOX] = true;
            return self.note_changed();
        }
        self.device = bytes;
        if bytes.is_none() && self.pairing.take().is_some() {
            self.link = Link::Failed(Cause::Refused);
        }
    }

    /// Notes that the sign-in's files are gone, or that they are not, which is tried again later.
    pub fn note_forgotten(&mut self, is_forgotten: bool, now: Now) {
        self.is_forget_due = !is_forgotten;
        if is_forgotten {
            self.saving = Backoff::default();
            return;
        }
        self.saving.note_failure(now);
        // No code is spent on a sign-in that could not be kept.
        if self.pairing.take().is_some() {
            self.link = Link::Failed(Cause::NotWritten);
        }
    }

    /// Sets the screen that shows and whether the device is awake; true where a thread has something to do for it. An exchange whose screen opens is read by it.
    pub fn set_wanted(&mut self, view: View, is_awake: bool, now: Now) -> bool {
        let is_new_view = self.view != view;
        let is_pairing_left = is_new_view && self.view == View::Pairing;
        let is_new_wake = self.is_awake != is_awake;
        (self.view, self.is_awake) = (view, is_awake);
        // A pairing that failed is told until its screen is left, also where that was after the owner had turned to another.
        if is_pairing_left && self.session.is_none() && matches!(self.link, Link::Failed(_)) {
            self.link = self.unpaired_link();
        }
        if is_new_view {
            self.is_opened_new = true;
        }
        if is_new_wake {
            self.has_radio = false;
            (self.sending, self.following) = (Backoff::default(), Backoff::default());
            // What the owner did before the sleep goes out before it; the feed told all there was.
            let is_owing = !is_awake && self.next_task(false).is_some();
            self.window = is_owing.then_some(Window { until_ms: now.up_ms + WINDOW_MS, is_fetch_due: false });
            self.last_fetch_s = now.utc_s();
        }
        if is_new_view || is_new_wake {
            self.read_shown();
        }
        is_new_view || is_new_wake
    }

    // The exchange that shows on a device awake is read.
    fn read_shown(&mut self) {
        if let Some(id) = self.view.exchange().filter(|_| self.is_awake).map(String::from) {
            self.mark(&id, true);
        }
    }

    /// Takes the report for the screens.
    pub fn take_report(&mut self) -> Report {
        let me = self.me();
        let rows = core::mem::take(&mut self.is_inbox_new).then(|| self.to_rows(&me));
        let opened = core::mem::take(&mut self.is_opened_new).then(|| self.to_opened(&me)).flatten();
        let account = self.session.as_ref().and_then(Session::to_account);
        let status = Status {
            link: account.map_or_else(|| self.link.clone(), Link::Paired),
            is_connected: self.is_connected,
            failure: self.failure,
            is_listed: self.is_listed,
            waiting: self.inbox.all().filter(|exchange| inbox::is_waiting(exchange, &self.outbox)).count(),
            answered: self.inbox.all().filter(|exchange| inbox::is_news(exchange, &self.outbox, &me)).count(),
            unsent: self.outbox.unsent(),
            lost: self.outbox.all_unused().filter(|id| self.inbox.get(id).is_none()).cloned().collect(),
            posted: self.outbox.posted(),
            interval: self.interval,
        };
        let contacts = core::mem::take(&mut self.are_contacts_new).then(|| self.to_contacts());
        let sent = core::mem::take(&mut self.sent);
        Report { rows, opened, contacts, sent, has_notice: core::mem::take(&mut self.has_notice), status }
    }

    // Whom the owner can write to: whom the server says, else whom their messages that are not there and the inbox tell of.
    fn to_contacts(&self) -> Vec<Contact> {
        let mut contacts = self.contacts.clone().unwrap_or_else(|| {
            let mut people = self.outbox.people();
            for contact in self.inbox.people(&self.me()) {
                match people.iter_mut().find(|known| known.party.handle == contact.party.handle) {
                    Some(known) => *known = contact,
                    None => people.push(contact),
                }
            }
            people
        });
        for contact in &mut contacts {
            contact.picture = contact.party.picture.as_ref().and_then(|address| self.pictures.get(address));
        }
        contacts
    }

    /// Answers the robot from what is here, asking the server nothing and marking nothing read, the clock on screen `offset` minutes from UTC.
    pub fn answer_robot(&self, question: &Question, offset: i16) -> Told<Opening> {
        let me = self.me();
        let sight = Sight {
            rows: self.inbox.rows(&me, &self.outbox),
            inbox: &self.inbox,
            outbox: &self.outbox,
            contacts: self.to_contacts(),
            me: &me,
            is_listed: self.is_listed,
            is_connected: self.is_connected,
        };
        robot::answer(&sight, question, offset)
    }

    // The messages that are not at the server come first, whatever waits.
    fn to_rows(&self, me: &str) -> Vec<Row> {
        let posted = self.outbox.posted().into_iter().map(|posted| Row {
            id: posted.key,
            part: Part::Recent,
            standing: Standing::Open,
            party: posted.message.to,
            picture: None,
            is_sent: true,
            subject: subject_of("", &posted.message.text),
            urgency: Urgency::Normal,
            at_ms: None,
            is_unread: false,
            is_unsent: !posted.is_refused,
            is_unused: posted.is_refused,
            is_draft: false,
        });
        let mut rows: Vec<Row> = posted.chain(self.inbox.rows(me, &self.outbox)).collect();
        for row in &mut rows {
            row.picture = row.party.picture.as_ref().and_then(|address| self.pictures.get(address));
        }
        rows
    }

    fn to_opened(&self, me: &str) -> Option<Opened> {
        let id = self.view.exchange()?;
        let Some(exchange) = self.inbox.get(id) else {
            return Some(Opened::Gone(self.outbox.unused_of(id).cloned()));
        };
        let detail = Detail {
            exchange: exchange.clone(),
            is_unread: inbox::is_unread(exchange, &self.outbox),
            can_answer: inbox::can_answer(exchange, &self.outbox),
            can_end: inbox::can_end(exchange, &self.outbox, me),
            sending: self.outbox.answer_to(id).cloned(),
            is_ending: self.outbox.is_ending(id),
            unused: self.outbox.unused_of(id).cloned(),
        };
        Some(Opened::Here(detail.into()))
    }

    // What the server is to be asked next; what is on no disk yet waits for that, and with `is_saved` false counts all the same.
    fn next_task(&self, is_saved: bool) -> Option<Task> {
        if self.leaving.is_some() {
            return Some(Task::SignOut);
        }
        if let Some(pairing) = self.pairing.as_ref().filter(|_| !is_saved || !self.is_forget_due) {
            return Some(Task::Redeem(pairing.clone()));
        }
        let session = self.session.as_ref()?;
        if session.name.is_none() || self.is_name_due {
            return Some(Task::Name);
        }
        if !session.is_registered {
            return Some(Task::Register);
        }
        if let Some(item) = &self.reread {
            return Some(Task::Reread(item.clone()));
        }
        // What the server has is read before anything is sent: an answer that does not go through would keep every fetch back.
        if self.window.is_some_and(|window| window.is_fetch_due) {
            return Some(Task::Fetch);
        }
        if let Some(parcel) = self.outbox.next().filter(|_| !is_saved || !self.dirty[OUTBOX]) {
            return Some(Task::Send(parcel));
        }
        None
    }

    fn to_errand(&self, task: Task) -> Option<Errand> {
        let of = |session: &Option<Session>, request: &dyn Fn(&Session) -> Request| {
            session.as_ref().map(|session| alloc::vec![request(session)])
        };
        let requests = match &task {
            Task::SignOut => of(&self.leaving, &Request::sign_out),
            Task::Redeem(pairing) => Some(alloc::vec![Request::redeem(pairing)]),
            Task::Name => of(&self.session, &Request::name),
            Task::Register => of(&self.session, &Request::register),
            Task::Reread(item) => of(&self.session, &|session| Request::exchange(session, &item.id)),
            Task::Send(parcel) => of(&self.session, &|session| parcel.to_request(session)),
            Task::Fetch => self.session.as_ref().map(|session| Request::lists(session).into()),
            Task::Contacts => of(&self.session, &Request::contacts),
        };
        Some(Errand { requests: requests?, task, generation: self.generation })
    }

    // How long until whom the owner can write to is read again; none where that is not due, or a server does not tell it.
    fn contacts_wait(&self, now: Now) -> Option<Duration> {
        let left_ms = (self.contacts_ms + CONTACTS_MS).saturating_sub(now.up_ms);
        (self.are_contacts_due && self.contacts.is_some()).then(|| Duration::from_millis(left_ms))
    }

    /// The sending thread's next step: what is to be written goes before what is to be sent.
    pub fn next_step(&mut self, now: Now) -> Step {
        if self.outbox.needs_key() {
            return Step::Draw;
        }
        if self.saving.wait(now).is_none() {
            if self.is_forget_due {
                return Step::Forget;
            }
            if let Some(texts) = self.take_dirty() {
                return Step::Save(texts);
            }
        }
        if !self.is_awake {
            let Some(window) = self.window else {
                return Step::Wait { alarm_s: self.next_fetch_s(now), limit: self.saving.wait(now) };
            };
            let task = self.next_task(true);
            if task.is_none() || now.up_ms >= window.until_ms {
                self.window = None;
                return Step::Tell;
            }
            if !self.has_radio {
                let left = Duration::from_millis(window.until_ms - now.up_ms);
                return Step::Wait { alarm_s: None, limit: Some(left) };
            }
        }
        let wait = self.sending.wait(now);
        // What is tried once alone waits for nothing.
        let task =
            self.next_task(true).filter(|task| wait.is_none() || matches!(task, Task::SignOut | Task::Redeem(_)));
        if matches!(task, Some(Task::Redeem(_))) && self.device.is_none() {
            return Step::Draw;
        }
        // Behind all else, and only awake: what asks for it holds no sleep off.
        let contacts_wait = self.contacts_wait(now);
        let task = task.or_else(|| (wait.is_none() && contacts_wait == Some(Duration::ZERO)).then_some(Task::Contacts));
        if let Some(errand) = task.and_then(|task| self.to_errand(task)) {
            self.is_asking = true;
            // A code is spent by its first try, and a session is left whether or not the server hears of it.
            match errand.task {
                Task::Redeem(_) => self.pairing = None,
                Task::SignOut => self.leaving = None,
                Task::Contacts => (self.are_contacts_due, self.contacts_ms) = (false, now.up_ms),
                _ => {}
            }
            return Step::Ask(errand);
        }
        let contacts_wait = contacts_wait.filter(|wait| !wait.is_zero());
        Step::Wait { alarm_s: None, limit: [wait, self.saving.wait(now), contacts_wait].into_iter().flatten().min() }
    }

    fn take_dirty(&mut self) -> Option<Vec<(usize, String)>> {
        let session = self.session.as_ref();
        let texts = [
            session.map(Session::to_text),
            session.map_or_else(
                || self.outbox_farewell().map(outbox::farewell_text),
                |session| Some(self.outbox.to_text(session)),
            ),
            session.map(|_| self.notices.to_text()),
            Some(self.interval.to_text()),
            session.map(|_| self.pictures.to_text()),
        ];
        let dirty = core::mem::take(&mut self.dirty);
        if dirty[PICTURES] && self.picture_note == Note::Unwritten {
            self.picture_note = Note::Writing;
        }
        let texts: Vec<(usize, String)> = texts
            .into_iter()
            .enumerate()
            .filter(|(place, _)| dirty[*place])
            .filter_map(|(place, text)| Some((place, text?)))
            .collect();
        (!texts.is_empty()).then_some(texts)
    }

    /// Notes which of the files just written were not, which are written again later; what waits for them is not sent.
    pub fn note_saved(&mut self, unsaved: &[usize], now: Now) {
        if self.picture_note == Note::Writing {
            self.picture_note = if unsaved.contains(&PICTURES) { Note::Failed } else { Note::Written };
        }
        if unsaved.is_empty() {
            self.saving = Backoff::default();
            return;
        }
        unsaved.iter().for_each(|place| self.dirty[*place] = true);
        self.saving.note_failure(now);
        self.failure = Some(Cause::NotWritten);
    }

    // When the alarm fetches next; a clock set back since the last fetch counts it as just made.
    fn next_fetch_s(&mut self, now: Now) -> Option<u64> {
        self.last_fetch_s = self.last_fetch_s.min(now.utc_s());
        let minutes = self.interval.minutes().filter(|_| !self.is_awake && self.session.is_some())?;
        Some(self.last_fetch_s + u64::from(minutes) * SECONDS_PER_MINUTE)
    }

    /// Takes the alarm; true if a fetch is due, which then waits for the radio.
    pub fn take_alarm(&mut self, now: Now) -> bool {
        let is_due = self.next_fetch_s(now).is_some_and(|at| now.utc_s() >= at);
        if is_due {
            self.last_fetch_s = now.utc_s();
            self.sending = Backoff::default();
            self.has_radio = false;
            self.window = Some(Window { until_ms: now.up_ms + WINDOW_MS, is_fetch_due: true });
        }
        is_due
    }

    /// Frees the radio for what is asked of the server while the device sleeps; true if that is news.
    pub fn grant_radio(&mut self) -> bool {
        let is_news = !self.is_awake && !self.has_radio;
        self.has_radio |= is_news;
        is_news
    }

    /// True while nothing here needs the network of a device asleep: the live feed holds off no sleep.
    pub const fn is_off(&self) -> bool {
        self.is_ended || self.window.is_none() && !self.is_asking
    }

    /// Notes that the sending thread has ended, which then holds off no sleep.
    pub fn end_thread(&mut self) {
        self.is_ended = true;
    }

    // Asks again later; asleep, not before the next alarm. A pairing that waits for that tells why.
    fn put_off(&mut self, cause: Cause, now: Now) {
        self.failure = Some(cause);
        if self.session.as_ref().is_some_and(|session| !session.is_paired()) {
            self.link = Link::Failed(cause);
        }
        self.sending.note_failure(now);
        self.window = None;
    }

    // The server answered, but not what was asked: another exchange's turn comes first, and a fetch keeps nothing back that is to be sent.
    fn take_later(&mut self, task: Task, now: Now) {
        match task {
            Task::Send(parcel) => self.outbox.defer(&parcel),
            Task::Reread(item) => {
                self.reread = None;
                self.outbox.defer(&Parcel::One(item));
            }
            Task::Fetch if self.outbox.next().is_some() => {
                self.window = self.window.map(|window| Window { is_fetch_due: false, ..window });
                self.failure = Some(Cause::NoAnswer);
                return self.sending.note_failure(now);
            }
            _ => {}
        }
        self.put_off(Cause::NoAnswer, now);
    }

    /// Takes what an errand came to: the answers up to the first the server did not take, or the fault that left it without.
    pub fn take_answers(&mut self, errand: Errand, result: Result<Vec<Response>, Fault>, now: Now) {
        self.is_asking = false;
        if errand.generation != self.generation || errand.task == Task::SignOut {
            return;
        }
        let responses = match result {
            Ok(responses) => responses,
            Err(fault) => {
                let cause = Cause::from_fault(&fault, Cause::NoAnswer);
                return match errand.task {
                    Task::Redeem(_) => self.link = Link::Failed(cause),
                    // Those known stay, and nothing else waits for it.
                    Task::Contacts => self.are_contacts_due = true,
                    _ => self.put_off(cause, now),
                };
            }
        };
        let Some(last) = responses.last() else { return self.put_off(Cause::NoAnswer, now) };
        match (errand.task, last.verdict()) {
            (Task::Redeem(pairing), verdict) => self.take_redeemed(&pairing, last, verdict),
            (_, Verdict::SessionOver) => self.note_over(),
            (Task::Name, verdict) => self.take_name(last, verdict, now),
            (Task::Contacts, _) => {
                if let Some(contacts) = responses.into_iter().next().and_then(Response::into_contacts) {
                    (self.contacts, self.are_contacts_new) = (Some(contacts), true);
                }
            }
            // The path names whom the message is to, not the owner: under that name nobody ever gets it.
            (Task::Send(parcel), Verdict::Renamed) if parcel.is_message() && last.moved().is_some() => {
                self.are_contacts_due = true;
                self.take_sent(parcel, last, Verdict::Refused, now);
            }
            (_, Verdict::Renamed) if !self.is_name_fresh => self.is_name_due = true,
            (task, Verdict::Later) => self.take_later(task, now),
            (Task::Register, Verdict::Done) => self.note_registered(),
            // The server never takes the device, and ends its session soon.
            (Task::Register, _) => {
                self.leaving = self.end_session(false);
                (self.link, self.farewell) = (Link::Failed(Cause::Refused), None);
            }
            (Task::Fetch, _) => {
                if self.take_lists(responses, now) {
                    self.window = self.window.map(|window| Window { is_fetch_due: false, ..window });
                    self.note_success();
                } else {
                    self.is_name_fresh = false;
                    self.take_later(Task::Fetch, now);
                }
            }
            (Task::Send(parcel), verdict) => self.take_sent(parcel, last, verdict, now),
            (Task::Reread(item), verdict) => self.take_reread(&item, last, verdict, now),
            (Task::SignOut, _) => {}
        }
    }

    fn note_registered(&mut self) {
        if let Some(session) = &mut self.session {
            session.is_registered = true;
            self.dirty[SESSION] = true;
        }
        self.following = Backoff::default();
        self.note_success();
        self.note_changed();
    }

    // The server ended the session: one that was not paired yet has run out as its code would have, and another code is scanned.
    fn note_over(&mut self) {
        let is_paired = self.session.as_ref().is_some_and(Session::is_paired);
        self.end_session(true);
        if !is_paired {
            self.farewell = None;
            self.link = Link::Failed(Cause::CodeExpired);
        }
    }

    fn note_success(&mut self) {
        self.failure = None;
        self.is_name_fresh = false;
        self.sending = Backoff::default();
    }

    fn take_redeemed(&mut self, pairing: &Pairing, response: &Response, verdict: Verdict) {
        let token = response.token().zip(self.device.take());
        match token {
            Some((token, device)) => {
                self.session = Some(Session::new(pairing.server.clone(), token, device));
                self.dirty = [true, true, true, self.dirty[SETTINGS], false];
                (self.farewell, self.is_unreadable) = (None, false);
                self.sending = Backoff::default();
                self.failure = None;
            }
            None => {
                let is_refused = matches!(verdict, Verdict::Refused | Verdict::Conflict);
                self.link = Link::Failed(if is_refused { Cause::CodeExpired } else { Cause::NoAnswer });
            }
        }
    }

    fn take_name(&mut self, response: &Response, verdict: Verdict, now: Now) {
        let Some(session) = &mut self.session else { return };
        match response.name() {
            Some(name) => {
                self.is_name_fresh = session.name.as_ref() == Some(&name);
                self.is_name_due = false;
                if !self.is_name_fresh {
                    session.name = Some(name);
                    self.dirty[SESSION] = true;
                    self.following = Backoff::default();
                }
                self.note_changed();
            }
            // Someone without a name there has no inbox to read.
            None if session.name.is_none() && matches!(verdict, Verdict::Conflict | Verdict::Refused) => {
                self.leaving = self.end_session(false);
                (self.link, self.farewell) = (Link::Failed(Cause::Refused), None);
            }
            None => self.put_off(Cause::NoAnswer, now),
        }
    }

    // True where every list was read, which are then all the inbox holds.
    fn take_lists(&mut self, responses: Vec<Response>, now: Now) -> bool {
        let lists: Option<Vec<Vec<Exchange>>> = responses.into_iter().map(Response::into_list).collect();
        let Some(lists) = lists.filter(|lists| lists.len() == LISTS.len()) else { return false };
        let shown = self.shown_version();
        let is_kept = |id: &str| {
            self.view.exchange() == Some(id) || self.outbox.has_word_of(id) || self.outbox.unused_of(id).is_some()
        };
        self.inbox.replace(lists.into_iter().flatten().collect(), is_kept);
        if self.shown_version() != shown {
            self.read_shown();
        }
        self.is_listed = true;
        self.look(now);
        true
    }

    // True where an answer or an end of the exchange is on its way, or was not taken.
    fn has_word_of(&self, id: &str) -> bool {
        self.outbox.has_word_of(id) || self.outbox.unused_of(id).is_some()
    }

    // Has the notices go over the inbox as it is now.
    fn look(&mut self, now: Now) {
        self.note_changed();
        if !self.is_listed {
            return;
        }
        let me = self.session.as_ref().map(Session::handle).unwrap_or_default();
        let candidates: Vec<Candidate<'_>> = self
            .inbox
            .all()
            .filter(|exchange| exchange.from.handle != me || inbox::is_answered_to(exchange, &me))
            .map(|exchange| Candidate {
                exchange,
                is_unread: inbox::is_unread(exchange, &self.outbox),
                is_answered: self.outbox.answer_to(&exchange.id).is_some(),
                is_sent: exchange.from.handle == me,
            })
            .collect();
        let before = self.notices.clone();
        self.has_notice |= self.notices.look(&candidates, now.utc_ms);
        self.dirty[NOTICES] |= self.notices != before;
    }

    // Takes a copy of an exchange the server told; one whose screen shows is read again as it changes.
    fn merge(&mut self, exchange: Exchange, now: Now) {
        let shown = self.shown_version();
        self.inbox.merge(exchange);
        if self.shown_version() != shown {
            self.read_shown();
        }
        self.look(now);
    }

    // What there is to read of the exchange that shows: its revision and the reply to it.
    fn shown_version(&self) -> Option<(u64, Option<Reply>)> {
        let shown = self.view.exchange().and_then(|id| self.inbox.get(id));
        shown.map(|exchange| (exchange.revision, exchange.reply.clone()))
    }

    fn settle(&mut self, parcel: &Parcel) {
        self.outbox.settle(parcel);
        self.dirty[OUTBOX] = true;
        self.note_success();
        self.note_changed();
    }

    fn take_sent(&mut self, parcel: Parcel, response: &Response, verdict: Verdict, now: Now) {
        let is_taken = verdict == Verdict::Done;
        // What a proxy says in the server's place settles nothing.
        if is_taken && !response.is_document() && !response.is_unread() {
            return self.take_later(Task::Send(parcel), now);
        }
        let (id, deed) = match &parcel {
            Parcel::Reads(ids) => {
                self.settle(&parcel);
                return ids.iter().filter(|_| is_taken).for_each(|id| self.set_read(id, true));
            }
            Parcel::One(Item { id, deed }) => (id.clone(), deed.clone()),
        };
        match deed {
            Deed::Mark(is_read) => {
                self.settle(&parcel);
                if is_taken {
                    self.set_read(&id, is_read);
                }
            }
            // It has ended already, or other changes reached it first: only the exchange itself tells.
            Deed::End if verdict == Verdict::Conflict => self.reread = Some(Item { id, deed }),
            Deed::End => {
                self.settle(&parcel);
                match response.exchange() {
                    Some(exchange) => self.merge(exchange, now),
                    None if !is_taken => self.note_unused(id, Loss::Refused, None),
                    None => {}
                }
            }
            Deed::Send(message) => match (response.exchange(), verdict) {
                (Some(exchange), Verdict::Done) => {
                    self.settle(&parcel);
                    self.note_written(&message.to.handle);
                    self.sent.push(Sent { message, exchange: Some(exchange.id.clone()) });
                    self.merge(exchange, now);
                }
                // The feed brings the exchange.
                (None, Verdict::Done) if response.is_unread() => {
                    self.settle(&parcel);
                    self.note_written(&message.to.handle);
                    self.sent.push(Sent { message, exchange: None });
                }
                (None, Verdict::Done) => self.take_later(Task::Send(parcel), now),
                _ => {
                    self.settle(&parcel);
                    self.outbox.refuse(id, message, response.moved());
                }
            },
            Deed::Answer { answer, .. } => match (response.exchange(), response.first_reply(), verdict) {
                (Some(exchange), _, Verdict::Done) => self.take_accepted(&parcel, exchange, now),
                (None, _, Verdict::Done) if response.is_unread() => {
                    self.settle(&parcel);
                    let by = Party { handle: self.me(), ..Party::default() };
                    let (choice, text) = match &answer {
                        Answer::Choice(key) => (Some(key.clone()), None),
                        Answer::Text(text) => (None, Some(text.clone())),
                    };
                    self.take_first_reply(&id, Reply { by, at_ms: Some(now.utc_ms), choice, text }, answer, now);
                }
                (None, _, Verdict::Done) => self.take_later(Task::Send(parcel), now),
                (_, Some(reply), Verdict::Conflict) if self.inbox.get(&id).is_some() => {
                    self.settle(&parcel);
                    self.take_first_reply(&id, reply, answer, now);
                }
                // The message changed or closed, or the answer had been taken before and its message changed since: only the exchange itself tells.
                (_, _, Verdict::Conflict) => {
                    if let Parcel::One(item) = parcel {
                        self.reread = Some(item);
                    }
                }
                _ => {
                    self.settle(&parcel);
                    self.note_unused(id, Loss::Refused, Some(answer));
                }
            },
        }
    }

    // Whom the owner wrote to last is the first to choose from.
    fn note_written(&mut self, handle: &str) {
        if let Some(contacts) = &mut self.contacts {
            contacts.sort_by_key(|contact| contact.party.handle != handle);
            self.are_contacts_new = true;
        }
    }

    // An answer that was taken has its exchange read.
    fn take_accepted(&mut self, parcel: &Parcel, mut exchange: Exchange, now: Now) {
        exchange.is_read = Some(true);
        // An answer to the server's own, such as whom to allow, changes whom the owner can write to.
        self.are_contacts_due |= exchange.from.handle == SERVER;
        self.settle(parcel);
        self.merge(exchange, now);
    }

    fn take_first_reply(&mut self, id: &str, reply: Reply, answer: Answer, now: Now) {
        let me = self.me();
        let Some(exchange) = self.inbox.get_mut(id) else { return };
        exchange.reply = Some(reply);
        if !exchange.is_ongoing {
            exchange.standing = Standing::Replied;
        }
        (exchange.is_waiting, exchange.is_replyable) = (false, false);
        if !exchange.has_reply(&me, &answer) {
            self.note_unused(id.into(), Loss::AnsweredFirst, Some(answer));
        }
        self.look(now);
    }

    fn take_reread(&mut self, item: &Item, response: &Response, verdict: Verdict, now: Now) {
        let parcel = Parcel::One(item.clone());
        self.reread = None;
        let answer = match &item.deed {
            Deed::Answer { answer, .. } => answer,
            Deed::End => return self.take_reread_end(item, response, verdict, now),
            Deed::Mark(_) | Deed::Send(_) => return,
        };
        match (response.exchange(), verdict) {
            (Some(exchange), Verdict::Done) if exchange.has_reply(&self.me(), answer) => {
                self.take_accepted(&parcel, exchange, now);
            }
            (Some(exchange), Verdict::Done) => {
                let loss = if exchange.reply.is_some() {
                    Loss::AnsweredFirst
                } else if exchange.is_open() && exchange.is_replyable {
                    Loss::Changed
                } else {
                    Loss::Closed
                };
                self.settle(&parcel);
                self.merge(exchange, now);
                self.note_unused(item.id.clone(), loss, Some(answer.clone()));
            }
            (None, Verdict::Done) => self.take_later(Task::Reread(item.clone()), now),
            _ => {
                self.settle(&parcel);
                self.note_unused(item.id.clone(), Loss::Closed, Some(answer.clone()));
            }
        }
    }

    // An exchange that goes on all the same is ended again.
    fn take_reread_end(&mut self, item: &Item, response: &Response, verdict: Verdict, now: Now) {
        match (response.exchange(), verdict) {
            (Some(exchange), Verdict::Done) if exchange.is_ongoing && exchange.is_open() => {
                self.merge(exchange, now);
                self.sending.note_failure(now);
            }
            (None, Verdict::Done) => self.take_later(Task::Reread(item.clone()), now),
            (exchange, _) => {
                self.settle(&Parcel::One(item.clone()));
                if let Some(exchange) = exchange {
                    self.merge(exchange, now);
                }
                self.note_unused(item.id.clone(), Loss::Closed, None);
            }
        }
    }

    fn set_read(&mut self, id: &str, is_read: bool) {
        if let Some(exchange) = self.inbox.get_mut(id) {
            exchange.is_read = Some(is_read);
        }
    }

    /// The live feed's thread's next step: awake it follows the feed of the sign-in there is, on any screen.
    pub fn next_feed_step(&self, now: Now) -> FeedStep {
        let session = self.session.as_ref().filter(|session| session.is_paired() && !self.is_name_due);
        let Some(session) = session.filter(|_| self.is_awake) else { return FeedStep::Wait(None) };
        match self.following.wait(now) {
            Some(wait) => FeedStep::Wait(Some(wait)),
            None => FeedStep::Open(Following {
                request: Request::feed(session),
                opening: core::iter::once(Request::register(session))
                    .chain(Request::lists(session))
                    .chain(core::iter::once(Request::contacts(session)))
                    .collect(),
                generation: self.generation,
            }),
        }
    }

    /// True while a feed is to be followed on.
    const fn is_followed(&self, generation: u64) -> bool {
        self.is_awake && self.generation == generation
    }

    // Takes what an answer to the feed's thread says of the sign-in; true where the feed goes on.
    fn take_feed_verdict(&mut self, response: &Response) -> bool {
        match response.verdict() {
            Verdict::Done => return true,
            Verdict::SessionOver => self.note_over(),
            Verdict::Renamed if !self.is_name_fresh => self.is_name_due = true,
            _ => {}
        }
        false
    }

    /// Takes the answer the feed began with, before its first event; true where it is one.
    pub fn take_feed_answer(&mut self, generation: u64, response: &Response) -> bool {
        self.is_followed(generation) && self.take_feed_verdict(response) && response.is_feed()
    }

    /// Takes the answers to what is asked once the feed is open, whose events are taken after them; true where the feed is followed on.
    pub fn take_opening(&mut self, generation: u64, mut lists: Vec<Response>, now: Now) -> bool {
        if lists.is_empty() || !self.is_followed(generation) {
            return false;
        }
        let registered = lists.remove(0);
        // A server that does not take the device sends the feed all the same.
        if !registered.goes_on() {
            self.take_feed_verdict(&registered);
            return false;
        }
        // A server that does not tell whom the owner can write to is followed all the same.
        let contacts = (lists.len() > LISTS.len()).then(|| lists.remove(LISTS.len())).and_then(Response::into_contacts);
        if !lists.iter().all(|list| self.take_feed_verdict(list)) || !self.take_lists(lists, now) {
            return false;
        }
        (self.is_connected, self.opened_ms) = (true, now.up_ms);
        (self.contacts, self.are_contacts_new) = (contacts, true);
        (self.are_contacts_due, self.contacts_ms) = (false, now.up_ms);
        self.pictures.retry();
        self.note_success();
        true
    }

    /// Takes the feed's events; true where it is followed on.
    pub fn take_events(&mut self, generation: u64, events: Vec<Event>, now: Now) -> bool {
        if !self.is_followed(generation) {
            return false;
        }
        for event in events {
            match event {
                Event::Changed(exchange) => {
                    self.note_name(&exchange);
                    self.note_stranger(&exchange);
                    self.merge(*exchange, now);
                }
                // What the owner answered to it stays readable until they let go of it.
                Event::Gone(id) if self.has_word_of(&id) => {
                    if let Some(exchange) = self.inbox.get_mut(&id) {
                        (exchange.is_replyable, exchange.is_waiting) = (false, false);
                    }
                    self.look(now);
                }
                Event::Gone(id) => {
                    self.inbox.remove(&id);
                    self.look(now);
                }
            }
        }
        true
    }

    // Whoever is in no contact of the owner's may be one since: the server is asked anew.
    fn note_stranger(&mut self, exchange: &Exchange) {
        let me = self.me();
        let handle = &inbox::party_of(exchange, &me).handle;
        let is_known = |contacts: &Vec<Contact>| contacts.iter().any(|contact| contact.party.handle == *handle);
        let is_someone = *handle != me && handle != SERVER && is_handle(handle);
        self.are_contacts_due |= is_someone && !self.contacts.as_ref().is_none_or(is_known);
    }

    // What the owner received alone went to them by their name: where that is another now, the server is asked for it.
    fn note_name(&mut self, exchange: &Exchange) {
        let (to, me) = (&exchange.to.handle, self.me());
        let is_received = exchange.is_read.is_some() && exchange.from.handle != me;
        let is_other = is_received && !exchange.is_to_group && !to.is_empty() && *to != me;
        if is_other && self.asked_handle.as_ref() != Some(to) {
            self.asked_handle = Some(to.clone());
            self.is_name_due = true;
        }
    }

    // The addresses of the pictures the inbox shows, those of the newest exchanges first.
    fn shown_pictures(&self) -> Vec<&str> {
        let me = self.me();
        let mut shown: Vec<(u64, &str)> = self
            .inbox
            .all()
            .filter_map(|exchange| Some((exchange.updated_ms, inbox::party_of(exchange, &me).picture.as_deref()?)))
            .collect();
        shown.sort_by_key(|(at_ms, _)| Reverse(*at_ms));
        shown.into_iter().map(|(_, address)| address).collect()
    }

    // The picture to fetch next, which only a device awake on its live feed does.
    fn wanted_picture(&self) -> Option<PictureErrand> {
        let session = self.session.as_ref().filter(|_| self.is_awake && self.is_connected)?;
        let shown = self.shown_pictures();
        let own = shown.iter().copied().filter(|address| Request::picture(session, address).is_some());
        let address = self.pictures.next(own)?;
        let request = Request::picture(session, address)?;
        Some(PictureErrand { request, address: address.into(), generation: self.generation })
    }

    /// True where the pictures' thread is to be started, which is there only while some lack.
    pub fn begin_pictures(&mut self) -> bool {
        let is_wanted = self.wanted_picture().is_some();
        self.pictures.begin(is_wanted)
    }

    /// The next picture that thread fetches; none where it ends.
    pub fn next_picture(&mut self) -> Option<PictureErrand> {
        let errand = self.wanted_picture();
        if errand.is_none() {
            self.end_pictures();
        }
        errand
    }

    /// Notes that the pictures' thread is gone: what it fetched is written.
    pub fn end_pictures(&mut self) {
        self.dirty[PICTURES] |= self.pictures.end();
    }

    /// Notes that a picture's file is about to be read. `can_read` tells when the note is written: should the app end over the file, the next start knows of it.
    pub fn begin_reading(&mut self, errand: &PictureErrand) {
        if errand.generation == self.generation {
            let shown: Vec<String> = self.shown_pictures().into_iter().map(String::from).collect();
            self.pictures.note_begun(&errand.address, &shown.iter().map(String::as_str).collect());
            self.dirty[PICTURES] = true;
            self.picture_note = Note::Unwritten;
        }
    }

    /// Whether a picture's file may be read; none while the note of it is not written.
    pub fn can_read(&self, errand: &PictureErrand) -> Option<bool> {
        if errand.generation != self.generation || self.is_ended {
            return Some(false);
        }
        match self.picture_note {
            Note::Unwritten | Note::Writing => None,
            Note::Written => Some(true),
            Note::Failed => Some(false),
        }
    }

    /// Takes what came of a picture; true where the screens show it. What fails as the device goes to sleep is no fault.
    pub fn take_picture(&mut self, errand: PictureErrand, outcome: Outcome) -> bool {
        if errand.generation != self.generation || !self.is_awake && outcome == Outcome::Lost {
            return false;
        }
        let shown: Vec<String> = self.shown_pictures().into_iter().map(String::from).collect();
        let shown = shown.iter().map(String::as_str).collect();
        let is_drawn = self.pictures.take(errand.address, outcome, &shown);
        self.is_inbox_new |= is_drawn;
        self.are_contacts_new |= is_drawn;
        is_drawn
    }

    /// Notes a feed's end, or that none could be had: the next is tried after a wait, the shortest where this one had stood for a minute.
    pub fn note_feed_end(&mut self, generation: u64, fault: Option<&Fault>, now: Now) {
        if !self.is_followed(generation) {
            self.is_connected = false;
            return;
        }
        let is_opened = core::mem::take(&mut self.is_connected);
        if is_opened && now.up_ms.saturating_sub(self.opened_ms) >= STANDING_MS {
            self.following = Backoff::default();
        }
        if !is_opened {
            self.failure = Some(fault.map_or(Cause::NoAnswer, |fault| Cause::from_fault(fault, Cause::NoAnswer)));
        }
        if !self.is_name_due {
            self.is_name_fresh = false;
            self.following.note_failure(now);
        }
    }
}

#[cfg(test)]
mod message_tests;
#[cfg(test)]
mod tests;
