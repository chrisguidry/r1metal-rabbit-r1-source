use super::bar::BarWords;
use super::settings::push_capitals;
use super::tree::MODEL_ICON;
use super::{Screen, View, take_changed};
use crate::base::time::SECONDS_PER_MINUTE;
use crate::domain::scene::{MODELS, model_name};
use crate::openai::deepinfra::catalog::{Catalog, ListKind, refresh, short_name};
use crate::openai::deepinfra::choices::{Choices, Chosen, Slot};
use crate::openai::deepinfra::price::{Price, TokenPrice};
use crate::openai::fault::Fault;
use crate::openai::models::Task;
use crate::ui::grid::Grid;
use crate::ui::item::Item;
use crate::ui::view::lines::List;
use crate::ui::{FORWARD, Ui};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const FETCHING: &str = "FETCHING";
const NO_LIST: &str = "NO LIST CAME";
const CHOSEN: &str = "CHOSEN";
const IN_USE: &str = "NOW ";
const WITHDRAWN: &str = ", WITHDRAWN: ";
const NO_PHOTOS: &str = "NO PHOTOS";
const FREE: &str = "FREE";
const CHOSEN_ICON: &str = icon!("check_circle");
const MICROS_PER_DOLLAR: u64 = 1_000_000;
// Trillionths of a dollar a unit are millionths a million units.
const PER_MICRO: u64 = 1_000_000;
// The digits a price is told with behind its point, at least and at most: a millionth of a dollar is the least that is told.
const FEWEST_DIGITS: u32 = 2;
const MOST_DIGITS: u32 = 6;
// A price told is off by no more than this part of it.
const EXACTNESS: u64 = 20;

// Millionths of a dollar as dollars, with as few digits behind the point as tell them well.
fn price_text(micros: u64) -> String {
    if micros == 0 {
        return FREE.into();
    }
    let told = |digits: u32| {
        let step = 10u64.pow(MOST_DIGITS - digits);
        (step, micros.saturating_add(step / 2) / step * step)
    };
    let is_near = |digits: &u32| told(*digits).1.abs_diff(micros).saturating_mul(EXACTNESS) <= micros;
    let digits = (FEWEST_DIGITS..MOST_DIGITS).find(is_near).unwrap_or(MOST_DIGITS);
    let (step, told) = told(digits);
    let (dollars, rest) = (told / MICROS_PER_DOLLAR, told % MICROS_PER_DOLLAR / step);
    format!("${dollars}.{rest:0width$}", width = digits as usize)
}

// What a model costs, by what a person counts: a million tokens or letters, a minute, a picture.
fn cost_text(price: Price) -> String {
    let (micros, unit) = match price {
        Price::Tokens(TokenPrice { input: 0, output: 0, .. }) => (0, ""),
        Price::Tokens(TokenPrice { input, output, .. }) => {
            return format!("{} IN {} OUT", price_text(input), price_text(output));
        }
        Price::Second(each) => (each.saturating_mul(SECONDS_PER_MINUTE).div_ceil(PER_MICRO), " A MINUTE"),
        Price::Character(each) => (each, " A MILLION LETTERS"),
        Price::Image(each) => (each.div_ceil(PER_MICRO), " A PICTURE"),
    };
    let text = price_text(micros);
    if micros == 0 { text } else { text + unit }
}

fn capitals(word: &str) -> String {
    let mut text = String::new();
    push_capitals(&mut text, word);
    text
}

// The line of a model on offer to a slot: its name, and below it what it lacks for the conversation, its price and who made it, the maker last as its name mostly tells.
fn to_item(slot: Slot, model: &Chosen, name: &str, is_chosen: bool) -> Item {
    let is_blind = slot == Slot::Use(Task::Chat) && !model.traits.sees_photos;
    let parts = [String::from(if is_blind { NO_PHOTOS } else { "" }), cost_text(model.price), capitals(model.maker())];
    let words: Vec<&str> = parts.iter().map(String::as_str).filter(|part| !part.is_empty()).collect();
    Item::named(capitals(name), words.join(", ")).with_icon(if is_chosen { CHOSEN_ICON } else { MODEL_ICON })
}

