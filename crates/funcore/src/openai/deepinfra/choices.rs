//! The models the owner has chosen of DeepInfra's, each kept with its price, so that no job waits for the list; and the defaults.

use super::price::{Price, TokenPrice};
use crate::openai::models::{Effort, Task};
use alloc::format;
use alloc::string::String;

/// The choices' file, in the interface's directory beside the settings.
pub const FILE: &str = "deepinfra_models";
const SLOTS: usize = Task::ALL.len() + 3;
const TRANSCRIPTION: &str = "transcription";
const PICTURE: &str = "picture";
const VOICE: &str = "voice";
// What a line begins with that names a model withdrawn, which its slot was set to.
const WITHDRAWN: &str = "withdrawn";
const SEES_PHOTOS: &str = "photos";
const REASONS: &str = "reasons";
const CAN_SKIP_REASONING: &str = "skips";

/// What a model of DeepInfra's is chosen for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Use(Task),
    Transcription,
    // The pictures of words alone and the photos redrawn.
    Picture,
    Voice,
}

impl Slot {
    pub(crate) const ALL: [Slot; SLOTS] = [
        Slot::Use(Task::Chat),
        Slot::Use(Task::Recollect),
        Slot::Use(Task::Summary),
        Slot::Use(Task::News),
        Slot::Use(Task::Auto),
        Slot::Use(Task::Web),
        Slot::Use(Task::Bell),
        Slot::Use(Task::Rundowns),
        Slot::Transcription,
        Slot::Picture,
        Slot::Voice,
    ];

    const fn index(self) -> usize {
        match self {
            Slot::Use(task) => task as usize,
            Slot::Transcription => Task::ALL.len(),
            Slot::Picture => Task::ALL.len() + 1,
            Slot::Voice => Task::ALL.len() + 2,
        }
    }

    const fn to_word(self) -> &'static str {
        match self {
            Slot::Use(task) => task.to_word(),
            Slot::Transcription => TRANSCRIPTION,
            Slot::Picture => PICTURE,
            Slot::Voice => VOICE,
        }
    }

    fn parse(word: &str) -> Option<Slot> {
        Slot::ALL.into_iter().find(|slot| slot.to_word() == word)
    }

    // True for a price of the kind the slot's work is booked by.
    const fn is_paid_by(self, price: Price) -> bool {
        matches!(
            (self, price),
            (Slot::Use(_), Price::Tokens(_))
                | (Slot::Transcription, Price::Second(_))
                | (Slot::Picture, Price::Image(_))
                | (Slot::Voice, Price::Character(_))
        )
    }
}

/// What a language model can do.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Traits {
    pub(crate) sees_photos: bool,
    pub(crate) reasons: bool,
    pub(crate) can_skip_reasoning: bool,
}

/// A model with what its work costs and what it can do; `context` is the tokens it holds, 0 for one of no language.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Chosen {
    pub name: String,
    pub price: Price,
    pub context: u32,
    pub traits: Traits,
}

impl Chosen {
    // The model of a slot the owner has chosen none for.
    pub(crate) fn standard(slot: Slot) -> Chosen {
        let (name, price) = match slot {
            Slot::Use(_) => {
                let price = TokenPrice { input: 98_000, cached: 2_940, output: 294_000 };
                return Chosen {
                    name: "deepseek-ai/DeepSeek-V4.1-Flash-1214".into(),
                    price: Price::Tokens(price),
                    context: 1_048_576,
                    traits: Traits { sees_photos: true, reasons: true, can_skip_reasoning: true },
                };
            }
            Slot::Transcription => ("Qwen/Qwen3-ASR-0.6B", Price::Second(3_330_000)),
            Slot::Picture => ("black-forest-labs/FLUX-2-klein-9b", Price::Image(15_000_000_000)),
            Slot::Voice => ("hexgrad/Kokoro-82M", Price::Character(990_000)),
        };
        Chosen { name: name.into(), price, context: 0, traits: Traits::default() }
    }

    /// The effort the model is asked for where the use is set to `asked`: none for a model that does not reason, and the least for one that cannot do without.
    pub(crate) const fn effort(&self, asked: Effort) -> Option<Effort> {
        match asked {
            _ if !self.traits.reasons => None,
            Effort::None if !self.traits.can_skip_reasoning => Some(Effort::Low),
            _ => Some(asked),
        }
    }

