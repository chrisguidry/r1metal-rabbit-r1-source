use super::action::Action;
use super::cost;
use super::pin::write_tries;
use super::tree::{Content, Node, holds};
use crate::base::language::Language;
use crate::base::time::SECONDS_PER_MINUTE;
use crate::cell::modem::Status;
use crate::domain::chat::tools::Destination;
use crate::domain::device::Part;
use crate::domain::router::{Report, Standing};
use crate::domain::settings::{Setting, Settings, Tool, Value};
use crate::domain::uses::Use;
use crate::openai::deepinfra::choices::Slot;
use crate::openai::provider::{KeyKind, Provider};
use crate::ui::Ui;
use crate::ui::view::lines::List;
use crate::ui::words::{CONNECTING, OFF, STARTING};
use alloc::string::String;
use core::fmt::Write;

const CLICK_TO_SET: &str = "CLICK TO SET";
const READ_ON: &str = "WHAT COMES, BY";
const READ_OFF: &str = "OFF, ONLY SHOWN";
const SAID_AS_TEXT: &str = "AS TEXT, BY";
const SAID_AS_VOICE: &str = "AS VOICE NOTES";
const TEXT_ALONE: &str = "PHOTOS, VOICE NOTES AS WORDS";
const NO_LIMIT: &str = "NONE";
const PIN_KEPT: &str = "KEPT ON THE DEVICE";
const PIN_TYPED: &str = "TYPED AT EACH START";
const DRIVE_SHOWN: &str = "SHOWS THE FILES TO A COMPUTER";
const TUNNEL_ALONE: &str = "MODEM THROUGH THE TUNNEL";
const ONLINE: &str = "ONLINE";
const NO_KEY: &str = ", NO KEY";
// The one language the model of the live words hears.
const HEARD_LANGUAGE: &str = "ENGLISH";
const PUT_RIGHT: &str = "PUT RIGHT, A LITTLE LATER";
const AS_HEARD: &str = "AS HEARD";
const SEARCHES: &str = "SEARCHES THE WEB, BY";
const NO_SEARCH_KEY: &str = "NEEDS A BRAVE KEY";

// What the modem lent to a computer on the cable is at, in as many letters as a line of the narrowest theme holds beside its name.
const fn router_word(standing: Option<Standing>) -> &'static str {
    match standing {
        None => STARTING,
        // On, the router is off only while the modem takes no asks.
        Some(Standing::Off) => "MODEM NOT READY",
        Some(Standing::Absent) => "NO ADAPTER THIS BOOT",
        Some(Standing::Alone) => "NO COMPUTER ON THE CABLE",
        Some(Standing::Joining) => CONNECTING,
        Some(Standing::Lte) => ONLINE,
        Some(Standing::Tunnel) => "ONLINE, THROUGH THE TUNNEL",
        Some(Standing::Shut) => "TUNNEL DOWN, BLOCKED",
        Some(Standing::Unset) => "NO TUNNEL SET, BLOCKED",
    }
}

// The screens whose lists hold setting lines, by the destination that opens each; the tree holds the others.
const LISTED: [(Destination, &[Node]); 1] = [(Destination::Cost, &cost::SETTINGS)];

fn listed_on(setting: Setting) -> Option<Destination> {
    LISTED.into_iter().find(|(_, nodes)| holds(nodes, setting)).map(|(destination, _)| destination)
}

// What a tool that is on does; the web's also tells who searches.
const fn tool_word(tool: Tool) -> &'static str {
    match tool {
        Tool::Web => SEARCHES,
        Tool::Device => "OPENS SCREENS, CHANGES SETTINGS",
        Tool::Notes => "READS NOTES AND TRANSLATIONS",
        Tool::News => "READS THE EDITIONS",
        Tool::Camera => "SEES THE PHOTOS YOU SHOW IT",
        Tool::Signal => "READS AND DRAFTS MESSAGES",
        Tool::Hue => "STEERS HUE LIGHTS",
        Tool::Pictures => "DRAWS AND FETCHES PICTURES",
    }
}

// A language as it names itself.
pub(super) const fn language_word(language: Language) -> &'static str {
    match language {
        Language::English => "ENGLISH",
        Language::German => "DEUTSCH",
        Language::French => "FRANÇAIS",
        Language::Spanish => "ESPAÑOL",
        Language::Italian => "ITALIANO",
    }
}