// The models a slot is offered, the default first and then as the list has them; without a list, the default and the one chosen.
fn to_offers(slot: Slot, chosen: &Chosen, catalog: Option<&Catalog>) -> Vec<Chosen> {
    let standard = Chosen::standard(slot);
    let mut offers: Vec<Chosen> = catalog.map_or_else(
        || vec![standard.clone()],
        |catalog| catalog.of(ListKind::of(slot)).map(|listed| listed.chosen.clone()).collect(),
    );
    offers.sort_by_key(|model| model.name != standard.name);
    if offers.iter().all(|model| model.name != chosen.name) {
        offers.push(chosen.clone());
    }
    offers
}

// The models of DeepInfra's the owner has chosen, and the list a slot's is chosen from.
pub(crate) struct Models {
    choices: Choices,
    is_changed: bool,
    slot: Slot,
    offers: Vec<Chosen>,
    pub(crate) grid: Grid,
    fetching: u32,
    is_fetching: bool,
    has_list: bool,
}

impl Models {
    pub(crate) fn new() -> Models {
        Models {
            choices: Choices::default(),
            is_changed: false,
            slot: Slot::Transcription,
            offers: Vec::new(),
            grid: Grid::empty(),
            fetching: 0,
            is_fetching: false,
            has_list: false,
        }
    }
}

impl Ui {
    /// Takes the choices an earlier run kept; true if the screen changed.
    #[must_use]
    pub fn recall_choices(&mut self, kept: Choices) -> bool {
        if !self.models.is_changed {
            self.models.choices = kept;
        }
        self.tell_models()
    }

    /// The choices as they stand.
    pub const fn kept_choices(&self) -> &Choices {
        &self.models.choices
    }

    /// The choices to keep, where they changed since they were last taken, once what an earlier run kept is read.
    pub fn take_changed_choices(&mut self) -> Option<Choices> {
        let is_settled = self.are_settled();
        take_changed(&self.models.choices, &mut self.models.is_changed, is_settled)
    }

    /// True where a model may be told as gone, for which the account is asked at every pass: none of OpenAI's goes.
    pub const fn may_lose_models(&self) -> bool {
        self.is_on_deepinfra()
    }

    /// Lets the model of that name go, which the service has no more, where the slot still has it; the default stays, as nothing takes its place; true if the screen changed.
    #[must_use]
    pub fn withdraw_model(&mut self, slot: Slot, name: &str) -> bool {
        if self.models.choices.chosen(slot).name != name || Chosen::standard(slot).name == name {
            return false;
        }
        self.models.choices.withdraw(slot, None);
        self.models.is_changed = true;
        self.tell_models()
    }

    // Deals anew the lines that tell a slot's model; true if the screen changed.
    fn tell_models(&mut self) -> bool {
        self.deal_menu();
        self.screen == Some(Screen::Models)
            || self.is_on_deepinfra() && self.does_line_show(|content| content.slot().is_some())
    }

    // What a slot's line tells: its model, and until its list is opened the one the service withdrew before it.
    pub(super) fn write_model(&self, slot: Slot, text: &mut String) {
        let withdrawn = self.models.choices.withdrawn(slot);
        text.push_str(if withdrawn.is_some() { IN_USE } else { "" });
        push_capitals(text, self.models.choices.chosen(slot).short_name());
        if let Some(name) = withdrawn {
            text.push_str(WITHDRAWN);
            push_capitals(text, short_name(name));
        }
    }

    // Opens the list a slot's model is chosen from, which tells the owner of one withdrawn, and has it fetched.
    pub(super) fn open_models(&mut self, slot: Slot) {
        self.depart(FORWARD);
        self.models.is_changed |= self.models.choices.take_withdrawn(slot).is_some();
        (self.models.slot, self.models.offers) = (slot, Vec::new());
        (self.models.fetching, self.models.is_fetching) = (self.models.fetching.wrapping_add(1), true);
        self.show_lines(List::Models, 0, None);
        self.screen = Some(Screen::Models);
    }

