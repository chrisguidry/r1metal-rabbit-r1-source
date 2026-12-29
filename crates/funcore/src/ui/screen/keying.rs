use super::action::Action;
use super::bar::BarWords;
use super::transom::TransomPage;
use super::tree::Content;
use super::{BACKWARD, View, WindowContent};
use crate::domain::camera::Viewfinder;
use crate::domain::cause::Cause;
use crate::domain::chat::tools::Destination;
use crate::domain::gallery::Kind;
use crate::domain::router::{self, Asker, Order};
use crate::domain::scene::{self, CHECKING, KEEPING, KeyStep, SCANNING, Scan, Scene};
use crate::domain::transom::screens::Link;
use crate::domain::uses::Use;
use crate::gfx::Rect;
use crate::net::wireguard::config::Flaw;
use crate::openai::key::{self, CheckResult, Report};
use crate::openai::provider::{Kept, KeyKind, Provider};
use crate::ui::Ui;
use crate::ui::corner::WIFI_ICON;
use crate::ui::grid::Grid;
use crate::ui::item::{Item, Role};
use crate::ui::robot::Reaction;
use crate::ui::screen::Screen;
use crate::ui::view::lines::List;
use crate::ui::view::window::Window;
use crate::ui::words::cause_word;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const SCAN_ICON: &str = icon!("qr_code_scanner");
const DONE_ICON: &str = icon!("check_circle");
pub(super) const KEY_ICON: &str = icon!("key");
const FORGET_ICON: &str = icon!("delete");
pub(super) const ICONS: [&str; 4] = [SCAN_ICON, DONE_ICON, KEY_ICON, FORGET_ICON];
const NAME: &str = "AI KEY";
pub(super) const SET_KEY: &str = "SET API KEY";
const SET_OPENAI_KEY: &str = "SET OPENAI API KEY";
const NONE_YET: &str = "NONE YET";
const KEPT: &str = "KEPT";
const ALL_KEPT: &str = "ALL THREE KEPT";
const KEY_SET: &str = "KEY SET";
const CONFIG_SET: &str = "CONFIG SET";
const NOT_A_KEY: &str = "NOT A KEY";
const NOT_KEPT: &str = "NOT KEPT";
const NONE_KNOWN: &str = "NONE KNOWN";
const SCAN_CODE: &str = "SCAN QR CODE";
// What makes a key's code, on the computer.
const SCAN_COMMAND: &str = "r1 key --qr";
// Whose keys the scan takes.
const COMPANIES: &str = "OPENAI, DEEPINFRA OR BRAVE";
// Where transom's own pages show the code.
const PAIRING_PATH: &str = "DEVICES > PAIR A DEVICE";
// The window's lines while it asks: the scan's, then the one that opens the networks or forgets the config.
const SCAN_LINE: usize = 0;
const OTHER_LINE: usize = 1;

// What a key set is told as: a provider's is the one asked for, and any other names its company.
const fn set_word(kind: KeyKind) -> &'static str {
    match kind {
        KeyKind::OpenAi | KeyKind::DeepInfra => KEY_SET,
        KeyKind::Brave => "BRAVE KEY SET",
    }
}

// The companies whose keys are kept, by their names; none where no key is.
fn kept_names(kept: Kept) -> Option<String> {
    let names: Vec<&str> = KeyKind::ALL.into_iter().filter(|kind| kept.has(*kind)).map(KeyKind::name).collect();
    (!names.is_empty()).then(|| names.join(", "))
}

// Whose key a scanned text holds.
fn scanned_kind(text: &str) -> Option<KeyKind> {
    key::parse_scan(text).map(|(kind, _)| kind)
}

const fn check_word(result: CheckResult) -> &'static str {
    match result {
        CheckResult::Stored => KEY_SET,
        CheckResult::Refused => "KEY REFUSED",
        CheckResult::Offline => cause_word(Cause::NoNetwork),
        CheckResult::Unanswered => cause_word(Cause::NoAnswer),
        CheckResult::NotStored => NOT_KEPT,
    }
}

