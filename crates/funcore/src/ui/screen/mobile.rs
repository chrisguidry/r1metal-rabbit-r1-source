use super::bar::BarWords;
use super::tree::{Content, Shape, holds, icon_of, shows_signal};
use super::typing::KeyboardId;
use super::{BACKWARD, Screen, View};
use crate::cell::modem::{Report, Status};
use crate::cell::network::{Failure, MAX_BARS, Network, Standing};
use crate::cell::sim::{Apn, MAX_APN_LENGTH};
use crate::domain::scene::APN;
use crate::domain::settings::Setting;
use crate::ui::Ui;
use crate::ui::corner::{CELL_ICON, NO_SIGNAL_ICON, SIGNAL_ICONS, WIFI_ICON};
use crate::ui::keys::Keyboard;
use crate::ui::robot::Reaction;
use crate::ui::words::CONNECTING;
use crate::wifi::radio::Way;
use alloc::string::String;
use core::fmt::Write;

// The icons the network's lines show in place of their own.
pub(super) const ICONS: [&str; 6] =
    [SIGNAL_ICONS[0], SIGNAL_ICONS[1], SIGNAL_ICONS[2], SIGNAL_ICONS[3], SIGNAL_ICONS[4], NO_SIGNAL_ICON];
const SEARCHING: &str = "SEARCHING";
const AUTOMATIC: &str = "AUTOMATIC";
const EMPTY_FOR_AUTOMATIC: &str = "EMPTY FOR AUTOMATIC";
const SPEECH: &str = "The APN? Or leave it empty.";

pub(crate) struct Mobile {
    pub(in crate::ui) keys: Keyboard,
    network: Network,
    // The last try failed, and no stay over WiFi came after it.
    pub(in crate::ui) is_failure_marked: bool,
    // The APN kept, and what was typed in its place until the main loop takes it.
    apn: Option<Apn>,
    typed: Option<Option<Apn>>,
    is_tried: bool,
}

impl Mobile {
    pub(crate) fn new(keys: Keyboard) -> Mobile {
        Mobile { keys, network: Network::default(), is_failure_marked: false, apn: None, typed: None, is_tried: false }
    }

    // The icon of the network's lines: the signal's bars while there is one, crossed out where the last try failed, else the mark of mobile data.
    pub(in crate::ui) fn icon(&self) -> &'static str {
        match (self.network.standing, self.network.signal) {
            (Standing::Failed(_), _) => NO_SIGNAL_ICON,
            (_, Some(signal)) => SIGNAL_ICONS[usize::from(signal.bars).min(SIGNAL_ICONS.len() - 1)],
            (_, None) => CELL_ICON,
        }
    }
}

const fn standing_word(standing: Standing) -> &'static str {
    match standing {
        Standing::Off | Standing::Registered => "NOT CONNECTED",
        Standing::Searching => SEARCHING,
        Standing::Connecting => CONNECTING,
        Standing::Connected => "CONNECTED",
        Standing::Failed(Failure::NotFound) => "NO NETWORK FOUND",
        Standing::Failed(Failure::Refused) => "REFUSED BY NETWORK",
        Standing::Failed(Failure::NoConnection) => "NO DATA CONNECTION",
    }
}

// The network in one line, as far as it is known: how the device stands with it, how strong it is, and last, as long as it may be, what it is called.
fn write_network(network: &Network, text: &mut String) -> core::fmt::Result {
    text.write_str(standing_word(network.standing))?;
    if let Some(signal) = network.signal {
        write!(text, ", {}/{MAX_BARS}, {} DBM", signal.bars, signal.dbm)?;
    }
    if let Some(name) = &network.name {
        write!(text, ", {name}")?;
    }
    Ok(())
}

fn write_speech(_: &Ui, text: &mut String) {
    text.push_str(SPEECH);
}

impl Ui {
    /// Takes the modem's report; true if the screen changed.
    #[must_use]
    pub fn take_modem_report(&mut self, report: Report) -> bool {
        if report == Report::default() {
            return false;
        }
        let (icon, mark) = (self.mobile.icon(), self.link_icon());
        let is_fact = report.status.is_some_and(|status| self.set_modem(status));
        if let Some(network) = report.network {
            if network.standing != self.mobile.network.standing {
                self.mobile.is_failure_marked = matches!(network.standing, Standing::Failed(_));
            }
            self.mobile.network = network;
        }
        if let Some(apn) = report.apn {
            self.mobile.apn = apn;
        }
        let is_flown = self.mobile.icon() != icon && self.set_stage_icons();
        self.deal_menu();
        let is_marked = self.link_icon() != mark && self.does_time_show();
        is_fact || is_flown || is_marked || self.does_line_show(Content::tells_modem)
    }

    // Hands the stages the icon the network's nodes show now; true if one shows on a stage in sight.
    fn set_stage_icons(&mut self) -> bool {
        let icon = icon_of(&self.glyphs, self.mobile.icon());
        let mut is_shown = false;
        for (at, level) in self.tree.levels.iter_mut().enumerate() {
            let places = level.visible.iter().map(|place| &level.nodes[*place]);
            let Some(item) = places.into_iter().position(shows_signal) else {
                continue;
            };
            if let Shape::Stage(stage) = &mut level.shape {
                is_shown |= stage.set_icon(item, icon.clone()) && self.screen.is_none() && self.tree.path.contains(&at);
            }
        }
        is_shown
    }