    /// The number of the fetch of the models' list to run.
    pub fn models_request(&self) -> Option<u32> {
        let is_wanted = self.is_awake() && self.screen == Some(Screen::Models) && self.models.is_fetching;
        is_wanted.then_some(self.models.fetching)
    }

    /// Takes the list a fetch brought, which every choice follows; true if the screen changed.
    #[must_use]
    pub fn set_models(&mut self, fetching: u32, fetched: Result<Catalog, Fault>) -> bool {
        if self.models_request() != Some(fetching) {
            return false;
        }
        let catalog = fetched.ok();
        if let Some(catalog) = &catalog {
            self.models.is_changed |= refresh(&mut self.models.choices, catalog);
        }
        let slot = self.models.slot;
        let chosen = self.models.choices.chosen(slot);
        (self.models.is_fetching, self.models.has_list) = (false, catalog.is_some());
        self.models.offers = to_offers(slot, &chosen, catalog.as_ref());
        let first = self.models.offers.iter().position(|model| model.name == chosen.name);
        self.show_lines(List::Models, self.models.offers.len(), first);
        true
    }

    pub(crate) fn models_item(&self, index: usize) -> Option<Item> {
        let (slot, model) = (self.models.slot, self.models.offers.get(index)?);
        // Where two makers have a model of one name, the maker's stands before it.
        let is_shared = self.models.offers.iter().filter(|other| other.short_name() == model.short_name()).count() > 1;
        let name = if is_shared { &model.name } else { model.short_name() };
        Some(to_item(slot, model, name, self.models.choices.chosen(slot).name == model.name))
    }

    fn selected_model(&self) -> Option<&Chosen> {
        self.models.offers.get(self.models.grid.selection)
    }

    // Takes the model of the chosen line for the slot and goes back to its line.
    pub(super) fn pick_model(&mut self, now_ns: u64) {
        let Some(model) = self.selected_model().cloned() else {
            return self.swing_line();
        };
        self.models.choices.choose(self.models.slot, model);
        self.models.is_changed = true;
        self.go_back(now_ns);
    }

    pub(super) fn view_models(&self) -> View<'_> {
        let has_failed = !self.models.is_fetching && !self.models.has_list;
        let slot = self.models.slot;
        let is_chosen = self.selected_model().is_some_and(|model| model.name == self.models.choices.chosen(slot).name);
        let words = BarWords {
            status: self.models.is_fetching.then_some(FETCHING),
            silent_status: is_chosen.then_some(CHOSEN),
            subject: Some(if has_failed { NO_LIST } else { model_name(slot) }),
            place: self.place_in(List::Models),
            ..BarWords::default()
        };
        View::Lines { list: List::Models, name: MODELS, words }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::pixel::PixelFormat;
    use crate::domain::settings::{Setting, Settings};
    use crate::gfx::theme::{THEMES, Theme};
    use crate::openai::provider::Provider;
    use crate::ui::field::fit_name;
    use crate::ui::screen::tree::Content;

    const CHAT: Slot = Slot::Use(Task::Chat);
    // As long as the longest name on offer.
    const LONGEST: &str = "nvidia/Nemotron-3.5-ASR-Streaming-Multilingual-0.6b";
    const LIST: &str = include_str!("../../../assets/openai/deepinfra-list.json");

    fn ui() -> Ui {
        Ui::new(240, 282, PixelFormat::XRGB8888, Vec::new())
    }

    fn catalog() -> Catalog {
        Catalog::from_answer(200, LIST.as_bytes(), 0).expect("a list")
    }

    // An interface with that provider, standing on the line of the slot.
    fn on_line(provider: Provider, slot: Slot) -> Ui {
        let mut ui = ui();
        ui.settings.terms.provider = provider;
        ui.reveal();
        let _ = ui.reach(&|content| content.slot() == Some(slot), false, 0);
        assert_eq!(ui.selected_content().and_then(Content::slot), Some(slot));
        ui
    }