const fn flaw_word(flaw: Flaw) -> &'static str {
    match flaw {
        Flaw::NotAConfig => "NOT A CONFIG",
        Flaw::NoAddress => "NO IPV4 ADDRESS",
        Flaw::NoResolver => "NO IPV4 DNS",
        Flaw::NotWhole => "NOT ALL TRAFFIC",
        Flaw::TooNarrow => "MTU TOO SMALL",
        Flaw::Clash => "ADDRESS IN USE",
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Step {
    Asking,
    Scanning,
    // With the code's text, which tells whose the key is.
    Checking(String),
    // A config read off a code is with the router's thread, which keeps it.
    Keeping,
    Done,
}

// The window that takes by a scanned code what the device keeps: a key to one of the services, a tunnel's config, or the pairing with a transom server.
pub(crate) struct Keying {
    subject: Scan,
    step: Step,
    pub(crate) window: Window,
    pub(crate) grid: Grid,
    check: u32,
    // What the last try came to.
    told: Option<&'static str>,
    last_scan: Option<Vec<u8>>,
    // What the window asks of the router, until the main loop takes it.
    order: Option<Order>,
}

impl Keying {
    pub(crate) fn new() -> Keying {
        Keying {
            subject: Scan::Key,
            step: Step::Asking,
            window: Window::new(NAME),
            grid: Grid::empty(),
            check: 0,
            told: None,
            last_scan: None,
            order: None,
        }
    }

    pub(crate) const fn is_listed(&self) -> bool {
        matches!(self.step, Step::Asking | Step::Done)
    }

    pub(super) const fn scene(&self) -> Scene {
        let step = match self.step {
            Step::Asking => KeyStep::Asking,
            Step::Scanning => KeyStep::Scanning,
            Step::Checking(_) => KeyStep::Checking,
            Step::Keeping => KeyStep::Keeping,
            Step::Done => KeyStep::Done,
        };
        match self.subject {
            Scan::Key => Scene::Key(step),
            Scan::Tunnel => Scene::Tunnel(step),
            Scan::Pairing => Scene::Pairing(step),
        }
    }
}

fn write_speech(ui: &Ui, text: &mut String) {
    text.push_str(match (ui.keying.subject, &ui.keying.step) {
        (Scan::Key, Step::Asking) if ui.is_keyed() == Some(true) && ui.is_openai_alone() => "My OpenAI key works.",
        (Scan::Key, Step::Asking) if ui.is_keyed() == Some(true) => "My AI key works.",
        (Scan::Key, Step::Asking) => "I need an AI key.",
        (Scan::Tunnel, Step::Asking) if ui.has_tunnel == Some(true) => "I keep a tunnel's config.",
        (Scan::Tunnel, Step::Asking) => "I keep no tunnel's config.",
        (Scan::Pairing, Step::Asking) => "Pair me with your transom.",
        (_, Step::Scanning) => "Show me the code.",
        (_, Step::Checking(text)) => match scanned_kind(text) {
            Some(KeyKind::DeepInfra) => "I ask DeepInfra.",
            Some(KeyKind::Brave) => "I ask Brave.",
            Some(KeyKind::OpenAi) | None => "I ask OpenAI.",
        },
        (Scan::Pairing, Step::Keeping) => "I ask the server.",
        (_, Step::Keeping) => "I keep it.",
        (Scan::Key, Step::Done) => "The key works.",
        (Scan::Tunnel, Step::Done) => "The config is kept.",
        (Scan::Pairing, Step::Done) => "We are paired.",
    });
}

impl Ui {
    /// The keys stored; none while that is unknown.
    pub const fn kept_keys(&self) -> Option<Kept> {
        self.kept_keys
    }

    /// True once, as soon as more is to be known of the services than OpenAI's key: DeepInfra does the work, or the lines show that tell of the others.
    pub fn take_services_look(&mut self) -> bool {
        let is_wanted = !self.has_looked
            && self.are_settled()
            && (self.is_on_deepinfra()
                || self.tree.level().nodes.iter().any(|node| matches!(node.content, Content::Keys)));
        self.has_looked |= is_wanted;
        is_wanted
    }

    // True while OpenAI is the only service the owner is known to have: they read the words of a device that knows no other.
    fn is_openai_alone(&self) -> bool {
        !self.is_on_deepinfra() && !self.kept_keys.is_some_and(Kept::has_others)
    }

    fn is_keyed(&self) -> Option<bool> {
        self.kept_keys.map(Kept::has_ai)
    }

    /// Takes the key keeper's report; true if the screen changed.
    #[must_use]
    pub fn take_key_report(&mut self, report: &Report, now_ns: u64) -> bool {
        let is_keyed = report.kept.is_some_and(|kept| self.set_keyed(kept, report.is_look()));
        let is_refused = report.refused.is_some_and(KeyKind::is_ai) && self.note_key_refused(now_ns);
        let is_checked = report.check.is_some_and(|(check, result)| self.note_key_checked(check, result, now_ns));
        is_keyed || is_refused || is_checked
    }

    // True while the window shows for that subject and is not on its way down.
    fn does_window_ask(&self, subject: Scan) -> bool {
        self.screen == Some(Screen::Key) && self.keying.subject == subject && !self.keying.window.is_closing
    }

    // The first and only provider's key, scanned or handed over, has its provider do the work; beside another's the owner chooses, in the settings. True where one was selected.
    fn select_first_provider(&mut self, before: Option<Kept>, kept: Kept) -> bool {
        let mut keyed = Provider::ALL.into_iter().filter(|provider| kept.has(provider.key()));
        let (Some(provider), None) = (keyed.next(), keyed.next()) else {
            return false;
        };
        // The keys kept at the start are no news, and one that stays where another went is not the first.
        if before.is_none_or(Kept::has_ai) {
            return false;
        }
        self.settings.terms.provider = provider;
        self.reveal();
        true
    }

    fn set_keyed(&mut self, kept: Kept, is_look: bool) -> bool {
        let before = self.kept_keys.replace(kept);
        let is_selected = self.select_first_provider(before, kept);
        let has_changed = before != Some(kept);
        if !kept.has_ai() {
            return self.keep_asking();
        }
        // The others were kept all along: no key was set.
        if is_look && before.is_some_and(Kept::is_partial) && self.does_window_ask(Scan::Key) {
            self.lay_key();
            return true;
        }
        if self.does_window_ask(Scan::Key) && !matches!(self.keying.step, Step::Done | Step::Checking(_)) {
            // One of several keys that went is no key set.
            if before.is_none_or(|before| KeyKind::ALL.into_iter().all(|kind| kept.has(kind) || !before.has(kind))) {
                self.finish_key();
            } else if self.keying.step == Step::Asking {
                self.lay_key();
            }
            return true;
        }
        if has_changed && self.screen == Some(Screen::Cost) && !self.cost.is_counting {
            self.deal_cost();
            return true;
        }
        if has_changed {
            self.deal_menu();
        }
        is_selected || has_changed && self.does_line_show(Content::tells_keys)
    }

    fn note_key_refused(&mut self, now_ns: u64) -> bool {
        if !self.does_window_ask(Scan::Key) || self.keying.step != Step::Asking {
            return false;
        }
        self.keying.told = Some(check_word(CheckResult::Refused));
        self.react(Reaction::Slump, now_ns);
        true
    }

    pub(crate) fn keep_asking(&mut self) -> bool {
        if self.may_key_be_left() || self.is_awaited || self.keying.window.is_open || self.safe.window.is_open {
            return false;
        }
        self.lower_ring();
        (self.passage, self.rolls.stamps.armed) = (None, None);
        self.close_screen();
        self.tree_home(None);
        self.open_key(None);
        true
    }

    fn may_key_be_left(&self) -> bool {
        self.is_keyed() != Some(false)
    }

    // True while the key's window is open and may not be left; the tunnel's may always.
    pub(super) fn is_key_held(&self) -> bool {
        self.keying.window.is_open && self.keying.subject == Scan::Key && !self.may_key_be_left()
    }

    fn open_keying(&mut self, subject: Scan, name: &'static str, beneath: Option<Screen>) {
        (self.keying.subject, self.keying.window.name) = (subject, name);
        self.keying.window.rise_over(beneath, self.ruler.height);
        (self.screen, self.keying.last_scan, self.keying.told) = (Some(Screen::Key), None, None);
        self.ask_key();
    }

    pub(super) fn open_key(&mut self, beneath: Option<Screen>) {
        self.open_keying(Scan::Key, NAME, beneath);
    }

    pub(super) fn open_tunnel(&mut self) {
        self.open_keying(Scan::Tunnel, scene::TUNNEL, None);
    }

    pub(super) fn open_pairing(&mut self) {
        self.open_keying(Scan::Pairing, scene::TRANSOM, None);
        match self.transom_link() {
            Link::Pairing => self.keying.step = Step::Keeping,
            Link::Failed(cause) => self.keying.told = Some(cause_word(*cause)),
            _ => {}
        }
    }

    // True while the window that pairs with a transom server is open.
    pub(super) fn is_pairing_shown(&self) -> bool {
        self.keying.window.is_open && self.keying.subject == Scan::Pairing
    }

    // Follows a pairing: it stands and the inbox lies under the window, or it came to nothing and the window asks again. True if the screen changed.
    pub(super) fn follow_pairing(&mut self, was_paired: bool, now_ns: u64) -> bool {
        if !self.does_window_ask(Scan::Pairing) {
            return false;
        }
        match self.transom_link() {
            Link::Paired(_) => {
                self.keying.window.beneath = Some(Screen::Transom(TransomPage::Inbox));
                self.lay_paired_inbox();
                self.finish_key();
                self.react(Reaction::Cheer, now_ns);
            }
            Link::Failed(cause) => {
                (self.keying.told, self.keying.last_scan) = (Some(cause_word(*cause)), None);
                self.ask_key();
                self.react(Reaction::Slump, now_ns);
            }
            Link::Unpaired(_) | Link::Unreadable if was_paired => {
                self.keying.window.beneath = None;
                self.ask_key();
            }
            Link::Unpaired(_) | Link::Unreadable if self.keying.step == Step::Asking => self.lay_key(),
            Link::Pairing if self.keying.step == Step::Asking => self.keying.step = Step::Keeping,
            Link::Unpaired(_) | Link::Unreadable | Link::Pairing | Link::Reading => return false,
        }
        true
    }

    fn ask_key(&mut self) {
        self.keying.step = Step::Asking;
        self.lay_key();
    }

    fn finish_key(&mut self) {
        (self.keying.step, self.keying.told, self.keying.last_scan) = (Step::Done, None, None);
        self.lay_key();
    }

    fn lay_key(&mut self) {
        let count = (0..).map_while(|index| self.key_item(index)).count();
        self.lay_window(List::Key, count);
    }

    pub(crate) fn key_item(&self, index: usize) -> Option<Item> {
        match (self.keying.subject, &self.keying.step, index) {
            (Scan::Key, Step::Done, 0) if self.is_openai_alone() => {
                Some(Item::new("DONE", "THE KEY WORKS").with_icon(DONE_ICON))
            }
            (Scan::Key, Step::Done, 0) => {
                Some(Item::new("DONE", self.kept_word().unwrap_or_default()).with_icon(DONE_ICON))
            }
            (Scan::Tunnel, Step::Done, 0) => Some(Item::new("DONE", "THE CONFIG IS KEPT").with_icon(DONE_ICON)),
            (Scan::Pairing, Step::Done, index) => self.paired_item(index),
            (_, Step::Done, _) => None,
            // Where the server shows the code.
            (Scan::Pairing, _, SCAN_LINE) => {
                Some(Item { role: Role::Named, ..Item::lead(SCAN_CODE, PAIRING_PATH) }.with_icon(SCAN_ICON))
            }
            (Scan::Pairing, _, OTHER_LINE) => self.farewell_item(),
            (Scan::Key, _, SCAN_LINE) if self.is_openai_alone() => {
                Some(Item::lead(SCAN_CODE, format!("MADE BY {SCAN_COMMAND}")).with_icon(SCAN_ICON))
            }
            // The names need a line of their own in the narrowest theme.
            (Scan::Key, _, SCAN_LINE) => {
                Some(Item { role: Role::Named, ..Item::lead(SCAN_CODE, COMPANIES) }.with_icon(SCAN_ICON))
            }
            (Scan::Key, _, OTHER_LINE) => {
                let known = self.networks.first_known();
                Some(Item::lead("WIFI", if known.is_empty() { NONE_KNOWN } else { known }).with_icon(WIFI_ICON))
            }
            (Scan::Tunnel, _, SCAN_LINE) => Some(Item::lead(SCAN_CODE, "OF A WIREGUARD CONFIG").with_icon(SCAN_ICON)),
            (Scan::Tunnel, _, OTHER_LINE) if self.has_tunnel == Some(true) => {
                Some(Item::lead(scene::FORGET, "THE CONFIG THAT IS KEPT").with_icon(FORGET_ICON))
            }
            _ => None,
        }
    }

    // The keys kept, as the window's own lines tell them.
    fn kept_word(&self) -> Option<String> {
        self.kept_keys.and_then(kept_names)
    }

    // What the lines that open the window tell: whose keys are kept.
    pub(super) fn keys_word(&self) -> String {
        if self.kept_keys.is_some_and(|kept| KeyKind::ALL.into_iter().all(|kind| kept.has(kind))) {
            return ALL_KEPT.into();
        }
        self.kept_word().map_or_else(|| NONE_YET.into(), |names| format!("{KEPT}: {names}"))
    }

    pub(super) fn set_key_item(&self) -> Item {
        if self.is_openai_alone() {
            let word = if self.is_keyed() == Some(true) { KEPT } else { NONE_YET };
            return Item::lead(SET_OPENAI_KEY, word).with_icon(KEY_ICON);
        }
        Item::lead(SET_KEY, self.keys_word()).with_icon(KEY_ICON)
    }

    // What the tunnel's line tells: whether a config is kept.
    pub(super) fn tunnel_word(&self) -> &'static str {
        if self.has_tunnel == Some(true) { KEPT } else { NONE_YET }
    }

    // Takes whether a config of a tunnel is kept; true where that is news.
    pub(super) fn set_tunnel_kept(&mut self, has_config: bool) -> bool {
        let has_changed = self.has_tunnel.replace(has_config) != Some(has_config);
        if has_changed && self.does_window_ask(Scan::Tunnel) && self.keying.step == Step::Asking {
            self.lay_key();
        }
        has_changed
    }

    // Takes what keeping the config the window read came to; true if the screen changed.
    pub(super) fn note_config_kept(&mut self, asker: Asker, result: &Result<(), String>, now_ns: u64) -> bool {
        if asker != Asker::Window || !self.does_window_ask(Scan::Tunnel) || self.keying.step != Step::Keeping {
            return false;
        }
        if result.is_ok() {
            self.finish_key();
            self.react(Reaction::Nod, now_ns);
        } else {
            (self.keying.told, self.keying.last_scan) = (Some(NOT_KEPT), None);
            self.ask_key();
            self.react(Reaction::Slump, now_ns);
        }
        true
    }

    /// What the tunnel's window asks of the router since this was last asked: a config to keep, or the kept one forgotten.
    pub fn take_router_order(&mut self) -> Option<Order> {
        self.keying.order.take()
    }

    fn close_key(&mut self) {
        self.keying.window.is_closing = true;
        self.keying.grid.press(false);
    }

    pub(crate) fn key_gone(&mut self) {
        self.keying.window.is_closing = false;
        match self.screen {
            Some(Screen::Cost) => self.deal_cost(),
            Some(Screen::Transom(_)) => self.lay_paired_inbox(),
            None => self.deal_menu(),
            _ => {}
        }
        // A key that went while the tunnel's window showed is asked for now.
        self.keep_asking();
    }

    pub(super) fn click_key(&mut self, now_ns: u64) -> Option<Action> {
        if self.keying.window.is_closing {
            return None;
        }
        self.keying.told = None;
        match (&self.keying.step, self.keying.subject) {
            (Step::Asking, _) if self.keying.grid.selection == SCAN_LINE => self.scan_key(),
            (Step::Asking, Scan::Key) => return self.run_action(Use::Open(Destination::Wifi), now_ns),
            (Step::Asking, Scan::Tunnel) => self.keying.order = Some(Order::Forget),
            (Step::Asking, Scan::Pairing) => self.swing_line(),
            (Step::Scanning, _) => self.ask_key(),
            (Step::Checking(_) | Step::Keeping, _) => {}
            (Step::Done, _) => self.close_key(),
        }
        None
    }

    pub(super) fn wheel_key(&mut self, detents: i32) {
        if self.keying.window.is_closing {
            return;
        }
        match self.keying.step {
            Step::Asking | Step::Done => {
                self.keying.told = None;
                self.wheel_lines(List::Key, detents);
            }
            Step::Scanning => self.turn_camera(detents),
            Step::Checking(_) | Step::Keeping => {}
        }
    }

    pub(super) fn key_back(&mut self) {
        if self.keying.window.is_closing {
            return;
        }
        match self.keying.step {
            Step::Scanning => {
                self.keying.told = None;
                self.ask_key();
            }
            Step::Checking(_) | Step::Keeping => {}
            Step::Asking if self.is_key_held() => {}
            Step::Asking | Step::Done => self.close_key(),
        }
    }

    pub(super) fn key_home(&mut self) -> bool {
        if !self.is_key_held() {
            if self.keying.window.is_open {
                (self.keying.window.is_open, self.keying.window.is_closing) = (false, false);
            }
            return false;
        }
        if self.screen != Some(Screen::Key) {
            self.depart(BACKWARD);
            self.screen = Some(Screen::Key);
            self.deal_lines(List::Key, |_| true);
        }
        true
    }

    pub(super) fn return_to_key(&mut self) -> bool {
        if !self.keying.window.is_open || self.screen != Some(Screen::Networks) {
            return false;
        }
        self.screen = Some(Screen::Key);
        self.deal_lines(List::Key, |_| true);
        true
    }

    fn take_key_scan(&mut self, code: &[u8], now_ns: u64) {
        match core::str::from_utf8(code).ok().filter(|text| scanned_kind(text).is_some()) {
            Some(text) => {
                self.keying.check = self.keying.check.wrapping_add(1);
                (self.keying.step, self.keying.told) = (Step::Checking(text.trim().into()), None);
            }
            None => {
                self.keying.told = Some(NOT_A_KEY);
                self.react(Reaction::Shake, now_ns);
            }
        }
    }

    fn take_tunnel_scan(&mut self, code: &[u8], now_ns: u64) {
        let read = core::str::from_utf8(code).map_err(|_| Flaw::NotAConfig).and_then(router::read_config);
        match read {
            Ok(config) => {
                self.keying.order = Some(Order::Keep(config, Asker::Window));
                (self.keying.step, self.keying.told) = (Step::Keeping, None);
            }
            Err(flaw) => {
                self.keying.told = Some(flaw_word(flaw));
                self.react(Reaction::Shake, now_ns);
            }
        }
    }

    /// Takes a scanned code's bytes; what the window that scans took it for, where the screen changed.
    #[must_use]
    pub fn take_scan(&mut self, code: &[u8], now_ns: u64) -> Option<Scan> {
        if !self.is_key_scanning() || self.keying.last_scan.as_deref() == Some(code) {
            return None;
        }
        self.keying.last_scan = Some(code.into());
        match self.keying.subject {
            Scan::Key => self.take_key_scan(code, now_ns),
            Scan::Tunnel => self.take_tunnel_scan(code, now_ns),
            Scan::Pairing => match self.pair_by(code, now_ns) {
                Ok(()) => (self.keying.step, self.keying.told) = (Step::Keeping, None),
                Err(told) => self.keying.told = Some(told),
            },
        }
        Some(self.keying.subject)
    }

    /// The number of the window's pending check, with the scanned code's text.
    pub fn key_check(&self) -> Option<(u32, &str)> {
        match (&self.keying.step, self.screen) {
            (Step::Checking(key), Some(Screen::Key)) => Some((self.keying.check, key.as_str())),
            _ => None,
        }
    }

    fn note_key_checked(&mut self, check: u32, result: CheckResult, now_ns: u64) -> bool {
        let Some((_, text)) = self.key_check().filter(|(pending, _)| *pending == check) else {
            return false;
        };
        let kind = scanned_kind(text);
        if result == CheckResult::Stored {
            self.finish_key();
            // Another company's key alone does not let the window go.
            if self.is_key_held() {
                (self.keying.told, self.keying.step) = (kind.map(set_word), Step::Asking);
                self.lay_key();
            }
            self.react(Reaction::Nod, now_ns);
            return true;
        }
        self.keying.told = Some(check_word(result));
        if result == CheckResult::Refused {
            self.scan_key();
        } else {
            self.keying.last_scan = None;
            self.ask_key();
        }
        self.react(Reaction::Slump, now_ns);
        true
    }

    fn scan_key(&mut self) {
        self.keying.step = Step::Scanning;
        self.finder.picture.clear();
        self.finder.id = self.ids.next();
    }

    fn is_key_scanning(&self) -> bool {
        self.screen == Some(Screen::Key) && self.keying.step == Step::Scanning && !self.keying.window.is_closing
    }

    // True while the window shows the scan's picture, as it scans and has what it read checked or kept.
    pub(super) fn does_scan_show(&self) -> bool {
        self.screen == Some(Screen::Key) && !self.keying.is_listed()
    }

    pub(super) fn key_camera(&self) -> Option<Viewfinder> {
        let side = self.scan_side();
        let viewfinder = Viewfinder {
            kind: Kind::Photo,
            facing: self.finder.facing,
            is_scanning: true,
            is_calling: false,
            size: (side, side),
        };
        self.is_key_scanning().then_some(viewfinder)
    }

    pub(crate) fn scan_square(&self) -> Rect {
        let room = self.ruler.under_bar();
        let side = room.w.min(room.h).max(0);
        room.centre(side, side)
    }

    fn scan_side(&self) -> usize {
        self.scan_square().w.max(0) as usize
    }

    pub(super) fn view_key(&self) -> View<'_> {
        let is_kept = match self.keying.subject {
            Scan::Key => self.is_keyed() == Some(true),
            Scan::Tunnel => self.has_tunnel == Some(true),
            Scan::Pairing => false,
        };
        let silent_status = match (&self.keying.step, self.keying.subject) {
            (Step::Asking, _) if is_kept => KEPT,
            (Step::Asking, Scan::Pairing) => "NOT PAIRED",
            (Step::Asking, _) => NONE_YET,
            (Step::Scanning, _) => SCANNING,
            (Step::Checking(_), _) => CHECKING,
            (Step::Keeping, Scan::Pairing) => "PAIRING",
            (Step::Keeping, _) => KEEPING,
            (Step::Done, Scan::Key) => KEY_SET,
            (Step::Done, Scan::Tunnel) => CONFIG_SET,
            (Step::Done, Scan::Pairing) => "PAIRED",
        };
        let words = BarWords {
            status: self.keying.told,
            silent_status: Some(silent_status),
            speech: Some(write_speech),
            ..BarWords::default()
        };
        let content = if self.keying.is_listed() { WindowContent::Lines(List::Key) } else { WindowContent::Scan };
        View::Window { words, content }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::pixel::PixelFormat;
    use crate::domain::settings::Settings;

    // Keys as the companies' look, made up.
    const OPENAI: &[u8] = b"sk-proj-Fake0Key_-9";
    const DEEPINFRA: &[u8] = b"deepinfra:Fake0Key1Fake2Key3Fake4Key5";
    const BRAVE: &[u8] = b" brave:Fake0Key1Fake2Key3Fake4Key5\n";

    fn keys(kinds: &[KeyKind]) -> Kept {
        kinds.iter().fold(Kept::default(), |kept, kind| kept.with(*kind, true))
    }

    // An R1 that starts with the keys of those kinds.
    fn started(kinds: &[KeyKind]) -> Ui {
        let mut ui = Ui::new(480, 564, PixelFormat::XRGB8888, Vec::new());
        let _ = ui.take_key_report(&Report::with_start(Some(keys(kinds)), false), 0);
        ui
    }

    // Shows the open window a code, and has its check come to `result` with the keys of `kinds` kept then.
    fn scan(ui: &mut Ui, code: &[u8], result: CheckResult, kinds: &[KeyKind]) {
        if ui.keying.step == Step::Asking {
            assert_eq!(ui.click_key(0), None);
        }
        assert_eq!(ui.take_scan(code, 0), Some(Scan::Key));
        let (check, _) = ui.key_check().expect("a key to check");
        assert!(ui.take_key_report(&Report::from_check(check, result, Some(keys(kinds))), 0));
    }

    fn word(ui: &Ui, line: usize) -> String {
        ui.key_item(line).expect("a line").word
    }

    #[test]
    fn deepinfra_key_opens_the_window() {
        let mut ui = started(&[]);
        assert!(ui.is_key_held(), "without a key there is nothing else to do");
        assert_eq!(word(&ui, SCAN_LINE), "MADE BY r1 key --qr", "upstream's word, whoever's key comes");
        assert_eq!(ui.keying.window.name, "AI KEY", "though its name tells that it need not be OpenAI's");
        scan(&mut ui, DEEPINFRA, CheckResult::Stored, &[KeyKind::DeepInfra]);
        assert!(!ui.is_key_held() && ui.keying.step == Step::Done);
        assert_eq!(word(&ui, 0), "DEEPINFRA");
        assert_eq!(ui.click_key(0), None);
        assert!(ui.keying.window.is_closing, "and the owner goes on, with no other key");
    }

    #[test]
    fn check_told_whose_key_it_is() {
        for (code, text) in [
            (OPENAI, "sk-proj-Fake0Key_-9"),
            (BRAVE, "brave:Fake0Key1Fake2Key3Fake4Key5"),
            (b" sk-di-Fake0Key1Fake2Key3\n", "sk-di-Fake0Key1Fake2Key3"),
        ] {
            let mut ui = started(&[]);
            assert_eq!(ui.click_key(0), None);
            let _ = ui.take_scan(code, 0);
            assert_eq!(ui.key_check().map(|(_, text)| text), Some(text));
        }
    }

    #[test]
    fn brave_key_does_not() {
        let mut ui = started(&[]);
        scan(&mut ui, BRAVE, CheckResult::Stored, &[KeyKind::Brave]);
        assert!(ui.is_key_held() && ui.keying.step == Step::Asking);
        assert_eq!(ui.keying.told, Some("BRAVE KEY SET"));
        scan(&mut ui, DEEPINFRA, CheckResult::Stored, &[KeyKind::Brave, KeyKind::DeepInfra]);
        assert!(!ui.is_key_held() && ui.keying.step == Step::Done);
        assert_eq!(word(&ui, 0), "DEEPINFRA, BRAVE");
    }

    #[test]
    fn refused_key_leaves_the_window_open() {
        let mut ui = started(&[]);
        scan(&mut ui, DEEPINFRA, CheckResult::Refused, &[]);
        assert!(ui.is_key_held() && ui.keying.step == Step::Scanning, "the next code is read at once");
        assert_eq!(ui.keying.told, Some("KEY REFUSED"));
        assert_eq!(ui.settings.terms.provider, Provider::OpenAi, "and nothing was selected");
        assert_eq!(ui.take_scan(b"deepinfra:short", 0), Some(Scan::Key));
        assert_eq!(ui.keying.told, Some(NOT_A_KEY));
        scan(&mut ui, DEEPINFRA, CheckResult::Stored, &[KeyKind::DeepInfra]);
        assert!(ui.keying.step == Step::Done);
    }

    #[test]
    fn unanswered_check_may_be_tried_again() {
        let mut ui = started(&[]);
        for _ in 0..2 {
            scan(&mut ui, DEEPINFRA, CheckResult::Offline, &[]);
            assert!(ui.is_key_held() && ui.keying.step == Step::Asking);
        }
    }

    #[test]
    fn first_key_selects_its_service() {
        let mut ui = started(&[]);
        scan(&mut ui, DEEPINFRA, CheckResult::Stored, &[KeyKind::DeepInfra]);
        assert_eq!(ui.settings.terms.provider, Provider::DeepInfra);
        let _ = ui.recall(Settings::default());
        assert_eq!(ui.settings.terms.provider, Provider::DeepInfra, "though the settings kept are read after it");
        let kept = ui.take_changed_settings(false).expect("the choice is kept");
        assert_eq!(kept.terms.provider, Provider::DeepInfra);
        let mut ui = started(&[KeyKind::OpenAi]);
        ui.open_key(Some(Screen::Cost));
        scan(&mut ui, DEEPINFRA, CheckResult::Stored, &[KeyKind::OpenAi, KeyKind::DeepInfra]);
        assert_eq!(ui.settings.terms.provider, Provider::OpenAi, "with two the owner chooses");
        let mut ui = started(&[KeyKind::DeepInfra]);
        ui.settings.terms.provider = Provider::DeepInfra;
        ui.open_key(Some(Screen::Cost));
        scan(&mut ui, BRAVE, CheckResult::Stored, &[KeyKind::DeepInfra, KeyKind::Brave]);
        assert_eq!(ui.settings.terms.provider, Provider::DeepInfra, "a search's key is no provider's");
        assert!(ui.keying.step == Step::Done);
        let _ = ui.take_key_report(&Report::from_recheck(KeyKind::DeepInfra, true, keys(&KeyKind::ALL)), 0);
        assert_eq!(ui.settings.terms.provider, Provider::DeepInfra, "nor does a refusal turn to another company");
    }

    // Has the console hand over a key, with the keys of `kinds` kept then.
    fn hand_over(ui: &mut Ui, result: Result<(), String>, kinds: &[KeyKind]) {
        let _ = ui.take_key_report(&Report::from_handover(result, Some(keys(kinds))), 0);
    }

    #[test]
    fn first_key_of_the_cable_selects_its_service() {
        let mut ui = started(&[]);
        hand_over(&mut ui, Err("full".into()), &[]);
        hand_over(&mut ui, Ok(()), &[KeyKind::Brave]);
        assert_eq!(ui.settings.terms.provider, Provider::OpenAi, "neither one not kept nor a search's selects");
        hand_over(&mut ui, Ok(()), &[KeyKind::Brave, KeyKind::DeepInfra]);
        assert_eq!(ui.settings.terms.provider, Provider::DeepInfra);
        assert!(ui.keying.step == Step::Done && !ui.is_key_held());
        hand_over(&mut ui, Ok(()), &KeyKind::ALL);
        assert_eq!(ui.settings.terms.provider, Provider::DeepInfra, "a second leaves the choice to the owner");
    }

    #[test]
    fn choice_stays_with_a_key_kept_before() {
        for kinds in [&[KeyKind::DeepInfra][..], &[KeyKind::OpenAi, KeyKind::DeepInfra]] {
            let mut ui = started(kinds);
            assert_eq!(ui.settings.terms.provider, Provider::OpenAi, "nor do the keys kept at the start select");
            hand_over(&mut ui, Ok(()), kinds);
            assert_eq!(ui.settings.terms.provider, Provider::OpenAi, "the same key again");
            let _ = ui.take_key_report(&Report::from_recheck(KeyKind::OpenAi, true, keys(kinds)), 0);
            assert_eq!(ui.settings.terms.provider, Provider::OpenAi, "the one a refusal leaves");
        }
    }

    #[test]
    fn refused_key_of_two_is_no_key_set() {
        let mut ui = started(&[KeyKind::OpenAi, KeyKind::DeepInfra]);
        ui.open_key(Some(Screen::Cost));
        let kept = keys(&[KeyKind::OpenAi, KeyKind::DeepInfra]);
        assert!(ui.take_key_report(&Report::from_recheck(KeyKind::DeepInfra, true, kept), 0));
        assert!(ui.keying.step == Step::Asking);
        assert_eq!((ui.keying.told, ui.set_key_item().word), (Some("KEY REFUSED"), KEPT.into()));
    }

    #[test]
    fn key_line_names_the_keys() {
        let words = |kinds: &[KeyKind]| {
            let item = started(kinds).set_key_item();
            (item.name, item.word)
        };
        assert_eq!(words(&[]), (SET_OPENAI_KEY.into(), NONE_YET.into()));
        assert_eq!(words(&[KeyKind::OpenAi]), (SET_OPENAI_KEY.into(), KEPT.into()), "upstream's line");
        assert_eq!(started(&KeyKind::ALL).set_key_item().word, "ALL THREE KEPT");
        let two = started(&[KeyKind::DeepInfra, KeyKind::Brave]);
        assert_eq!(two.set_key_item().word, "KEPT: DEEPINFRA, BRAVE");
    }

    #[test]
    fn openai_key_alone_told_in_upstreams_words() {
        let mut ui = started(&[KeyKind::OpenAi]);
        ui.open_key(Some(Screen::Cost));
        let mut speech = String::new();
        write_speech(&ui, &mut speech);
        assert_eq!((word(&ui, SCAN_LINE), speech), ("MADE BY r1 key --qr".into(), "My OpenAI key works.".into()));
        scan(&mut ui, OPENAI, CheckResult::Stored, &[KeyKind::OpenAi]);
        assert_eq!(word(&ui, 0), "THE KEY WORKS");
        let mut ui = started(&[KeyKind::OpenAi, KeyKind::Brave]);
        ui.open_key(Some(Screen::Cost));
        assert_eq!(word(&ui, SCAN_LINE), COMPANIES);
        let mut speech = String::new();
        write_speech(&ui, &mut speech);
        assert_eq!(speech, "My AI key works.");
    }

    // An R1 that starts with OpenAI's key, the others not looked for.
    fn started_quickly() -> Ui {
        let mut ui = Ui::new(480, 564, PixelFormat::XRGB8888, Vec::new());
        let _ = ui.recall(Settings::default());
        let _ = ui.take_key_report(&Report::with_start(Some(Kept::OPENAI), false), 0);
        ui
    }

    #[test]
    fn other_keys_looked_for_once_they_matter() {
        let mut ui = started_quickly();
        assert!(!ui.may_lose_models(), "nor is the account asked for models gone at every pass");
        assert!(!ui.take_services_look(), "never for an owner who opens nothing of the AI settings");
        ui.open_key(Some(Screen::Cost));
        assert!(!ui.take_services_look(), "nor for the key's window");
        ui.settings.terms.provider = Provider::DeepInfra;
        assert_eq!([ui.take_services_look(), ui.take_services_look()], [true, false], "once, as DeepInfra is chosen");
        let mut ui = started_quickly();
        let _ = ui.reach(&|content| matches!(content, Content::Keys), false, 0);
        assert_eq!([ui.take_services_look(), ui.take_services_look()], [true, false], "or as its lines show");
    }

    #[test]
    fn look_sets_no_key() {
        let mut ui = started_quickly();
        ui.open_key(Some(Screen::Cost));
        let all = keys(&KeyKind::ALL);
        assert!(ui.take_key_report(&Report::from_look(Some(all)), 0));
        assert!(ui.keying.step == Step::Asking && ui.kept_keys() == Some(all));
        assert_eq!(ui.settings.terms.provider, Provider::OpenAi, "nor does it select");
    }
}