fn write_modem(status: Status, text: &mut String) -> core::fmt::Result {
    let word = match status {
        Status::Pin(tries) => return text.write_str("SIM PIN ").and_then(|()| write_tries(text, tries)),
        Status::Off => OFF,
        Status::Absent => "NO MODEM THIS BOOT",
        Status::Starting => STARTING,
        Status::NoSim => "NO SIM",
        Status::Puk => "SIM LOCKED, PUK NEEDED",
        Status::Locked => "SIM LOCKED",
        Status::Ready => "READY",
        Status::Attaching => CONNECTING,
        Status::Online => ONLINE,
        Status::Attached => "ATTACHED",
        Status::Failed => "FAILED, SWITCH IT OFF AND ON",
        Status::Ended => "FAILED UNTIL A REBOOT",
    };
    text.write_str(word)
}

pub(super) fn push_capitals(text: &mut String, word: &str) {
    text.extend(word.chars().map(|character| character.to_ascii_uppercase()));
}

fn write_gap(text: &mut String, seconds: u16) -> core::fmt::Result {
    let seconds = u64::from(seconds);
    if seconds < SECONDS_PER_MINUTE {
        write!(text, "{seconds} S")
    } else {
        write!(text, "{} MIN", seconds / SECONDS_PER_MINUTE)
    }
}

impl Ui {
    // True while DeepInfra does the work it has models for.
    pub(super) const fn is_on_deepinfra(&self) -> bool {
        matches!(self.settings.terms.provider, Provider::DeepInfra)
    }

    // True where the keys kept are known and that one is not among them.
    fn lacks_key(&self, kind: KeyKind) -> bool {
        self.kept_keys().is_some_and(|kept| kept.lacks(kind))
    }

    // Who searches the web: OpenAI for its own models, Brave for DeepInfra's.
    fn write_search(&self, text: &mut String) -> core::fmt::Result {
        match self.settings.terms.provider {
            Provider::OpenAi => write!(text, "{SEARCHES} {}", KeyKind::OpenAi.name()),
            Provider::DeepInfra if self.lacks_key(KeyKind::Brave) => text.write_str(NO_SEARCH_KEY),
            Provider::DeepInfra => write!(text, "{SEARCHES} {}", KeyKind::Brave.name()),
        }
    }

    // What the line of a setting shows: the value being set where it is staged, else the one set.
    fn shown_settings(&self, setting: Setting) -> Settings {
        let staged = self.staged.filter(|(staged, _)| *staged == setting);
        staged.map_or(self.settings, |(_, value)| self.settings.with_value(setting, value))
    }

    pub(super) fn write_setting(&self, setting: Setting, text: &mut String) {
        let settings = self.shown_settings(setting);
        let service = settings.terms.provider.key();
        let _ = match setting {
            Setting::Tool(Tool::Web) if settings.tools.is_on(Tool::Web) => self.write_search(text),
            Setting::Tool(tool) => text.write_str(if settings.tools.is_on(tool) { tool_word(tool) } else { OFF }),
            Setting::Model(task) if self.is_on_deepinfra() => {
                self.write_model(Slot::Use(task), text);
                Ok(())
            }
            Setting::Model(task) => {
                push_capitals(text, settings.terms.thinking(task).model().to_word());
                Ok(())
            }
            Setting::Effort(task) => {
                push_capitals(text, settings.terms.thinking(task).effort().to_word());
                Ok(())
            }
            Setting::SignalWake => match settings.signal_wake {
                0 => text.write_str(OFF),
                minutes => write!(text, "EVERY {minutes} MIN"),
            },
            Setting::SignalAloud => match settings.is_signal_aloud {
                true => write!(text, "{READ_ON} {}", service.name()),
                false => text.write_str(READ_OFF),
            },
            Setting::SaidVoice => match settings.is_said_voice {
                true => text.write_str(SAID_AS_VOICE),
                false => write!(text, "{SAID_AS_TEXT} {}", service.name()),
            },
            Setting::TextOnly => text.write_str(if settings.is_text_only { TEXT_ALONE } else { OFF }),
            Setting::AutoReplies => write!(text, "AFTER {} REPLIES", settings.auto_replies),
            Setting::AutoGap => write_gap(text, settings.auto_gap).and_then(|()| text.write_str(" BETWEEN REPLIES")),
            Setting::AutoHourly => write!(text, "{} REPLIES AT THE MOST", settings.auto_hourly),
            Setting::Edition => match settings.edition.hour {
                Some(hour) => write!(text, "{hour:02}:00"),
                None => text.write_str(OFF),
            },
            Setting::Limit => match settings.terms.limit {
                Some(dollars) => write!(text, "${dollars} A MONTH"),
                None => text.write_str(NO_LIMIT),
            },
            Setting::PokedexLanguage => text.write_str(language_word(settings.pokedex)),
            Setting::Cellular => match (settings.is_cellular, self.modem) {
                (false, _) => text.write_str(OFF),
                (true, None | Some(Status::Off)) => text.write_str(STARTING),
                (true, Some(status)) => write_modem(status, text),
            },
            Setting::KeepPin => text.write_str(if settings.is_pin_kept { PIN_KEPT } else { PIN_TYPED }),
            Setting::Drive => text.write_str(if settings.is_drive_shown { DRIVE_SHOWN } else { OFF }),
            Setting::Modem => text.write_str(if settings.is_modem { router_word(self.router) } else { OFF }),
            Setting::Tunnel => text.write_str(if settings.uses_tunnel { TUNNEL_ALONE } else { OFF }),
            Setting::LiveWords => text.write_str(if settings.terms.has_live_words { HEARD_LANGUAGE } else { OFF }),
            Setting::Names => text.write_str(if settings.terms.puts_names_right { PUT_RIGHT } else { AS_HEARD }),
            Setting::Provider => text
                .write_str(service.name())
                .and_then(|()| text.write_str(if self.lacks_key(service) { NO_KEY } else { "" })),
        };
    }