    // Opens the list of the chosen line, which the fetch brings.
    fn open_list(ui: &mut Ui) {
        let _ = ui.open(0);
        let request = ui.models_request().expect("the list is fetched");
        assert!(ui.set_models(request, Ok(catalog())));
    }

    fn lines(ui: &Ui) -> Vec<(String, String)> {
        (0..).map_while(|index| ui.models_item(index)).map(|item| (item.name, item.word)).collect()
    }

    fn word(ui: &Ui, slot: Slot) -> String {
        let mut text = String::new();
        ui.write_model(slot, &mut text);
        text
    }

    // Picks the model of that name in the open list.
    fn pick(ui: &mut Ui, name: &str) {
        let at = lines(ui).iter().position(|(line, _)| line == name).expect("its line");
        ui.models.grid.choose(at);
        ui.pick_model(0);
    }

    // The pixels of the list of those models with that line chosen, the names at rest.
    fn drawn(theme: Theme, slot: Slot, names: [&str; 2], selection: usize) -> Vec<u32> {
        let mut ui = Ui::new(480, 640, PixelFormat::XRGB8888, Vec::new());
        let _ = ui.set_settings(Settings { theme, ..ui.settings });
        ui.models.slot = slot;
        ui.models.offers = names.map(|name| Chosen { name: name.into(), ..Chosen::standard(slot) }).into();
        ui.screen = Some(Screen::Models);
        ui.show_lines(List::Models, names.len(), Some(selection));
        ui.land_screen();
        ui.ready(0);
        ui.draw_offscreen(|ui, pen| ui.draw_scene(pen, 0))
    }

    #[test]
    fn drawn_names_keep_their_ends() {
        let catalog = catalog();
        for (slot, theme) in Slot::ALL.into_iter().flat_map(|slot| THEMES.map(|theme| (slot, theme))) {
            let names = catalog.of(ListKind::of(slot)).map(|listed| listed.chosen.name.as_str());
            for name in [names.max_by_key(|name| short_name(name).len()).expect("a model"), LONGEST] {
                let other = format!("{}#", &name[..name.len() - 1]);
                for selection in [0, 1] {
                    let [this, that] = [name, &other].map(|name| drawn(theme, slot, [name, "a/b"], selection));
                    assert!(this != that, "{theme:?}: {name}, line {selection} chosen");
                }
            }
        }
    }

    #[test]
    fn no_two_names_look_the_same() {
        let catalog = catalog();
        let ui = Ui::new(480, 640, PixelFormat::XRGB8888, Vec::new());
        for slot in Slot::ALL {
            for room in (240..480).step_by(12) {
                let names = catalog.of(ListKind::of(slot)).map(|listed| listed.chosen.short_name());
                let mut fitted: Vec<String> = names.map(|name| fit_name(&ui.ruler, name, room).1.concat()).collect();
                let count = fitted.len();
                fitted.sort();
                fitted.dedup();
                assert_eq!(fitted.len(), count, "{slot:?} in {room}: {fitted:?}");
            }
        }
    }

    #[test]
    fn shared_name_tells_its_maker() {
        let mut ui = ui();
        ui.models.offers = ["one/Voice", "two/Voice", "two/Song"]
            .map(|name| Chosen { name: name.into(), ..Chosen::standard(CHAT) })
            .into();
        assert_eq!(lines(&ui).into_iter().map(|line| line.0).collect::<Vec<_>>(), ["ONE/VOICE", "TWO/VOICE", "SONG"]);
    }

    #[test]
    fn click_opens_the_list_on_deepinfra() {
        for slot in Slot::ALL {
            let mut ui = on_line(Provider::DeepInfra, slot);
            let settings = ui.settings;
            let _ = ui.open(0);
            assert_eq!((ui.screen, ui.models.slot, ui.staged), (Some(Screen::Models), slot, None), "{slot:?}");
            assert_eq!(lines(&ui), [], "nothing to pick before the list is there");
            ui.pick_model(0);
            assert_eq!((ui.screen, ui.settings), (Some(Screen::Models), settings));
        }
    }