    // The mark of the network the device is in: WiFi's, or the modem's with its bars; in none, a try of the modem's that failed is marked until WiFi is back.
    pub(in crate::ui) fn link_icon(&self) -> Option<&'static str> {
        match self.link {
            Some(Way::Wifi) => Some(WIFI_ICON),
            Some(Way::Cell) => Some(self.mobile.network.signal.map_or(SIGNAL_ICONS[0], |_| self.mobile.icon())),
            None => self.has_mobile_failed().then_some(NO_SIGNAL_ICON),
        }
    }

    pub(super) fn has_mobile_failed(&self) -> bool {
        self.settings.is_cellular && self.mobile.is_failure_marked
    }

    // The bars of the modem's signal while the device is in its network.
    pub(super) fn mobile_bars(&self) -> u8 {
        self.mobile.network.signal.map_or(0, |signal| signal.bars)
    }

    /// True while the owner watches the mobile network: its level is entered and in sight, with mobile data on.
    pub fn does_watch_network(&self) -> bool {
        let is_in_sight =
            self.is_awake() && !self.is_dark && matches!(self.screen, None | Some(Screen::Apn | Screen::Pin));
        is_in_sight && self.settings.is_cellular && holds(self.tree.level().nodes, Setting::Cellular)
    }

    // The owner's own try keeps the device awake, no other join: it ends by itself.
    pub(super) fn is_network_tried(&self) -> bool {
        self.mobile.network.is_trying && self.does_watch_network()
    }

    /// True once after the owner asked for a connection to be tried.
    pub const fn take_try(&mut self) -> bool {
        core::mem::replace(&mut self.mobile.is_tried, false)
    }

    /// The APN typed since this was last asked, or none for the network's own.
    pub const fn take_apn(&mut self) -> Option<Option<Apn>> {
        self.mobile.typed.take()
    }

    // The modem is on and its SIM ready.
    fn is_modem_ready(&self) -> bool {
        self.settings.is_cellular
            && matches!(self.modem, Some(Status::Ready | Status::Attaching | Status::Online | Status::Attached))
    }

    // A click on NETWORK: a connection is tried, unless one is under way or up for the device's own use.
    pub(super) fn try_network(&mut self, now_ns: u64) {
        if !self.is_modem_ready() || matches!(self.modem, Some(Status::Attaching | Status::Online)) {
            return self.swing_line();
        }
        self.mobile.is_tried = true;
        self.react(Reaction::Nod, now_ns);
    }

    // What NETWORK tells: the network while the modem is ready for it, else what the modem waits for.
    pub(super) fn write_network_word(&self, text: &mut String) {
        if self.is_modem_ready() {
            let _ = write_network(&self.mobile.network, text);
        } else {
            self.write_setting(Setting::Cellular, text);
        }
    }

    // What MOBILE DATA's line tells in place of the modem's word: a search under way, or why the last try failed; false where there is neither.
    pub(super) fn write_network_state(&self, text: &mut String) -> bool {
        let standing = self.mobile.network.standing;
        let is_told = self.is_modem_ready() && matches!(standing, Standing::Searching | Standing::Failed(_));
        if is_told {
            text.push_str(standing_word(standing));
        }
        is_told
    }

    pub(super) fn write_apn_word(&self, text: &mut String) {
        text.push_str(self.mobile.apn.as_ref().map_or(AUTOMATIC, Apn::name));
    }

    pub(super) fn open_apn(&mut self) {
        self.mobile.keys.begin(0, MAX_APN_LENGTH);
        if let Some(apn) = &self.mobile.apn {
            self.mobile.keys.set_text(apn.name());
        }
        self.screen = Some(Screen::Apn);
    }

    // Done on the keys: another APN is handed over and tried at once, none is the network's own; a text that is no APN shakes.
    pub(super) fn enter_apn(&mut self, now_ns: u64) {
        let text = self.mobile.keys.text().trim();
        let apn = Apn::parse(text);
        if apn.is_none() && !text.is_empty() {
            return self.mobile.keys.refuse();
        }
        if apn != self.mobile.apn {
            self.mobile.apn.clone_from(&apn);
            (self.mobile.typed, self.mobile.is_tried) = (Some(apn), self.is_modem_ready());
        }
        self.react(Reaction::Nod, now_ns);
        self.depart(BACKWARD);
        self.return_to_menu(now_ns);
    }

    pub(super) fn view_apn(&self) -> View<'_> {
        let words = BarWords { subject: Some(EMPTY_FOR_AUTOMATIC), speech: Some(write_speech), ..BarWords::default() };
        View::Typed { name: APN, words, keys: KeyboardId::Apn, secret: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::network::Signal;

    fn word(standing: Standing, dbm: Option<i16>, name: Option<&str>) -> String {
        let network = Network {
            standing,
            signal: dbm.map(|dbm| Signal::new(dbm, None)),
            name: name.map(String::from),
            is_trying: false,
        };
        let mut text = String::new();
        let _ = write_network(&network, &mut text);
        text
    }

    #[test]
    fn network_words() {
        assert_eq!(word(Standing::Off, None, None), "NOT CONNECTED");
        assert_eq!(word(Standing::Searching, Some(-116), None), "SEARCHING, 2/4, -116 DBM", "no name is made up");
        assert_eq!(word(Standing::Connected, Some(-98), Some("Example Net")), "CONNECTED, 4/4, -98 DBM, Example Net");
        assert_eq!(word(Standing::Failed(Failure::Refused), None, None), "REFUSED BY NETWORK");
    }
}
