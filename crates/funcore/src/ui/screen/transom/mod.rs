//! transom's screens: the inbox, an exchange and transom's own settings; the window that pairs is the one that scans keys.

mod page;
mod stops;
mod words;

use super::bar::BarWords;
use super::voice::Voice;
use super::{FORWARD, Screen, View};
use crate::base::time::MILLIS_PER_SECOND;
use crate::domain::cause::Cause;
use crate::domain::chat::tools::Destination;
use crate::domain::scene::{FETCH, SETTINGS, TRANSOM};
use crate::domain::settings::Settings;
use crate::domain::transom::drafts::{Chore, Kept};
use crate::domain::transom::exchange::Party;
use crate::domain::transom::message::{Contact, is_handle};
use crate::domain::transom::pairing::Pairing;
use crate::domain::transom::screens::{
    Account, Command, Farewell, Link, Part, Report, Row, Status, View as TransomView,
};
use crate::domain::transom::settings::Interval;
use crate::domain::uses::Use;
use crate::domain::voice::Bid;
use crate::gfx::motion::Edge;
use crate::gfx::portrait::Portrait;
use crate::ui::Ui;
use crate::ui::grid::Grid;
use crate::ui::item::{Face, Item, Look, Role};
use crate::ui::keys::Keyboard;
use crate::ui::robot::Reaction;
use crate::ui::textroom::TextRoom;
use crate::ui::textroom::talk::Line;
use crate::ui::view::lines::List;
use crate::ui::words::{CONNECTING, cause_word};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use page::{Block, Compose, Draft, Open};
use stops::Stop;

const NO_MESSAGES: &str = "NO MESSAGES YET";
const NEW_MESSAGE: &str = "NEW MESSAGE";
const ASK_OR_TELL: &str = "ASK OR TELL SOMEONE";
const NOBODY: &str = "NOBODY TO WRITE TO YET";
const NOT_REACHED: &str = "SERVER NOT REACHED YET";
const YOUR_NAME: &str = "YOUR NAME";
const SERVER: &str = "SERVER";
const UNPAIR: &str = "UNPAIR";
const CLICK_TO_UNPAIR: &str = "CLICK AGAIN TO UNPAIR";
const THIS_DEVICE: &str = "THIS DEVICE";
const WHILE_ASLEEP: &str = " ASLEEP";
const PAIRED: &str = "PAIRED";
const NOT_READABLE: &str = "SIGN-IN NOT READ";
const LOST_NOTE: &str = "ITS MESSAGE IS GONE";
const NO_SERVER: &str = "SERVER SILENT";
// What a face's badge says of its line.
const WAITING_BADGE: &str = icon!("question_mark");
const ONGOING_BADGE: &str = icon!("autorenew");
const SENT_BADGE: &str = icon!("arrow_upward");
const SETTINGS_ICON: &str = icon!("tune");
const FETCH_ICON: &str = icon!("sync");
const SERVER_ICON: &str = icon!("dns");
const NAME_ICON: &str = icon!("badge");
const UNPAIR_ICON: &str = icon!("link_off");
const LOST_ICON: &str = icon!("warning");
const PAIRED_ICON: &str = icon!("check_circle");
const NEW_ICON: &str = icon!("edit_square");
pub(super) const ICONS: [&str; 11] = [
    WAITING_BADGE,
    ONGOING_BADGE,
    SENT_BADGE,
    SETTINGS_ICON,
    FETCH_ICON,
    SERVER_ICON,
    NAME_ICON,
    UNPAIR_ICON,
    LOST_ICON,
    PAIRED_ICON,
    NEW_ICON,
];
// The line of the inbox its first exchange stands on, under the new message's.
const ROWS_FROM: usize = 1;
// The settings' lines, in their order.
const FETCH_LINE: usize = 0;
const SERVER_LINE: usize = 1;
const NAME_LINE: usize = 2;
const UNPAIR_LINE: usize = 3;
const SETTING_LINES: usize = 4;
// Two clicks sooner than this are one that slipped: the second confirms nothing.
const REARM_NS: u64 = 500_000_000;
// How much of a subject runs by on its line, in lines of small letters.
const SUBJECT_LINES: usize = 2;

