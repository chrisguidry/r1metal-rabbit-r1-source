use super::bar::BarWords;
use super::{Screen, View, take_changed};
use crate::domain::scene::{MODELS, model_name};
use crate::openai::deepinfra::catalog::Catalog;
use crate::openai::deepinfra::choices::{Choices, Slot};
use crate::openai::fault::Fault;
use crate::ui::Ui;
use crate::ui::grid::Grid;
use crate::ui::item::Item;
use crate::ui::view::lines::List;

const FETCHING: &str = "FETCHING";
const NO_LIST: &str = "NO LIST CAME";

// The models of DeepInfra's the owner has chosen, and the list a slot's is chosen from.
pub(crate) struct Models {
    choices: Choices,
    is_changed: bool,
    slot: Slot,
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
        self.screen == Some(Screen::Models)
    }

    /// The choices to keep, where they changed since they were last taken, once what an earlier run kept is read.
    pub fn take_changed_choices(&mut self) -> Option<Choices> {
        let is_settled = self.are_settled();
        take_changed(&self.models.choices, &mut self.models.is_changed, is_settled)
    }

    /// Lets the model of that name go, which the service has no more, where the slot still has it; true if the screen changed.
    #[must_use]
    pub fn withdraw_model(&mut self, slot: Slot, name: &str) -> bool {
        if self.models.choices.chosen(slot).name != name {
            return false;
        }
        self.models.choices.withdraw(slot, None);
        self.models.is_changed = true;
        self.screen == Some(Screen::Models)
    }

    /// Opens the list a slot's model is chosen from, and has it fetched.
    pub fn open_models(&mut self, slot: Slot) {
        self.models.slot = slot;
        (self.models.fetching, self.models.is_fetching) = (self.models.fetching.wrapping_add(1), true);
        self.show_lines(List::Models, 0, None);
        self.screen = Some(Screen::Models);
    }

    /// The number of the fetch of the models' list to run.
    pub fn models_request(&self) -> Option<u32> {
        let is_wanted = self.is_awake() && self.screen == Some(Screen::Models) && self.models.is_fetching;
        is_wanted.then_some(self.models.fetching)
    }

    /// Takes the list a fetch brought; true if the screen changed.
    #[must_use]
    pub fn set_models(&mut self, fetching: u32, fetched: Result<Catalog, Fault>) -> bool {
        if self.models_request() != Some(fetching) {
            return false;
        }
        (self.models.is_fetching, self.models.has_list) = (false, fetched.is_ok());
        true
    }

    // No model stands in the list yet.
    pub(crate) fn models_item(&self, _: usize) -> Option<Item> {
        None
    }

    pub(super) fn pick_model(&mut self) {
        self.swing_line();
    }

    pub(super) fn view_models(&self) -> View<'_> {
        let has_failed = !self.models.is_fetching && !self.models.has_list;
        let words = BarWords {
            status: self.models.is_fetching.then_some(FETCHING),
            subject: Some(if has_failed { NO_LIST } else { model_name(self.models.slot) }),
            ..BarWords::default()
        };
        View::Lines { list: List::Models, name: MODELS, words }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::pixel::PixelFormat;
    use crate::openai::deepinfra::choices::Chosen;
    use alloc::vec::Vec;

    fn ui() -> Ui {
        Ui::new(240, 282, PixelFormat::XRGB8888, Vec::new())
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
    }
}