    pub(super) fn to_words(&self) -> String {
        let Traits { sees_photos, reasons, can_skip_reasoning } = self.traits;
        let flags = [(sees_photos, SEES_PHOTOS), (reasons, REASONS), (can_skip_reasoning, CAN_SKIP_REASONING)];
        let head = format!("{} {} {}", self.name, self.price.to_words(), self.context);
        flags.iter().filter(|(is_set, _)| *is_set).fold(head, |line, (_, flag)| line + " " + flag)
    }

    pub(super) fn take<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<Chosen> {
        let name = words.next()?.into();
        let price = Price::take(words)?;
        let context = words.next()?.parse().ok()?;
        let mut traits = Traits::default();
        for word in words {
            match word {
                SEES_PHOTOS => traits.sees_photos = true,
                REASONS => traits.reasons = true,
                CAN_SKIP_REASONING => traits.can_skip_reasoning = true,
                _ => return None,
            }
        }
        Some(Chosen { name, price, context, traits })
    }
}

/// The model chosen for each slot, and the one it was set to before the service withdrew that, until the owner has been told.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Choices {
    kept: [Option<Chosen>; SLOTS],
    withdrawn: [Option<String>; SLOTS],
}

impl Choices {
    /// The owner's model for the slot, or the default.
    pub fn chosen(&self, slot: Slot) -> Chosen {
        self.kept[slot.index()].clone().unwrap_or_else(|| Chosen::standard(slot))
    }

    /// Takes the owner's model for the slot, who then has seen what was withdrawn.
    pub fn choose(&mut self, slot: Slot, chosen: Chosen) {
        self.kept[slot.index()] = Some(chosen);
        self.withdrawn[slot.index()] = None;
    }

    // Takes what the list tells anew of the slot's model, of which nobody need be told.
    pub(super) fn reprice(&mut self, slot: Slot, listed: Chosen) {
        self.kept[slot.index()] = Some(listed);
    }

    /// Lets the slot's model go, which the service has no more, for `next` or else the default.
    pub(crate) fn withdraw(&mut self, slot: Slot, next: Option<Chosen>) {
        self.withdrawn[slot.index()] = Some(self.chosen(slot).name);
        self.kept[slot.index()] = next;
    }

    /// The model the service withdrew from the slot, where the owner has not been told.
    pub(crate) fn withdrawn(&self, slot: Slot) -> Option<&str> {
        self.withdrawn[slot.index()].as_deref()
    }

    /// Takes the model the service withdrew from the slot, of which the owner is told once.
    pub(crate) fn take_withdrawn(&mut self, slot: Slot) -> Option<String> {
        self.withdrawn[slot.index()].take()
    }

    /// The choices of a file's text, a line it cannot read skipped.
    pub fn parse(file: &str) -> Choices {
        let mut choices = Choices::default();
        for line in file.lines() {
            let mut words = line.split_whitespace();
            match words.next() {
                Some(WITHDRAWN) => {
                    if let Some(slot) = words.next().and_then(Slot::parse) {
                        choices.withdrawn[slot.index()] = words.next().map(String::from);
                    }
                }
                word => {
                    let slot = word.and_then(Slot::parse);
                    let entry = slot.and_then(|slot| Some((slot, Chosen::take(&mut words)?)));
                    if let Some((slot, chosen)) = entry.filter(|(slot, chosen)| slot.is_paid_by(chosen.price)) {
                        choices.kept[slot.index()] = Some(chosen);
                    }
                }
            }
        }
        choices
    }

    /// The log line of the choices as an earlier run kept them.
    pub fn to_read_line(&self) -> String {
        format!("deepinfra: {}", self.to_count())
    }

    /// The log line of the choices kept.
    pub fn to_kept_line(&self) -> String {
        format!("deepinfra: {}, kept", self.to_count())
    }

    fn to_count(&self) -> String {
        format!("{} of {SLOTS} models are of the owner's choice", self.kept.iter().flatten().count())
    }