    #[test]
    fn click_stages_on_openai() {
        let mut ui = on_line(Provider::OpenAi, CHAT);
        let _ = ui.open(0);
        assert_eq!((ui.screen, ui.staged.map(|staged| staged.0)), (None, Some(Setting::Model(Task::Chat))));
        assert_eq!(
            ui.route_to(&|content| matches!(content, Content::Slot(_))),
            None,
            "nor are there lines to open one"
        );
    }

    #[test]
    fn list_begins_with_the_default() {
        let mut ui = on_line(Provider::DeepInfra, Slot::Voice);
        open_list(&mut ui);
        assert_eq!(
            lines(&ui).iter().map(|(name, word)| (name.as_str(), word.as_str())).collect::<Vec<_>>(),
            [
                ("KOKORO-82M", "$0.99 A MILLION LETTERS, HEXGRAD"),
                ("QWEN3-TTS", "$20.00 A MILLION LETTERS, QWEN"),
                ("MIMO-V2.5-TTS", "FREE, XIAOMIMIMO")
            ]
        );
    }

    #[test]
    fn picked_model_chosen_and_kept() {
        let mut ui = on_line(Provider::DeepInfra, CHAT);
        open_list(&mut ui);
        pick(&mut ui, "LING-3.3-FLASH");
        assert_eq!((ui.screen, word(&ui, CHAT).as_str()), (None, "LING-3.3-FLASH"));
        let kept = ui.take_changed_choices().expect("the choice is kept");
        assert_eq!(kept.chosen(CHAT).name, "inclusionAI/Ling-3.3-flash");
        open_list(&mut ui);
        assert_eq!(ui.selected_model().map(Chosen::short_name), Some("Ling-3.3-flash"), "where the list then opens");
        assert_eq!(ui.take_changed_choices(), None, "looking changes nothing");
    }

    #[test]
    fn each_service_remembers_its_models() {
        let mut ui = on_line(Provider::DeepInfra, CHAT);
        let model = ui.settings.terms.thinking(Task::Chat).model();
        open_list(&mut ui);
        pick(&mut ui, "DEEPSEEK-V4-PRO");
        assert_eq!(word(&ui, Slot::Use(Task::News)), "DEEPSEEK-V4.1-FLASH-1214", "one use's is no other's");
        ui.settings.terms.provider = Provider::OpenAi;
        ui.reveal();
        assert_eq!(ui.settings.terms.thinking(Task::Chat).model(), model);
        ui.settings.terms.provider = Provider::DeepInfra;
        ui.reveal();
        assert_eq!(word(&ui, CHAT), "DEEPSEEK-V4-PRO");
    }

    #[test]
    fn blind_model_marked() {
        let mut ui = on_line(Provider::DeepInfra, CHAT);
        open_list(&mut ui);
        let marked = |ui: &Ui| lines(ui).iter().map(|(_, word)| word.contains(NO_PHOTOS)).collect::<Vec<_>>();
        assert_eq!(lines(&ui)[0].1, "$0.10 IN $0.29 OUT, DEEPSEEK-AI");
        assert_eq!(marked(&ui)[0..3], [false, true, true]);
        let mut ui = on_line(Provider::DeepInfra, Slot::Use(Task::News));
        open_list(&mut ui);
        assert!(!marked(&ui).contains(&true), "the news shows no model a photo");
    }

    #[test]
    fn default_offered_without_a_list() {
        let mut ui = on_line(Provider::DeepInfra, Slot::Voice);
        let other = Chosen { name: "example/Voice-1".into(), ..Chosen::standard(Slot::Voice) };
        ui.models.choices.choose(Slot::Voice, other);
        let _ = ui.open(0);
        let request = ui.models_request().expect("a fetch");
        assert!(ui.set_models(request, Err(Fault::Offline("asleep".into()))));
        assert_eq!(lines(&ui).iter().map(|line| line.0.as_str()).collect::<Vec<_>>(), ["KOKORO-82M", "VOICE-1"]);
        assert_eq!(ui.models.grid.selection, 1, "on the one chosen");
    }