    /// Takes the router's report; true if the screen changed.
    #[must_use]
    pub fn take_router_report(&mut self, report: &Report, now_ns: u64) -> bool {
        let is_standing_new = report.standing.is_some_and(|standing| self.router.replace(standing) != Some(standing));
        let is_config_new = report.has_config.is_some_and(|has_config| self.set_tunnel_kept(has_config));
        let mut is_kept = false;
        for (asker, result) in &report.store {
            is_kept |= self.note_config_kept(*asker, result, now_ns);
        }
        if is_standing_new || is_config_new {
            self.deal_menu();
        }
        is_kept || (is_standing_new || is_config_new) && self.does_line_show(Content::tells_router)
    }

    /// Takes the modem's status; true if the screen changed.
    #[must_use]
    pub fn set_modem(&mut self, status: Status) -> bool {
        if self.modem.replace(status) == Some(status) {
            return false;
        }
        let mut word = String::new();
        let _ = write_modem(status, &mut word);
        let is_fact = self.set_fact(Part::Modem, Some(word));
        self.deal_menu();
        is_fact || self.does_line_show(Content::tells_modem)
    }

    // The setting of the chosen line, in the tree or in a screen's list.
    fn chosen_setting(&self) -> Option<Setting> {
        match self.screen {
            None => self.selected_content().and_then(Content::setting),
            Some(_) => {
                let list = self.visible_list()?;
                let grid = self.grid_of(list);
                let chosen = Some(grid.selection).filter(|at| grid.items.is_some_and(|count| *at < count))?;
                self.node_at(list, chosen)?.content.setting()
            }
        }
    }

    // What is staged, while its line is the one chosen.
    pub(in crate::ui) fn staged_shown(&self) -> Option<(Setting, Value)> {
        self.staged.filter(|(setting, _)| self.chosen_setting() == Some(*setting))
    }