// Which of transom's screens shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::ui) enum TransomPage {
    Inbox,
    // An exchange, or a message being written.
    Exchange,
    // Whom to write a new message to.
    Contacts,
    Settings,
}

// What a line of the inbox is of.
enum Entry {
    New,
    Exchange(String),
    Lost,
    Settings,
}

// What a face is drawn from, and its badge.
type Drawn = (Look, Option<&'static str>);

pub(crate) struct Transom {
    status: Status,
    rows: Vec<Row>,
    contacts: Vec<Contact>,
    // The faces of the lines of the list that shows, the inbox or the contacts, in their order.
    faces: Vec<Arc<Face>>,
    // Each of them once, with what it is drawn from.
    drawn: Vec<(Drawn, Arc<Face>)>,
    pub(crate) grid: Grid,
    commands: Vec<Command>,
    open: Open,
    drafts: Vec<Draft>,
    messages: Vec<Compose>,
    // The recording that waits for another try at writing it down.
    kept: Option<Kept>,
    pub(super) is_typing: bool,
    pub(in crate::ui) keys: Keyboard,
    pub(crate) band: Edge,
    pub(super) voice: Voice,
    pub(super) bids: Vec<Bid<Chore>>,
    // What a click would have done as the button went down: it does nothing else as the button is let go.
    pressed: Option<Stop>,
    // When the line that ends an exchange or the pairing was armed.
    armed_ns: u64,
    // The exchange being answered as the button went down, with the revision that showed; and the same of what was said last, which its words come back to.
    saying: Option<(String, u64)>,
    said: Option<(String, u64)>,
    lines: Vec<Line>,
    blocks: Vec<Block>,
    height: i32,
    speaker: String,
    title: String,
    pub(in crate::ui) room: TextRoom<i32>,
}

impl Transom {
    pub(crate) fn new(keys: Keyboard) -> Transom {
        Transom {
            status: Status::default(),
            rows: Vec::new(),
            contacts: Vec::new(),
            faces: Vec::new(),
            drawn: Vec::new(),
            grid: Grid::empty(),
            commands: Vec::new(),
            open: Open::default(),
            drafts: Vec::new(),
            messages: Vec::new(),
            kept: None,
            is_typing: false,
            keys,
            band: Edge::still(0.0),
            voice: Voice::default(),
            bids: Vec::new(),
            pressed: None,
            armed_ns: 0,
            saying: None,
            said: None,
            lines: Vec::new(),
            blocks: Vec::new(),
            height: 0,
            speaker: String::new(),
            title: String::new(),
            room: TextRoom::default(),
        }
    }

    // The sign-in the window ended with, none where there was none before.
    const fn farewell(&self) -> Option<Farewell> {
        match self.status.link {
            Link::Unpaired(farewell) => farewell,
            _ => None,
        }
    }
}

impl Ui {
    /// The screen of transom's that shows.
    pub fn transom_view(&self) -> TransomView {
        match self.screen {
            Some(Screen::Key) if self.is_pairing_shown() => TransomView::Pairing,
            Some(Screen::Transom(TransomPage::Exchange)) => {
                let id = self.transom.open.id.clone();
                if self.composed().is_some() { TransomView::Message(id) } else { TransomView::Exchange(id) }
            }
            Some(Screen::Transom(_)) => TransomView::Inbox,
            _ => TransomView::Nothing,
        }
    }

    /// The settings for the conversation, in which transom's tool is on only while the R1 is paired.
    pub fn chat_settings(&self) -> Settings {
        self.settings.for_chat(matches!(self.transom.status.link, Link::Paired(_)))
    }

    /// The commands transom's screens made since this was last taken.
    pub fn take_transom_commands(&mut self) -> Vec<Command> {
        core::mem::take(&mut self.transom.commands)
    }

    /// The bids an exchange's button made since this was last taken.
    pub fn take_transom_bids(&mut self) -> Vec<Bid<Chore>> {
        core::mem::take(&mut self.transom.bids)
    }

    /// Takes the report of transom's threads; true if the screen changed.
    #[must_use]
    pub fn take_transom_report(&mut self, report: Report, now_ns: u64) -> bool {
        let Report { rows, opened, contacts, sent, has_notice, status } = report;
        if has_notice {
            self.notice(true);
        }
        let does_show = matches!(self.screen, Some(Screen::Transom(_)));
        let has_new_word = words::home_word(&status) != words::home_word(&self.transom.status);
        let counts = |status: &Status| (status.waiting, status.answered);
        let has_new_greeting = counts(&status) != counts(&self.transom.status) && self.does_greeting_show();
        let has_new_status = status != self.transom.status;
        let chosen = self.entry_at(self.transom.grid.selection);
        let previous = core::mem::replace(&mut self.transom.status, status);
        let has_new_rows = rows.is_some() || contacts.is_some();
        // First, since the inbox's first line tells whether there is anyone to write to.
        if let Some(contacts) = contacts {
            self.take_contacts(contacts);
        }
        if let Some(rows) = rows {
            self.take_transom_rows(rows, chosen);
        }
        if let Some(opened) = opened {
            self.take_opened(opened, now_ns);
        }
        // Its first line tells whether the server was reached where there is nobody to write to.
        if self.transom.status.is_connected != previous.is_connected
            && self.screen == Some(Screen::Transom(TransomPage::Inbox))
        {
            self.deal_lines(List::Transom, |index| index < ROWS_FROM);
        }
        if self.transom.status.posted != previous.posted || !sent.is_empty() {
            self.follow_messages(&sent);
        }
        if has_new_status && self.screen == Some(Screen::Transom(TransomPage::Settings)) {
            self.lay_lines(List::Transom, SETTING_LINES);
        }
        let is_window_new = self.follow_link(&previous.link, now_ns);
        let is_line = has_new_word && self.redeal_lines(&[Use::Open(Destination::Transom)]);
        does_show && (has_new_status || has_new_rows) || is_window_new || is_line || has_new_greeting
    }

    // Follows the sign-in: the window that pairs tells what it came to, and a sign-in that ended lets go of what was of it and shows the window in place of its screens. True if the screen changed.
    fn follow_link(&mut self, previous: &Link, now_ns: u64) -> bool {
        let was_paired = matches!(previous, Link::Paired(_));
        let is_paired = matches!(self.transom.status.link, Link::Paired(_));
        if was_paired && !is_paired {
            if self.transom.kept.take().is_some() {
                self.transom.bids.push(Bid::Job(Chore::LetGo));
            }
            let does_show = matches!(self.screen, Some(Screen::Transom(_)));
            if does_show {
                self.leave_screen();
            }
            self.transom.drafts.clear();
            self.transom.messages.clear();
            self.transom.contacts.clear();
            self.transom.said = None;
            if does_show {
                self.open_pairing();
                return true;
            }
        }
        // What the files hold was read: the inbox they told of nothing yet gives way to the window.
        if *previous == Link::Reading && !is_paired && matches!(self.screen, Some(Screen::Transom(_))) {
            self.open_pairing();
            return true;
        }
        *previous != self.transom.status.link && self.follow_pairing(was_paired, now_ns)
    }

    // What a line of the inbox is of: the new message's, the exchanges', that of the answers that are lost where there are such, and that of the settings.
    fn entry_at(&self, line: usize) -> Entry {
        let Some(row) = line.checked_sub(ROWS_FROM) else { return Entry::New };
        match self.transom.rows.get(row) {
            Some(row) => Entry::Exchange(row.id.clone()),
            None if line < self.settings_line() => Entry::Lost,
            None => Entry::Settings,
        }
    }

    // The line an inbox opens on: its first exchange, what is to be read before anything is written.
    fn first_line(&self) -> usize {
        if self.transom.rows.is_empty() { 0 } else { ROWS_FROM }
    }

    fn line_of(&self, id: &str) -> Option<usize> {
        self.transom.rows.iter().position(|row| row.id == id).map(|row| ROWS_FROM + row)
    }

    // The rows come in their order; the line chosen stays what it was of.
    fn take_transom_rows(&mut self, rows: Vec<Row>, chosen: Entry) {
        let was_empty = self.transom.rows.is_empty();
        let open = &self.transom.open.id;
        self.transom.drafts.retain(|draft| draft.id == *open || rows.iter().any(|row| row.id == draft.id));
        self.transom.rows = rows;
        self.mark_drafts();
        let place = match chosen {
            // Nobody chose it where nothing else was there yet.
            Entry::New if was_empty => self.first_line(),
            Entry::New => 0,
            Entry::Exchange(id) => {
                self.line_of(&id).unwrap_or(self.transom.grid.selection.min(self.transom.rows.len()))
            }
            Entry::Lost => ROWS_FROM + self.transom.rows.len(),
            Entry::Settings => self.settings_line(),
        };
        let inbox = Some(Screen::Transom(TransomPage::Inbox));
        if self.screen == inbox || self.is_pairing_shown() && self.keying.window.beneath == inbox {
            self.lay_inbox(place);
        }
    }

    // Has the rows tell what waits for the owner's click: a message begun stands over them, by whom it is to, and an exchange with words to it is marked.
    fn mark_drafts(&mut self) {
        let mut rows = core::mem::take(&mut self.transom.rows);
        rows.retain(|row| !is_handle(&row.id));
        for row in &mut rows {
            row.is_draft = self.transom.drafts.iter().any(|draft| draft.id == row.id);
        }
        let contacts = &self.transom.contacts;
        let begun = self.transom.messages.iter().filter_map(|message| {
            let known = contacts.iter().find(|contact| contact.party.handle == message.id);
            message.to_row(known.and_then(|contact| contact.picture.clone()))
        });
        self.transom.rows = begun.chain(rows).collect();
    }

    // Has the inbox, where it shows, follow words that came for a page left.
    fn follow_drafts(&mut self) {
        if self.screen == Some(Screen::Transom(TransomPage::Inbox)) {
            let (chosen, rows) = (self.entry_at(self.transom.grid.selection), core::mem::take(&mut self.transom.rows));
            self.take_transom_rows(rows, chosen);
        }
    }

    fn lay_inbox(&mut self, place: usize) {
        self.draw_faces();
        let count = self.inbox_count();
        if self.transom.grid.items == Some(count) {
            self.transom.grid.choose(place);
        } else {
            self.transom.grid.redeal();
            self.transom.grid.set_items_at(count, place);
        }
        self.deal_lines(List::Transom, |_| true);
    }

    // While what is kept is not read yet the inbox shows, which tells so.
    pub(super) fn open_transom(&mut self) {
        match self.transom.status.link {
            Link::Reading | Link::Paired(_) => self.show_inbox(self.first_line()),
            Link::Unpaired(_) | Link::Unreadable | Link::Pairing | Link::Failed(_) => self.open_pairing(),
        }
    }

    fn inbox_count(&self) -> usize {
        self.settings_line() + 1
    }

    fn settings_line(&self) -> usize {
        ROWS_FROM + self.transom.rows.len() + usize::from(!self.transom.status.lost.is_empty())
    }

    fn show_inbox(&mut self, line: usize) {
        self.armed = None;
        self.mark_drafts();
        self.draw_faces();
        self.screen = Some(Screen::Transom(TransomPage::Inbox));
        let count = self.inbox_count();
        self.show_lines(List::Transom, count, Some(line.min(count - 1)));
    }

    // The inbox on the line it was left by.
    pub(super) fn go_back_to_inbox(&mut self) {
        let left = self.screen;
        self.leave_screen();
        self.mark_drafts();
        let line = match left {
            Some(Screen::Transom(TransomPage::Settings)) => self.settings_line(),
            Some(Screen::Transom(TransomPage::Contacts)) => 0,
            _ => {
                let of_page = self.line_of(&self.transom.open.id);
                of_page.unwrap_or_else(|| if self.composed().is_some() { 0 } else { self.first_line() })
            }
        };
        self.show_inbox(line);
    }

    // Lays the inbox that lies under the window that paired.
    pub(super) fn lay_paired_inbox(&mut self) {
        self.draw_faces();
        let count = self.inbox_count();
        self.show_lines(List::Transom, count, Some(self.first_line()));
    }

    fn show_contacts(&mut self) {
        self.depart(FORWARD);
        self.armed = None;
        self.draw_contact_faces();
        self.screen = Some(Screen::Transom(TransomPage::Contacts));
        self.show_lines(List::Transom, self.transom.contacts.len(), Some(0));
    }

    // Whom the owner can write to, the one chosen staying so while they show.
    fn take_contacts(&mut self, contacts: Vec<Contact>) {
        let chosen = self.transom.contacts.get(self.transom.grid.selection).map(|contact| contact.party.handle.clone());
        self.transom.contacts = contacts;
        match self.screen {
            Some(Screen::Transom(TransomPage::Contacts)) => {}
            Some(Screen::Transom(TransomPage::Inbox)) => {
                self.deal_lines(List::Transom, |index| index < ROWS_FROM);
                return;
            }
            _ => return,
        }
        if self.transom.contacts.is_empty() {
            return self.go_back_to_inbox();
        }
        self.draw_contact_faces();
        let place = self.transom.contacts.iter().position(|contact| Some(&contact.party.handle) == chosen.as_ref());
        self.transom.grid.redeal();
        self.transom.grid.set_items_at(self.transom.contacts.len(), place.unwrap_or(0));
        self.deal_lines(List::Transom, |_| true);
    }

    fn contact_item(&self, index: usize) -> Option<Item> {
        let contact = self.transom.contacts.get(index)?;
        let name = words::first_line(words::name_of(&contact.party), self.line_room(List::Transom));
        let item = Item::lead(name, words::contact_word(contact));
        Some(Item { face: self.transom.faces.get(index).cloned(), ..item })
    }

    pub(crate) fn transom_item(&self, index: usize) -> Option<Item> {
        match self.screen {
            Some(Screen::Transom(TransomPage::Settings)) => self.transom_setting_item(index),
            Some(Screen::Transom(TransomPage::Contacts)) => self.contact_item(index),
            _ => self.inbox_item(index),
        }
    }

    fn inbox_item(&self, index: usize) -> Option<Item> {
        let face = |line: usize| self.transom.faces.get(line).cloned();
        let Some(row) = index.checked_sub(ROWS_FROM) else {
            let word = match (self.transom.contacts.is_empty(), self.transom.status.is_connected) {
                (false, _) => ASK_OR_TELL,
                (true, true) => NOBODY,
                (true, false) => NOT_REACHED,
            };
            return Some(Item { face: face(index), ..Item::lead(NEW_MESSAGE, word) });
        };
        let Some(row) = self.transom.rows.get(row) else {
            let (lost, settings) = (self.transom.status.lost.len(), self.settings_line());
            if index == settings {
                let word = words::interval_word(self.transom.status.interval);
                let item = Item::lead(SETTINGS, format!("{FETCH}: {word}"));
                return Some(Item { face: self.transom.faces.last().cloned(), ..item });
            }
            let item = Item::lead(words::lost_words(lost), LOST_NOTE);
            return (index < settings).then(|| Item { face: face(index), ..item });
        };
        let subject = words::first_line(words::summary_of(&row.subject), SUBJECT_LINES * self.line_room(List::Transom));
        let now_ms = self.utc.unwrap_or_default() * MILLIS_PER_SECOND;
        let item = Item::lead(subject, words::row_word(row, now_ms, self.settings.offset));
        Some(Item { face: face(index), ..item })
    }

    fn draw_faces(&mut self) {
        let of_row = |row: &Row| {
            let badge = match row.part {
                Part::Waiting => Some(WAITING_BADGE),
                Part::Ongoing => Some(ONGOING_BADGE),
                Part::Answered | Part::Recent => row.is_sent.then_some(SENT_BADGE),
            };
            (look_of(&row.party, row.picture.as_ref()), badge)
        };
        let [new, lost, settings] = [NEW_ICON, LOST_ICON, SETTINGS_ICON].map(|icon| (Look::Icon(icon), None));
        let rows = self.transom.rows.iter().map(of_row);
        self.draw_looks(core::iter::once(new).chain(rows).chain([lost, settings]).collect());
    }

    fn draw_contact_faces(&mut self) {
        let contacts = self.transom.contacts.iter();
        self.draw_looks(contacts.map(|contact| (look_of(&contact.party, contact.picture.as_ref()), None)).collect());
    }

    // Draws the faces of a list, but for those that are drawn already.
    fn draw_looks(&mut self, looks: Vec<Drawn>) {
        let mut drawn = core::mem::take(&mut self.transom.drawn);
        drawn.retain(|(look, _)| looks.contains(look));
        self.transom.faces.clear();
        for look in looks {
            let place = drawn.iter().position(|one| one.0 == look).unwrap_or_else(|| {
                let face = Arc::new(Face::new(&self.kit(), &look.0, look.1));
                drawn.push((look, face));
                drawn.len() - 1
            });
            self.transom.faces.push(Arc::clone(&drawn[place].1));
        }
        self.transom.drawn = drawn;
    }

    fn transom_setting_item(&self, index: usize) -> Option<Item> {
        let status = &self.transom.status;
        let account = match &status.link {
            Link::Paired(account) => Some(account),
            _ => None,
        };
        let told = |tell: fn(&Account) -> &str| account.map_or_else(String::new, |account| tell(account).into());
        let is_armed = self.armed == Some((List::Transom, UNPAIR_LINE));
        let item = match index {
            FETCH_LINE => {
                let word = words::interval_word(status.interval);
                let when = if status.interval.minutes().is_some() { WHILE_ASLEEP } else { "" };
                Item::lead(FETCH, format!("{word}{when}")).with_icon(FETCH_ICON)
            }
            SERVER_LINE => named(SERVER, told(|account| &account.host)).with_icon(SERVER_ICON),
            NAME_LINE => named(YOUR_NAME, told(|account| &account.handle)).with_icon(NAME_ICON),
            UNPAIR_LINE if is_armed => {
                let word = match status.unsent {
                    0 => CLICK_TO_UNPAIR.into(),
                    unsent => format!("{CLICK_TO_UNPAIR}, {unsent} NOT SENT"),
                };
                Item::lead(UNPAIR, word).with_icon(UNPAIR_ICON)
            }
            UNPAIR_LINE => Item::lead(UNPAIR, THIS_DEVICE).with_icon(UNPAIR_ICON),
            _ => return None,
        };
        Some(item)
    }

    pub(super) fn pick_transom(&mut self, now_ns: u64) {
        let selection = self.transom.grid.selection;
        if self.screen == Some(Screen::Transom(TransomPage::Settings)) {
            return self.pick_transom_setting(selection, now_ns);
        }
        if self.screen == Some(Screen::Transom(TransomPage::Contacts)) {
            if let Some(contact) = self.transom.contacts.get(selection) {
                let party = contact.party.clone();
                self.depart(FORWARD);
                self.open_message(party);
            }
            return;
        }
        let id = match self.entry_at(selection) {
            Entry::New if self.transom.contacts.is_empty() => return self.swing_line(),
            Entry::New => return self.show_contacts(),
            Entry::Exchange(id) => Some(id),
            Entry::Lost => self.transom.status.lost.first().cloned(),
            Entry::Settings => None,
        };
        match id {
            Some(id) => {
                self.depart(FORWARD);
                self.open_entry(id);
            }
            None => {
                self.depart(FORWARD);
                self.armed = None;
                self.screen = Some(Screen::Transom(TransomPage::Settings));
                self.show_lines(List::Transom, SETTING_LINES, None);
            }
        }
    }

    // A click steps the interval on to the next; one on the line that unpairs arms it, and the next click on it unpairs.
    fn pick_transom_setting(&mut self, line: usize, now_ns: u64) {
        let was_armed = self.armed == Some((List::Transom, line));
        if was_armed && !self.is_rearmed(now_ns) {
            return;
        }
        self.armed = None;
        match line {
            FETCH_LINE => {
                let interval = next_interval(self.transom.status.interval);
                self.transom.status.interval = interval;
                self.transom.commands.push(Command::SetInterval(interval));
                self.deal_lines(List::Transom, |_| true);
            }
            UNPAIR_LINE if was_armed => {
                self.transom.commands.push(Command::Unpair);
                self.deal_lines(List::Transom, |_| true);
            }
            UNPAIR_LINE => {
                self.transom.armed_ns = now_ns;
                self.arm(List::Transom, line);
            }
            _ => self.swing_line(),
        }
    }

    // True once a click may confirm what an earlier one armed.
    const fn is_rearmed(&self, now_ns: u64) -> bool {
        now_ns.saturating_sub(self.transom.armed_ns) >= REARM_NS
    }

    // What the window tells of a scanned text; one that is a pairing's goes to the threads.
    pub(super) fn pair_by(&mut self, code: &[u8], now_ns: u64) -> Result<(), &'static str> {
        let text = core::str::from_utf8(code).unwrap_or_default();
        match Pairing::parse(text) {
            Ok(pairing) => {
                self.transom.status.link = Link::Pairing;
                self.transom.commands.push(Command::Pair(pairing));
                Ok(())
            }
            Err(flaw) => {
                self.react(Reaction::Shake, now_ns);
                Err(words::flaw_word(text, flaw))
            }
        }
    }

    pub(super) const fn transom_link(&self) -> &Link {
        &self.transom.status.link
    }

    // The line under the scan's, of a sign-in that ended: how, and how many answers went with it; or that what the R1 keeps of one does not read, and goes with the next pairing.
    pub(super) fn farewell_item(&self) -> Option<Item> {
        if self.transom.status.link == Link::Unreadable {
            return Some(Item::lead(NOT_READABLE, "PAIRING DROPS WHAT WAITS").with_icon(UNPAIR_ICON));
        }
        let farewell = self.transom.farewell()?;
        Some(Item::lead(words::farewell_word(farewell), words::dropped_words(farewell.dropped)).with_icon(UNPAIR_ICON))
    }

    // The window's lines once the R1 is paired: with which server, and as whom.
    pub(super) fn paired_item(&self, index: usize) -> Option<Item> {
        let Link::Paired(account) = &self.transom.status.link else { return None };
        Some(match index {
            0 => Item::lead(PAIRED, "CLICK TO GO ON").with_icon(PAIRED_ICON),
            1 => named(SERVER, account.host.clone()).with_icon(SERVER_ICON),
            2 => named(YOUR_NAME, account.handle.clone()).with_icon(NAME_ICON),
            _ => return None,
        })
    }

    pub(super) fn write_transom_word(&self, text: &mut String) {
        text.push_str(&words::home_word(&self.transom.status));
    }

    // How many questions wait on the owner, and how many answers they have not read, for home's greeting.
    pub(in crate::ui) const fn transom_waiting(&self) -> (usize, usize) {
        (self.transom.status.waiting, self.transom.status.answered)
    }

    // What the bar tells while the live feed does not stand: that it connects, or why it failed.
    fn transom_status(&self) -> Option<&'static str> {
        let status = &self.transom.status;
        match (&status.link, status.is_connected, status.failure) {
            (Link::Reading, ..) | (_, false, None) => Some(CONNECTING),
            // Nobody's answer is meant here.
            (_, false, Some(Cause::NoAnswer)) => Some(NO_SERVER),
            (_, false, Some(cause)) => Some(cause_word(cause)),
            (_, true, _) => None,
        }
    }

    pub(super) fn view_transom(&self) -> View<'_> {
        let (status, count) = (self.transom_status(), self.transom.rows.len());
        let name = match self.screen {
            Some(Screen::Transom(TransomPage::Settings)) => SETTINGS,
            Some(Screen::Transom(TransomPage::Contacts)) => NEW_MESSAGE,
            _ => TRANSOM,
        };
        let words = if name != TRANSOM {
            BarWords { place: self.place_in(List::Transom), ..BarWords::default() }
        } else {
            BarWords {
                status,
                subject: (count == 0 && status.is_none()).then_some(NO_MESSAGES),
                place: self.entry_place(List::Transom, ROWS_FROM, count),
                ..BarWords::default()
            }
        };
        View::Lines { list: List::Transom, name, words }
    }
}

// Whom a line is of: their picture where it is there, else their initials.
fn look_of(party: &Party, picture: Option<&Arc<Portrait>>) -> Look {
    picture.map_or_else(|| Look::Initials(words::initials_of(party)), |picture| Look::Portrait(Arc::clone(picture)))
}

// A line whose word may be long, which has a line of its own in the narrowest theme.
fn named(name: &'static str, word: String) -> Item {
    Item { role: Role::Named, ..Item::lead(name, word) }
}

// The interval after this one, the first after the last.
fn next_interval(interval: Interval) -> Interval {
    let at = Interval::ALL.iter().position(|one| *one == interval).map_or(0, |at| at + 1);
    Interval::ALL[at % Interval::ALL.len()]
}