    #[test]
    fn withdrawn_model_told_until_its_list_is_opened() {
        let mut ui = on_line(Provider::DeepInfra, CHAT);
        let price = Price::Tokens(TokenPrice { input: 300_000, cached: 60_000, output: 900_000 });
        let gone = Chosen { name: "inclusionAI/Ling-3.0-flash".into(), price, ..Chosen::standard(CHAT) };
        ui.models.choices.choose(CHAT, gone);
        let _ = ui.reach(&|content| content.slot() == Some(Slot::Voice), false, 0);
        open_list(&mut ui);
        assert_eq!(
            word(&ui, CHAT),
            "NOW LING-3.3-FLASH, WITHDRAWN: LING-3.0-FLASH",
            "any slot's list tells of them all, and what does the work now"
        );
        ui.go_back(0);
        let _ = ui.reach(&|content| content.slot() == Some(CHAT), false, 0);
        open_list(&mut ui);
        assert_eq!(word(&ui, CHAT), "LING-3.3-FLASH");
        assert_eq!(ui.take_changed_choices().expect("kept").withdrawn(CHAT), None, "and once is enough");
    }

    #[test]
    fn prices_told_well() {
        assert_eq!(
            [0, 1, 200, 1_500, 8_000, 15_000, 98_000, 294_000, 999_999, 2_200_000, 1_000_000_000_000_000]
                .map(price_text),
            [
                "FREE",
                "$0.000001",
                "$0.0002",
                "$0.0015",
                "$0.008",
                "$0.015",
                "$0.10",
                "$0.29",
                "$1.00",
                "$2.20",
                "$1000000000.00"
            ]
        );
        let of = |slot| cost_text(Chosen::standard(slot).price);
        assert_eq!(
            [Slot::Transcription, Slot::Picture].map(of),
            ["$0.0002 A MINUTE", "$0.015 A PICTURE"],
            "a price that small is not told as nothing"
        );
        let most = cost_text(Price::Second(u64::MAX));
        assert!(most.len() < 40, "{most}");
        assert_eq!(cost_text(Price::Tokens(TokenPrice::default())), FREE);
    }

    #[test]
    fn list_fetched_while_it_is_open() {
        let mut ui = ui();
        assert_eq!(ui.models_request(), None);
        ui.open_models(Slot::Voice);
        let first = ui.models_request().expect("an open list is fetched");
        assert!(!ui.set_models(first.wrapping_add(1), Ok(Catalog::default())), "another fetch's list is nobody's");
        assert!(ui.set_models(first, Err(Fault::Limit)));
        assert_eq!(ui.models_request(), None, "one that failed is not asked for again and again");
        ui.open_models(Slot::Voice);
        assert_ne!(ui.models_request(), Some(first), "and opened again it is");
    }

    #[test]
    fn withdrawn_model_kept_once() {
        let (mut ui, slot) = (ui(), Slot::Voice);
        let gone = Chosen { name: "example/Gone-1".into(), ..Chosen::standard(slot) };
        let mut kept = Choices::default();
        kept.choose(slot, gone);
        let _ = ui.recall_choices(kept);
        assert_eq!(ui.take_changed_choices(), None, "what an earlier run kept is kept already");
        let _ = ui.withdraw_model(slot, "example/Other-1");
        assert_eq!(ui.take_changed_choices(), None, "a model the slot has no more is let go already");
        let _ = ui.withdraw_model(slot, "example/Gone-1");
        let changed = ui.take_changed_choices().expect("the change is to be kept");
        assert_eq!((changed.chosen(slot), changed.withdrawn(slot)), (Chosen::standard(slot), Some("example/Gone-1")));
        assert_eq!(ui.take_changed_choices(), None, "once");
        assert_eq!(word(&ui, slot), "NOW KOKORO-82M, WITHDRAWN: GONE-1");
    }

    #[test]
    fn default_never_withdrawn_for_itself() {
        let mut ui = ui();
        let _ = ui.recall_choices(Choices::default());
        for slot in Slot::ALL {
            assert!(!ui.withdraw_model(slot, &Chosen::standard(slot).name), "{slot:?}");
        }
        assert_eq!(ui.take_changed_choices(), None);
    }
}