    // The bar's status of every list while a setting is staged on its chosen line.
    pub(in crate::ui) fn staged_word(&self) -> Option<&'static str> {
        self.staged_shown().map(|_| CLICK_TO_SET)
    }

    // Where the staged setting's line stands among a list's first `count` lines.
    pub(in crate::ui) fn staged_line(&self, list: List, count: usize) -> Option<usize> {
        let (setting, _) = self.staged?;
        (0..count).position(|index| self.node_at(list, index).is_some_and(|node| node.content.sets(setting)))
    }

    // Deals anew the lines that show, the one a setting stands on among them.
    fn deal_shown(&mut self) {
        if let Some(list) = self.visible_list() {
            self.deal_lines(list, |_| true);
        }
    }

    // A click on the chosen line, wherever it stands: a setting's is set there, any other lets go of what is staged; true for a setting's.
    pub(super) fn click_setting(&mut self) -> bool {
        let chosen = self.chosen_setting();
        if self.staged.is_some_and(|(staged, _)| Some(staged) != chosen) {
            self.let_go_staged();
        }
        let Some(setting) = chosen else {
            return false;
        };
        match setting {
            Setting::Model(task) if self.is_on_deepinfra() => self.open_models(Slot::Use(task)),
            _ => self.set_here(setting),
        }
        true
    }

    // A click on a setting's line: the line staged sets the value it shows, a switch turns, any other is staged with the value it has.
    fn set_here(&mut self, setting: Setting) {
        let next = match self.staged.take() {
            Some((staged, value)) if staged == setting => Some(self.settings.with_value(setting, value)),
            _ if setting.is_switch() => self.settings.stepped(setting, 1),
            _ => {
                self.staged = Some((setting, self.settings.value(setting)));
                None
            }
        };
        if let Some(next) = next {
            let is_provider_new = next.terms.provider != self.settings.terms.provider;
            self.settings = next;
            if is_provider_new {
                self.reveal();
            }
        }
        self.deal_shown();
    }

    // A change the conversation asked: made where it eases the device, else staged on its line, which the screens reach as a hand would.
    pub(super) fn change_setting(
        &mut self,
        setting: Setting,
        value: Value,
        is_held: bool,
        now_ns: u64,
    ) -> Option<Action> {
        // A model of OpenAI's is nothing to choose while DeepInfra does the work.
        if matches!(setting, Setting::Model(_)) && self.is_on_deepinfra() {
            return None;
        }
        let next = self.settings.with_value(setting, value);
        if self.settings.is_eased(setting, &next) {
            self.settings = next;
            self.deal_shown();
            return None;
        }
        if is_held {
            return None;
        }
        let listed = listed_on(setting);
        let target = move |content: Content| match listed {
            Some(destination) => content.runs(Use::Open(destination)),
            None => content.sets(setting),
        };
        let is_reached = self.route_to(&target).is_some();
        let action = self.reach(&target, listed.is_some(), now_ns);
        if is_reached {
            self.staged = Some((setting, next.value(setting)));
            self.choose_staged();
        }
        action
    }

    // Chooses the staged setting's line where the list that shows holds it; a list filled later chooses it in `show_lines`.
    fn choose_staged(&mut self) {
        let Some(list) = self.visible_list() else {
            return;
        };
        let count = self.grid_of(list).items.unwrap_or(0);
        if let Some(at) = self.staged_line(list, count) {
            self.grid_of_mut(list).choose(at);
        }
        self.deal_lines(list, |_| true);
    }

    pub(super) fn step_staged(&mut self, detents: i32) {
        let Some((setting, value)) = self.staged else {
            return;
        };
        match self.settings.with_value(setting, value).stepped(setting, -detents.signum()) {
            Some(next) => {
                self.staged = Some((setting, next.value(setting)));
                self.deal_shown();
            }
            None => self.swing_line(),
        }
    }

    pub(in crate::ui) fn let_go_staged(&mut self) {
        if self.staged.take().is_some() {
            self.deal_shown();
        }
    }

    pub(super) fn swing_line(&mut self) {
        if let Some(grid) = self.visible_grid_mut() {
            grid.swing(1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::pixel::PixelFormat;
    use crate::base::time::NANOS_PER_MS;
    use crate::domain::scene::{KeyStep, Scene};
    use crate::openai::key::Report as KeyReport;
    use crate::openai::models::{Model, Task};
    use crate::openai::provider::Kept;
    use alloc::vec::Vec;

    fn ui(kinds: &[KeyKind]) -> Ui {
        let mut ui = Ui::new(240, 282, PixelFormat::XRGB8888, Vec::new());
        let kept = kinds.iter().fold(Kept::default(), |kept, kind| kept.with(*kind, true));
        let _ = ui.take_key_report(&KeyReport::with_start(Some(kept), false), 0);
        ui
    }

    fn word(ui: &Ui, setting: Setting) -> String {
        let mut text = String::new();
        ui.write_setting(setting, &mut text);
        text
    }

    // The words of the lines the level shows.
    fn names(ui: &Ui) -> Vec<&'static str> {
        let level = ui.tree.level();
        (0..).map_while(|item| level.node(item)).map(|node| node.name).collect()
    }

    #[test]
    fn service_set_by_a_second_click() {
        let mut ui = ui(&[KeyKind::OpenAi, KeyKind::DeepInfra]);
        let _ = ui.reach(&|content| content.sets(Setting::Provider), false, 0);
        assert_eq!(names(&ui), ["AI SERVICE", "SET API KEY"]);
        let _ = ui.open(0);
        ui.step_staged(-1);
        assert_eq!(word(&ui, Setting::Provider), "DEEPINFRA");
        assert_eq!(ui.settings.terms.provider, Provider::OpenAi, "until it is clicked");
        let _ = ui.open(0);
        assert_eq!(ui.settings.terms.provider, Provider::DeepInfra);
        assert_eq!(
            names(&ui),
            [
                "AI SERVICE",
                "SET API KEY",
                "TRANSCRIPTION MODEL",
                "LIVE WORDS",
                "MISHEARD NAMES",
                "PICTURE MODEL",
                "VOICE MODEL"
            ],
            "and its lines are there at once"
        );
    }

    #[test]
    fn settings_taken_bring_their_lines() {
        let mut ui = ui(&[KeyKind::DeepInfra]);
        let mut settings = ui.settings();
        settings.terms.provider = Provider::DeepInfra;
        let _ = ui.recall(settings);
        assert!(ui.route_to(&|content| matches!(content, Content::Slot(_))).is_some());
    }

    #[test]
    fn key_window_opens_of_its_line() {
        let mut ui = ui(&[KeyKind::DeepInfra]);
        let _ = ui.reach(&|content| matches!(content, Content::Keys), true, 0);
        assert_eq!(ui.scene(), Scene::Key(KeyStep::Asking));
        ui.go_back(0);
        for frame in 0..200 {
            let _ = ui.tick(frame * 16 * NANOS_PER_MS);
        }
        assert_eq!(ui.screen, None);
        assert!(matches!(ui.selected_content(), Some(Content::Keys)), "back leads to its line again");
    }

    #[test]
    fn words_name_who_does_the_work() {
        let settings = [Setting::Provider, Setting::Tool(Tool::Web), Setting::SaidVoice];
        let mut ui = ui(&[KeyKind::DeepInfra]);
        assert_eq!(
            settings.map(|setting| word(&ui, setting)),
            ["OPENAI, NO KEY", "SEARCHES THE WEB, BY OPENAI", "AS TEXT, BY OPENAI"]
        );
        ui.settings.terms.provider = Provider::DeepInfra;
        assert_eq!(
            settings.map(|setting| word(&ui, setting)),
            ["DEEPINFRA", "NEEDS A BRAVE KEY", "AS TEXT, BY DEEPINFRA"]
        );
        let _ = ui.take_key_report(&KeyReport::with_start(Some(Kept::default().with(KeyKind::Brave, true)), false), 0);
        assert_eq!(word(&ui, Setting::Tool(Tool::Web)), "SEARCHES THE WEB, BY BRAVE");
    }

    #[test]
    fn deepinfras_switches_at_a_click() {
        let mut ui = ui(&[KeyKind::DeepInfra]);
        for setting in [Setting::LiveWords, Setting::Names] {
            assert!(ui.route_to(&|content| content.sets(setting)).is_none(), "OpenAI's settings have no such line");
        }
        let mut settings = ui.settings();
        settings.terms.provider = Provider::DeepInfra;
        let _ = ui.recall(settings);
        let words = |ui: &Ui| [Setting::LiveWords, Setting::Names].map(|setting| word(ui, setting));
        assert_eq!(words(&ui), ["ENGLISH", "AS HEARD"]);
        let _ = ui.reach(&|content| content.sets(Setting::LiveWords), true, 0);
        let _ = ui.reach(&|content| content.sets(Setting::Names), true, 0);
        assert!(!ui.settings.terms.has_live_words && ui.settings.terms.puts_names_right);
        assert_eq!(words(&ui), ["OFF", "PUT RIGHT, A LITTLE LATER"]);
    }

    #[test]
    fn robot_stages_no_model_on_deepinfra() {
        let mut ui = ui(&[KeyKind::DeepInfra]);
        ui.settings.terms.provider = Provider::DeepInfra;
        let before = ui.settings;
        for model in Model::ALL {
            let _ = ui.change_setting(Setting::Model(Task::Chat), Value::Model(model), false, 0);
        }
        assert_eq!((ui.settings, ui.staged), (before, None));
    }
}
