use super::bar::BarWords;
use super::typing::KeyboardId;
use super::{BACKWARD, FORWARD, Screen, View, take_changed};
use crate::domain::chat::tools::Destination;
use crate::domain::scene::SPELLINGS;
use crate::domain::signal::spellings::{self, Change, to_spelling};
use crate::domain::uses::Use;
use crate::ui::Ui;
use crate::ui::grid::Grid;
use crate::ui::item::Item;
use crate::ui::keys::Keyboard;
use crate::ui::robot::Reaction;
use crate::ui::view::lines::List;
use crate::ui::words::{CLICK_TO_REMOVE, NEW, NONE_KEPT};
use alloc::string::String;
use core::fmt::Write;

const NEW_ICON: &str = icon!("keyboard");
const SPELLING_ICON: &str = icon!("match_case");
pub(super) const ICONS: [&str; 2] = [NEW_ICON, SPELLING_ICON];
const AS_WRITTEN: &str = "TYPE A WORD AS IT IS WRITTEN";
const WRITTEN_SO: &str = "WRITTEN SO WHEN SAID";
const NEW_SPELLING: &str = "NEW SPELLING";
const TYPE_A_WORD: &str = "TYPE A WORD";
const KEYS_SPEECH: &str = "The word as it is written?";
// The list's first line raises the keys; the spellings follow it.
const FIRST_ENTRY: usize = 1;

pub(crate) struct Spellings {
    kept: spellings::Spellings,
    is_changed: bool,
    pub(crate) list: Grid,
    pub(in crate::ui) keys: Keyboard,
}

impl Spellings {
    pub(crate) fn new(keys: Keyboard) -> Spellings {
        Spellings { kept: spellings::Spellings::default(), is_changed: false, list: Grid::empty(), keys }
    }
}

fn write_list_speech(ui: &Ui, text: &mut String) {
    let _ = match ui.spellings.kept.all().len() {
        0 => text.write_str("No spelling is kept."),
        1 => text.write_str("One spelling is kept."),
        count => write!(text, "{count} spellings are kept."),
    };
}

fn write_keys_speech(_: &Ui, text: &mut String) {
    text.push_str(KEYS_SPEECH);
}

impl Ui {
    /// The spellings the owner keeps.
    pub const fn kept_spellings(&self) -> &spellings::Spellings {
        &self.spellings.kept
    }

    /// Takes the spellings an earlier run kept; true if the screen changed.
    #[must_use]
    pub fn recall_spellings(&mut self, kept: spellings::Spellings) -> bool {
        if !self.spellings.is_changed {
            self.spellings.kept = kept;
        }
        self.note_spellings_change()
    }

    /// The spellings to keep, where they changed since they were last taken, once what an earlier run kept is read.
    pub fn take_changed_spellings(&mut self) -> Option<spellings::Spellings> {
        let is_settled = self.are_settled();
        take_changed(&self.spellings.kept, &mut self.spellings.is_changed, is_settled)
    }

    // Makes a change the conversation asked.
    pub(super) fn change_spellings(&mut self, change: &Change) {
        if self.spellings.kept.apply(change).has_changed() {
            self.spellings.is_changed = true;
            self.note_spellings_change();
        }
    }

    // What shows of the spellings is laid anew as they stand: their list and the menu's line; true where either shows.
    fn note_spellings_change(&mut self) -> bool {
        let does_show = self.screen == Some(Screen::Spellings);
        if does_show {
            self.lay_spelling_list();
        }
        self.redeal_lines(&[Use::Open(Destination::Spellings)]) || does_show
    }

    pub(super) fn write_spellings_word(&self, text: &mut String) {
        let _ = match self.spellings.kept.all().len() {
            0 => text.write_str(NONE_KEPT),
            count => write!(text, "{count} KEPT"),
        };
    }

    fn spelling_count(&self) -> usize {
        FIRST_ENTRY + self.spellings.kept.all().len()
    }

    pub(super) fn open_spellings(&mut self) {
        self.armed = None;
        self.show_lines(List::Spellings, self.spelling_count(), None);
        self.screen = Some(Screen::Spellings);
    }

    // Lays the list anew as the spellings stand, on the line it stood on.
    pub(in crate::ui) fn lay_spelling_list(&mut self) {
        self.armed = None;
        let count = self.spelling_count();
        let selection = self.spellings.list.selection.min(count - 1);
        self.show_lines(List::Spellings, count, Some(selection));
    }

    pub(crate) fn spellings_item(&self, index: usize) -> Option<Item> {
        let Some(at) = index.checked_sub(FIRST_ENTRY) else {
            return Some(Item::lead(NEW, AS_WRITTEN).with_icon(NEW_ICON));
        };
        let word = if self.armed == Some((List::Spellings, index)) { CLICK_TO_REMOVE } else { WRITTEN_SO };
        Some(Item::new(self.spellings.kept.all().get(at)?.clone(), word).with_icon(SPELLING_ICON))
    }

    // A click on the first line raises the keys; one on a spelling arms its line, and the next click on it takes the spelling away.
    pub(super) fn pick_spelling(&mut self, now_ns: u64) {
        let at = self.spellings.list.selection;
        let was_armed = self.armed.take() == Some((List::Spellings, at));
        let Some(place) = at.checked_sub(FIRST_ENTRY) else {
            self.depart(FORWARD);
            let line = self.spellings.keys.line_length();
            self.spellings.keys.begin(1, line);
            self.screen = Some(Screen::Spelling);
            return;
        };
        let Some(spelling) = self.spellings.kept.all().get(place).cloned() else {
            return self.swing_line();
        };
        if !was_armed {
            return self.arm(List::Spellings, at);
        }
        self.spellings.is_changed |= self.spellings.kept.remove(&spelling);
        self.react(Reaction::Shake, now_ns);
        self.note_spellings_change();
    }

    // Done on the keys: the word typed is kept, and the list stands on it; a text that is no spelling shakes.
    pub(super) fn enter_spelling(&mut self, now_ns: u64) {
        if to_spelling(self.spellings.keys.text()).is_none() {
            return self.spellings.keys.refuse();
        }
        let typed = self.spellings.keys.take_text();
        if self.spellings.kept.add(&typed) {
            self.spellings.is_changed = true;
            self.react(Reaction::Nod, now_ns);
        }
        if let Some(at) = self.spellings.kept.place_of(&typed) {
            self.spellings.list.choose(at + FIRST_ENTRY);
        }
        self.depart(BACKWARD);
        self.screen = Some(Screen::Spellings);
        self.note_spellings_change();
    }

    pub(super) fn view_spellings(&self) -> View<'_> {
        let count = self.spellings.kept.all().len();

        let words = BarWords {
            place: self.entry_place(List::Spellings, FIRST_ENTRY, count),
            subject: (count == 0).then_some(NONE_KEPT),
            speech: Some(write_list_speech),
            ..BarWords::default()
        };
        View::Lines { list: List::Spellings, name: SPELLINGS, words }
    }

    pub(super) fn view_spelling(&self) -> View<'_> {
        let words = BarWords { subject: Some(TYPE_A_WORD), speech: Some(write_keys_speech), ..BarWords::default() };
        View::Typed { name: NEW_SPELLING, words, keys: KeyboardId::Spelling, secret: None }
    }
}