    /// The text of the choices' file: a line for each slot with a model of the owner's, and one for each model withdrawn.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for slot in Slot::ALL {
            if let Some(chosen) = &self.kept[slot.index()] {
                text += &format!("{} {}\n", slot.to_word(), chosen.to_words());
            }
            if let Some(name) = self.withdrawn(slot) {
                text += &format!("{WITHDRAWN} {} {name}\n", slot.to_word());
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> Chosen {
        Chosen {
            name: "example/Small-1".into(),
            price: Price::Tokens(TokenPrice { input: 10, cached: 1, output: 20 }),
            context: 128_000,
            traits: Traits { reasons: true, ..Traits::default() },
        }
    }

    #[test]
    fn defaults_until_chosen() {
        let choices = Choices::default();
        assert_eq!(
            [Slot::Use(Task::Web), Slot::Transcription, Slot::Picture, Slot::Voice]
                .map(|slot| choices.chosen(slot).name),
            [
                "deepseek-ai/DeepSeek-V4.1-Flash-1214",
                "Qwen/Qwen3-ASR-0.6B",
                "black-forest-labs/FLUX-2-klein-9b",
                "hexgrad/Kokoro-82M"
            ]
        );
        for (at, slot) in Slot::ALL.into_iter().enumerate() {
            assert_eq!((slot.index(), Slot::parse(slot.to_word())), (at, Some(slot)));
            assert!(slot.is_paid_by(choices.chosen(slot).price), "{slot:?}");
        }
        assert_eq!(choices.to_text(), "", "what nobody chose is not kept, so that a better default reaches it");
    }

    #[test]
    fn choices_survive_their_file() {
        let mut choices = Choices::default();
        choices.choose(Slot::Use(Task::Chat), small());
        choices.choose(Slot::Voice, Chosen { price: Price::Character(0), ..Chosen::standard(Slot::Voice) });
        choices.choose(Slot::Picture, Chosen::standard(Slot::Picture));
        choices.choose(Slot::Transcription, Chosen::standard(Slot::Transcription));
        choices.choose(Slot::Use(Task::News), Chosen::standard(Slot::Use(Task::News)));
        choices.withdraw(Slot::Picture, None);
        let text = choices.to_text();
        assert_eq!(Choices::parse(&text), choices, "{text}");
        assert_eq!(
            [choices.to_read_line(), choices.to_kept_line()],
            [
                "deepinfra: 4 of 11 models are of the owner's choice",
                "deepinfra: 4 of 11 models are of the owner's choice, kept"
            ]
        );
        assert!(text.starts_with("robot example/Small-1 tokens 10 1 20 128000 reasons\n"), "{text}");
        assert!(text.contains("\nwithdrawn picture black-forest-labs/FLUX-2-klein-9b\n"), "{text}");
    }

    #[test]
    fn broken_choice_line_gives_default() {
        let good = "news example/Small-1 tokens 10 1 20 128000 reasons";
        for broken in [
            "",
            "robot",
            "robot example/Small-1",
            "robot example/Small-1 tokens 10 1",
            "robot example/Small-1 tokens 10 1 20",
            "robot example/Small-1 tokens 10 1 -20 128000",
            "robot example/Small-1 hours 10 128000",
            "robot example/Small-1 tokens 10 1 20 128000 flies",
            "robot example/Small-1 second 10 0",
            "kitchen example/Small-1 tokens 10 1 20 128000",
            "withdrawn",
            "withdrawn kitchen example/Small-1",
        ] {
            let choices = Choices::parse(&format!("{broken}\n{good}\n"));
            assert_eq!(
                choices.chosen(Slot::Use(Task::Chat)),
                Chosen::standard(Slot::Use(Task::Chat)),
                "{broken:?}: a model whose work cannot be booked is not used"
            );
            assert_eq!(choices.chosen(Slot::Use(Task::News)), small(), "{broken:?}: the other lines stand");
        }
    }

    #[test]
    fn effort_a_model_can_take() {
        let with = |reasons, can_skip_reasoning| Chosen {
            traits: Traits { reasons, can_skip_reasoning, ..Traits::default() },
            ..small()
        };
        assert_eq!(with(false, false).effort(Effort::High), None, "a model that does not reason");
        assert_eq!(with(true, false).effort(Effort::None), Some(Effort::Low), "one that cannot do without");
        assert_eq!(with(true, true).effort(Effort::None), Some(Effort::None));
        assert_eq!(with(true, false).effort(Effort::Max), Some(Effort::Max));
    }

    #[test]
    fn withdrawn_model_told_once() {
        let (mut choices, slot) = (Choices::default(), Slot::Use(Task::Bell));
        choices.choose(slot, small());
        assert_eq!(choices.withdrawn(slot), None);
        choices.withdraw(slot, None);
        assert_eq!(choices.chosen(slot), Chosen::standard(slot), "the default takes its place");
        assert_eq!(choices.withdrawn(slot), Some("example/Small-1"));
        assert_eq!(choices.take_withdrawn(slot).as_deref(), Some("example/Small-1"));
        assert_eq!((choices.take_withdrawn(slot), choices.withdrawn(slot)), (None, None), "told once");
        choices.withdraw(slot, Some(small()));
        assert_eq!(choices.chosen(slot), small(), "a successor where there is one");
        choices.choose(slot, small());
        assert_eq!(choices.withdrawn(slot), None, "who chooses anew has seen it");
    }
}
