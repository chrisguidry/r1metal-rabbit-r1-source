//! The live list of DeepInfra's models, as the device keeps it: what of it may be chosen for each kind of work, at which price, and what became of a model withdrawn.

use super::choices::{Choices, Chosen, Slot, Traits};
use super::price::{Price, TokenPrice, from_cents};
use crate::base::json::{is_array, items, number_at, text_at, unescape, value_at};
use crate::base::time::SECONDS_PER_DAY;
use crate::codec::http::{OK, USER_AGENT};
use crate::openai::fault::Fault;
use crate::openai::refusal::is_temporary;
use crate::openai::request::JSON;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The kept list's file, in `storage::OPENAI`.
pub const FILE: &str = "deepinfra_list";
/// The headers of the request for the list, which goes with no key.
pub const HEADERS: [(&str, &str); 2] = [("User-Agent", USER_AGENT), ("Accept", JSON)];
const FETCHED: &str = "fetched";
const REPLACED: &str = "replaced";
const FEATURED: &str = "featured";
const PLAIN: &str = "plain";
// The longest of the names DeepInfra lists has 51 characters.
const NAME_BYTES: usize = 96;
// The most models of all kinds and the most withdrawn ones that are kept: several times those listed.
const MOST_LISTED: usize = 512;
const MOST_REPLACED: usize = 1024;
// The most tokens a model is taken to hold, so that no number told breaks what is reckoned of it.
const MOST_CONTEXT: u32 = 100_000_000;
// With less a language model has no room for the conversation beside the instructions and the tools.
const LEAST_CONTEXT: u32 = 100_000;
// How often a model's successor may be withdrawn itself before nobody is looked for further.
const MOST_SUCCESSORS: usize = 3;

// What names begin with that are not offered, though of a kind that is.
const LEFT_OUT: [&str; 9] = [
    // Answers 500 to every recording in m4a.
    "mistralai/Voxtral-",
    // Tells who spoke, not what was said.
    "nvidia/Nemotron-3-Diarization",
    // Fails three clips of ten, and long ones.
    "nvidia/NVIDIA-Nemotron-3.5-Transcribe-30B-A4B",
    // Answers with no sound.
    "canopylabs/orpheus-3b-0.1-ft",
    // Answers with no sound.
    "Qwen/Qwen3-TTS-VoiceDesign",
    // Wants a voice described.
    "XiaomiMiMo/MiMo-V2.5-tts-voicedesign",
    // Wants a voice to copy.
    "XiaomiMiMo/MiMo-V2.5-tts-voiceclone",
    // Takes 11 to 30 seconds to begin, and loses words.
    "sesame/csm-1b",
    // Takes 71 seconds.
    "ByteDance/Seedream-5.0-Pro",
];
// The models that draw of words, redraw a photo and answer in baseline JPEG; no tag of the list tells them from those that cut out a background.
const PICTURES: [&str; 7] = [
    "black-forest-labs/FLUX-2-klein-9b",
    "black-forest-labs/FLUX-2-pro",
    "black-forest-labs/FLUX-2-max",
    "black-forest-labs/FLUX-1.1-pro",
    "ByteDance/Seedream-4",
    "PrunaAI/p-image",
    "PrunaAI/p-image-2",
];

/// The lists a model may stand in, one a kind of work.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListKind {
    // The conversation and everything written.
    Text,
    Transcription,
    Picture,
    Voice,
}

impl ListKind {
    const ALL: [ListKind; 4] = [ListKind::Text, ListKind::Transcription, ListKind::Picture, ListKind::Voice];

    // The list a slot's model is chosen from.
    pub(crate) const fn of(slot: Slot) -> ListKind {
        match slot {
            Slot::Use(_) => ListKind::Text,
            Slot::Transcription => ListKind::Transcription,
            Slot::Picture => ListKind::Picture,
            Slot::Voice => ListKind::Voice,
        }
    }

    // The word the kept list has for it.
    const fn to_word(self) -> &'static str {
        match self {
            ListKind::Text => "text",
            ListKind::Transcription => "transcription",
            ListKind::Picture => "picture",
            ListKind::Voice => "voice",
        }
    }

    // DeepInfra's own word for the kind, and for how such a model is paid.
    const fn to_types(self) -> (&'static str, &'static str) {
        match self {
            ListKind::Text => ("text-generation", "tokens"),
            ListKind::Transcription => ("automatic-speech-recognition", "input_length"),
            ListKind::Picture => ("text-to-image", "image_units"),
            ListKind::Voice => ("text-to-speech", "input_character_length"),
        }
    }

    // The kind whose word `to_word` gives.
    fn find(word: &str, to_word: impl Fn(ListKind) -> &'static str) -> Option<ListKind> {
        ListKind::ALL.into_iter().find(|kind| to_word(*kind) == word)
    }

    const fn is_paid_by(self, price: Price) -> bool {
        matches!(
            (self, price),
            (ListKind::Text, Price::Tokens(_))
                | (ListKind::Transcription, Price::Second(_))
                | (ListKind::Picture, Price::Image(_))
                | (ListKind::Voice, Price::Character(_))
        )
    }
}

/// A model on offer; `is_featured` where DeepInfra puts it forward.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Listed {
    pub chosen: Chosen,
    pub(super) is_featured: bool,
}

/// The models on offer, `fetched` in seconds of UTC, and each model withdrawn with the one in its place.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Catalog {
    pub(super) fetched: u64,
    pub listed: Vec<(ListKind, Listed)>,
    pub(super) replaced: Vec<(String, String)>,
}

// True for a name that is one word of a file's line and plain letters on a screen.
fn is_name(name: &str) -> bool {
    let is_character = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'-' | b'_' | b':');
    (1..=NAME_BYTES).contains(&name.len())
        && name.bytes().all(is_character)
        && name.bytes().any(|byte| byte.is_ascii_alphanumeric())
}

fn name_at(entry: &str, path: &[&str]) -> Option<String> {
    text_at(entry, path).map(unescape).filter(|name| is_name(name))
}

// True where the member says something: not where it is missing, null, false or zero.
fn is_told(entry: &str, path: &[&str]) -> bool {
    !matches!(value_at(entry, path), None | Some("null" | "false" | "0" | "\"\""))
}

fn is_tagged(entry: &str, tag: &str) -> bool {
    items(entry, &["tags"]).any(|item| item.strip_prefix('"').and_then(|item| item.strip_suffix('"')) == Some(tag))
}

fn price_at(entry: &str, name: &str) -> Option<u64> {
    from_cents(number_at(entry, &["pricing", name])?)
}

// The price of a model of that kind; none where the ledger could not count what it costs.
fn parse_price(kind: ListKind, entry: &str) -> Option<Price> {
    if text_at(entry, &["pricing", "type"]) != Some(kind.to_types().1) {
        return None;
    }
    match kind {
        // Told in words or a table, the price climbs with what goes in, and the numbers beside them are its lowest.
        ListKind::Text if is_told(entry, &["pricing", "full"]) || is_told(entry, &["pricing", "table"]) => None,
        ListKind::Text => Some(Price::Tokens(TokenPrice::from_share(
            price_at(entry, "cents_per_input_token")?,
            number_at(entry, &["pricing", "rate_per_input_token_cached"]),
            price_at(entry, "cents_per_output_token")?,
        ))),
        ListKind::Transcription => price_at(entry, "cents_per_input_sec").map(Price::Second),
        ListKind::Picture => price_at(entry, "cents_per_image_unit").map(Price::Image),
        ListKind::Voice => price_at(entry, "cents_per_input_chars").map(Price::Character),
    }
}

// What a price is made of, one of a single part with zeros for the others.
const fn to_parts(price: Price) -> [u64; 3] {
    match price {
        Price::Tokens(TokenPrice { input, cached, output }) => [input, cached, output],
        Price::Second(each) | Price::Character(each) | Price::Image(each) => [each, 0, 0],
    }
}

// True where no part of a price is higher than that of another of its kind.
fn is_within(price: Price, held: Price) -> bool {
    to_parts(price).into_iter().zip(to_parts(held)).all(|(part, held)| part <= held)
}

// True for a model of a kind that is listed again at a higher price, its parts taken together.
fn is_dearer(model: &Listed, other: &Listed) -> bool {
    let sum = |listed: &Listed| to_parts(listed.chosen.price).into_iter().fold(0, u64::saturating_add);
    sum(model) > sum(other)
}

// True for a model that can do the work of its kind here.
fn is_offered(kind: ListKind, name: &str, entry: &str) -> bool {
    let is_able = match kind {
        // The browser and the request for rundowns search the web by a tool, as the conversation does.
        ListKind::Text => is_tagged(entry, "tools"),
        // Such a model listens on a socket alone.
        ListKind::Transcription => !is_tagged(entry, "realtime"),
        ListKind::Picture => PICTURES.contains(&name),
        ListKind::Voice => true,
    };
    is_able && !LEFT_OUT.iter().any(|start| name.starts_with(start))
}

fn parse_listed(entry: &str) -> Option<(ListKind, Listed)> {
    let kind = ListKind::find(text_at(entry, &["type"])?, |kind| kind.to_types().0)?;
    let name = name_at(entry, &["model_name"]).filter(|name| is_offered(kind, name, entry))?;
    let price = parse_price(kind, entry)?;
    let (context, traits) = match kind {
        ListKind::Text => {
            let context = number_at::<u32>(entry, &["max_tokens"]).filter(|tokens| *tokens >= LEAST_CONTEXT)?;
            let traits = Traits {
                sees_photos: is_tagged(entry, "multimodal"),
                reasons: is_tagged(entry, "reasoning"),
                can_skip_reasoning: is_tagged(entry, "can-disable-reasoning"),
            };
            (context.min(MOST_CONTEXT), traits)
        }
        ListKind::Transcription | ListKind::Picture | ListKind::Voice => (0, Traits::default()),
    };
    Some((kind, Listed { chosen: Chosen { name, price, context, traits }, is_featured: is_tagged(entry, FEATURED) }))
}

impl Chosen {
    // Who made the model, as the part of its name before the slash tells; empty for a name of one part.
    pub(crate) fn maker(&self) -> &str {
        self.name.split_once('/').map_or("", |(maker, _)| maker)
    }

    pub(crate) fn short_name(&self) -> &str {
        short_name(&self.name)
    }
}

// A model's name without its maker's.
pub(crate) fn short_name(name: &str) -> &str {
    name.split_once('/').map_or(name, |(_, name)| name)
}

impl Catalog {
    /// The list of an answer of that status, which came at `now`.
    pub fn from_answer(status: u16, body: &[u8], now: u64) -> Result<Catalog, Fault> {
        let no_list = || Fault::Temporary(format!("status {status}, no list of models in {} bytes", body.len()));
        if status != OK {
            return Err(if is_temporary(status) {
                no_list()
            } else {
                Fault::Refused(format!("status {status} for the list of models"))
            });
        }
        core::str::from_utf8(body).ok().and_then(|text| Catalog::parse(text, now)).ok_or_else(no_list)
    }

    // The models of DeepInfra's own list that may be chosen, those put forward first, then by their makers and names, one listed twice once at its dearer price; none for a text that is not one whole list, as one cut short would tell of models gone, or that offers no model at all.
    fn parse(json: &str, now: u64) -> Option<Catalog> {
        if !is_array(json) {
            return None;
        }
        let mut catalog = Catalog { fetched: now, ..Catalog::default() };
        for entry in items(json, &[]) {
            if is_told(entry, &["private"]) {
                continue;
            }
            if is_told(entry, &["deprecated"]) {
                let pair = name_at(entry, &["model_name"]).zip(name_at(entry, &["replaced_by"]));
                catalog.replaced.extend(pair.filter(|_| catalog.replaced.len() < MOST_REPLACED));
            } else if let Some((kind, model)) = parse_listed(entry) {
                catalog.add(kind, model);
            }
        }
        let to_key = |name: &str| name.to_ascii_lowercase();
        catalog.listed.sort_by_cached_key(|(_, Listed { chosen, is_featured })| (!is_featured, to_key(&chosen.name)));
        Some(catalog).filter(|catalog| !catalog.listed.is_empty())
    }

    fn add(&mut self, kind: ListKind, model: Listed) {
        let is_same = |(of, other): &&mut (ListKind, Listed)| *of == kind && other.chosen.name == model.chosen.name;
        let has_room = self.listed.len() < MOST_LISTED;
        match self.listed.iter_mut().find(is_same) {
            Some((_, other)) if is_dearer(&model, other) => *other = model,
            None if has_room => self.listed.push((kind, model)),
            _ => {}
        }
    }

    /// The kept list's text: when it came, a line for each model on offer and one for each withdrawn.
    pub fn to_text(&self) -> String {
        let mut text = format!("{FETCHED} {}\n", self.fetched);
        for (kind, Listed { chosen, is_featured }) in &self.listed {
            let standing = if *is_featured { FEATURED } else { PLAIN };
            text += &format!("{} {standing} {}\n", kind.to_word(), chosen.to_words());
        }
        for (name, successor) in &self.replaced {
            text += &format!("{REPLACED} {name} {successor}\n");
        }
        text
    }

    /// The list of a kept text, a line it cannot read skipped; none where the text does not tell when it came.
    pub fn parse_kept(text: &str) -> Option<Catalog> {
        let (first, rest) = text.split_once('\n')?;
        let fetched = first.strip_prefix(FETCHED)?.trim().parse().ok()?;
        let mut catalog = Catalog { fetched, ..Catalog::default() };
        for line in rest.lines() {
            let mut words = line.split_whitespace();
            let Some(word) = words.next() else { continue };
            if word == REPLACED {
                catalog.replaced.extend(words.next().zip(words.next()).map(|(name, next)| (name.into(), next.into())));
                continue;
            }
            let is_featured = words.next() == Some(FEATURED);
            let listed = ListKind::find(word, ListKind::to_word).zip(Chosen::take(&mut words));
            let listed = listed.filter(|(kind, chosen)| kind.is_paid_by(chosen.price));
            catalog.listed.extend(listed.map(|(kind, chosen)| (kind, Listed { chosen, is_featured })));
        }
        Some(catalog)
    }

    /// True for a list to be fetched anew at `now`: one over a day old, or from a time that is yet to come.
    pub fn is_old(&self, now: u64) -> bool {
        now.checked_sub(self.fetched).is_none_or(|age| age > SECONDS_PER_DAY)
    }

    /// The log line of a list fetched.
    pub fn to_log_line(&self) -> String {
        format!("deepinfra: {} models on offer, {} withdrawn for another", self.listed.len(), self.replaced.len())
    }

    // The models of that kind on offer, in the order they are shown.
    pub(crate) fn of(&self, kind: ListKind) -> impl Iterator<Item = &Listed> {
        self.listed.iter().filter(move |(of, _)| *of == kind).map(|(_, listed)| listed)
    }

    fn find(&self, kind: ListKind, name: &str) -> Option<&Chosen> {
        self.of(kind).map(|listed| &listed.chosen).find(|chosen| chosen.name == name)
    }

    // The first model on offer in the line of those that took each other's place, from the one of that name on.
    fn successor(&self, kind: ListKind, name: &str) -> Option<&Chosen> {
        let mut name = name;
        for _ in 0..MOST_SUCCESSORS {
            name = &self.replaced.iter().find(|(gone, _)| gone == name)?.1;
            if let Some(chosen) = self.find(kind, name) {
                return Some(chosen);
            }
        }
        None
    }
}

// Has the choices follow the list: a model still on offer takes its price and what it can do, one withdrawn goes for its successor, where no part of that costs more than the owner agreed to, or the default; true where a choice changed.
pub(crate) fn refresh(choices: &mut Choices, catalog: &Catalog) -> bool {
    let mut has_changed = false;
    for slot in Slot::ALL {
        let (kind, chosen) = (ListKind::of(slot), choices.chosen(slot));
        // A list without a single model of a kind says nothing of those chosen.
        if catalog.of(kind).next().is_none() {
            continue;
        }
        let successor =
            catalog.successor(kind, &chosen.name).filter(|successor| is_within(successor.price, chosen.price));
        match (catalog.find(kind, &chosen.name), successor) {
            (Some(listed), _) if *listed == chosen => continue,
            (Some(listed), _) => choices.reprice(slot, listed.clone()),
            // There is nothing to put in the default's place.
            (None, None) if chosen.name == Chosen::standard(slot).name => continue,
            (None, successor) => choices.withdraw(slot, successor.cloned()),
        }
        has_changed = true;
    }
    has_changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::models::Task;

    // Entries of DeepInfra's list of 28 December 2026, without what is not read.
    const LIST: &str = include_str!("../../../assets/openai/deepinfra-list.json");
    const NOW: u64 = 1_798_500_000;
    const CHAT: Slot = Slot::Use(Task::Chat);

    fn catalog() -> Catalog {
        Catalog::parse(LIST, NOW).expect("a list")
    }

    fn names(catalog: &Catalog, kind: ListKind) -> Vec<&str> {
        catalog.of(kind).map(|listed| listed.chosen.name.as_str()).collect()
    }

    // The list of one entry, with the words between its braces.
    fn listed(entry: &str) -> Option<Listed> {
        Catalog::parse(&format!("[{{{entry}}}]"), NOW).map(|catalog| catalog.listed[0].1.clone())
    }

    fn voice(name: &str, cents: &str) -> String {
        format!(
            r#""model_name": "{name}", "type": "text-to-speech", "tags": [], "deprecated": null, "private": 0, "pricing": {{"type": "input_character_length", "cents_per_input_chars": {cents}}}"#
        )
    }

    fn text(name: &str, pricing: &str, more: &str) -> String {
        format!(
            r#""model_name": "{name}", "type": "text-generation", "tags": ["tools"], "max_tokens": 128000, "pricing": {{"type": "tokens", {pricing}}}{more}"#
        )
    }

    const PRICED: &str = r#""full": null, "cents_per_input_token": 1e-05, "cents_per_output_token": 2e-05"#;

    // A list whose first model is withdrawn for the second, which costs so many cents a character.
    fn succeeded(gone: &str, next: &str, cents: &str) -> Catalog {
        let gone = format!(r#"{{"model_name": "{gone}", "deprecated": 1, "replaced_by": "{next}"}}"#);
        Catalog::parse(&format!("[{gone}, {{{}}}]", voice(next, cents)), NOW).expect("a list")
    }

    fn with_choice(slot: Slot, name: &str) -> Choices {
        let mut choices = Choices::default();
        choices.choose(slot, Chosen { name: name.into(), ..Chosen::standard(slot) });
        choices
    }

    #[test]
    fn list_of_each_kind() {
        let catalog = catalog();
        assert_eq!(
            names(&catalog, ListKind::Text),
            [
                "deepseek-ai/DeepSeek-V4.1-Flash-1214",
                "nvidia/NVIDIA-Nemotron-3-Ultra-550B-A55B",
                "deepseek-ai/DeepSeek-V4-Pro",
                "inclusionAI/Ling-3.3-flash"
            ],
            "those put forward first, then by their makers, whatever the case of their names"
        );
        assert_eq!(names(&catalog, ListKind::Transcription), ["openai/whisper-large-v3", "Qwen/Qwen3-ASR-0.6B"]);
        assert_eq!(
            names(&catalog, ListKind::Voice),
            ["Qwen/Qwen3-TTS", "hexgrad/Kokoro-82M", "XiaomiMiMo/MiMo-V2.5-tts"]
        );
        assert_eq!(
            names(&catalog, ListKind::Picture),
            ["black-forest-labs/FLUX-2-klein-9b", "PrunaAI/p-image-2"],
            "neither a new model, nor one that is to be withdrawn"
        );
        assert_eq!(catalog.fetched, NOW);
    }

    #[test]
    fn defaults_on_offer_as_built() {
        let catalog = catalog();
        for slot in Slot::ALL {
            let standard = Chosen::standard(slot);
            assert_eq!(catalog.find(ListKind::of(slot), &standard.name), Some(&standard), "{slot:?}");
        }
        let mut choices = Choices::default();
        assert!(!refresh(&mut choices, &catalog) && choices == Choices::default(), "so nothing is kept of them");
    }

    #[test]
    fn prices_from_cents() {
        let catalog = catalog();
        let price = |kind, name| catalog.find(kind, name).map(|chosen| chosen.price);
        assert_eq!(
            price(ListKind::Text, "nvidia/NVIDIA-Nemotron-3-Ultra-550B-A55B"),
            Some(Price::Tokens(TokenPrice { input: 500_000, cached: 100_000, output: 2_200_000 })),
            "fifty cents a million, a fifth of that from the cache"
        );
        assert_eq!(price(ListKind::Transcription, "openai/whisper-large-v3"), Some(Price::Second(7_500_000)));
        assert_eq!(price(ListKind::Picture, "PrunaAI/p-image-2"), Some(Price::Image(8_000_000_000)));
        assert_eq!(price(ListKind::Voice, "Qwen/Qwen3-TTS"), Some(Price::Character(20_000_000)));
        let uncached = listed(&text("a/b", PRICED, "")).expect("a model with no price of its cache");
        assert_eq!(
            uncached.chosen.price,
            Price::Tokens(TokenPrice { input: 100_000, cached: 100_000, output: 200_000 }),
            "what comes of the cache costs as what goes in"
        );
    }

    #[test]
    fn traits_by_tags() {
        let catalog = catalog();
        let traits = |name| catalog.find(ListKind::Text, name).map(|chosen| (chosen.context, chosen.traits));
        assert_eq!(
            traits("nvidia/NVIDIA-Nemotron-3-Ultra-550B-A55B"),
            Some((262_144, Traits { reasons: true, ..Traits::default() }))
        );
        assert_eq!(
            traits("deepseek-ai/DeepSeek-V4-Pro"),
            Some((1_048_576, Traits { reasons: true, can_skip_reasoning: true, sees_photos: false }))
        );
    }

    #[test]
    fn tiered_price_left_out() {
        assert!(LIST.contains("Qwen/Qwen3.7-Max"), "it is in the list");
        assert!(!names(&catalog(), ListKind::Text).contains(&"Qwen/Qwen3.7-Max"), "the ledger would book too little");
        let tiered = PRICED.replace("null", r#""$1 up to 32K, $2 past it""#);
        assert_eq!(listed(&text("a/b", &tiered, "")), None);
        assert!(listed(&text("a/b", PRICED, "")).is_some());
    }

    #[test]
    fn unpriced_left_out() {
        for cents in ["null", "-1", "\"free\"", "1e400", "1e30", "{}"] {
            assert_eq!(listed(&voice("a/b", cents)), None, "{cents}");
        }
        assert_eq!(listed(&text("a/b", r#""cents_per_input_token": 1e-05"#, "")), None, "half a price");
        assert_eq!(listed(&voice("a/b", "1").replace("input_character_length", "time")), None, "paid by the hour");
        assert_eq!(listed(r#""model_name": "a/b", "type": "text-to-speech""#), None);
    }

    #[test]
    fn free_model_offered() {
        let free = listed(&voice("a/b", "0.0")).expect("nothing is a price");
        assert_eq!(free.chosen.price, Price::Character(0));
    }

    #[test]
    fn small_context_left_out() {
        assert!(LIST.contains("Qwen/Qwen3-32B") && !names(&catalog(), ListKind::Text).contains(&"Qwen/Qwen3-32B"));
        for tokens in ["99999", "null", "-1", "1e9", "99999999999999999999"] {
            let small = text("a/b", PRICED, "").replace("128000", tokens);
            assert_eq!(listed(&small), None, "{tokens}");
        }
        let vast = listed(&text("a/b", PRICED, "").replace("128000", "4294967295")).expect("a model");
        assert_eq!(vast.chosen.context, MOST_CONTEXT, "no number told runs away with what is reckoned of it");
    }

    #[test]
    fn named_models_left_out() {
        for name in [
            "mistralai/Voxtral-Next-1",
            "canopylabs/orpheus-3b-0.1-ft",
            "Qwen/Qwen3-TTS-VoiceDesign",
            "XiaomiMiMo/MiMo-V2.5-tts-voicedesign",
            "XiaomiMiMo/MiMo-V2.5-tts-voiceclone",
            "sesame/csm-1b",
        ] {
            assert_eq!(listed(&voice(name, "1")), None, "{name}");
        }
        let transcribers = names(&catalog(), ListKind::Transcription).len();
        assert_eq!(transcribers, 2, "neither the one that tells who spoke nor the one that fails");
    }

    #[test]
    fn new_voice_offered() {
        assert!(listed(&voice("example/Voice-1", "0.0001")).is_some());
    }

    #[test]
    fn new_picture_model_not_offered() {
        let picture = voice("example/Draws-1", "1")
            .replace("text-to-speech", "text-to-image")
            .replace("input_character_length", "image_units")
            .replace("cents_per_input_chars", "cents_per_image_unit");
        assert_eq!(listed(&picture), None, "nobody has seen what it answers in");
        assert!(listed(&picture.replace("example/Draws-1", "PrunaAI/p-image")).is_some());
    }

    #[test]
    fn realtime_left_out() {
        assert!(LIST.contains("nvidia/Nemo3-ASR-Streaming"));
        assert!(!names(&catalog(), ListKind::Transcription).contains(&"nvidia/Nemo3-ASR-Streaming"));
    }

    #[test]
    fn withdrawn_and_private_left_out() {
        assert!(listed(&voice("a/b", "1")).is_some());
        assert_eq!(listed(&voice("a/b", "1").replace("null", "1798754061")), None);
        assert_eq!(listed(&voice("a/b", "1").replace("\"private\": 0", "\"private\": 1")), None);
    }

    #[test]
    fn strange_names_left_out() {
        for name in ["", "/", "a b", "a\\nb", "a\\u000ab", "a/\\\"b", "a/\u{1F600}", "a/<b>", &"x".repeat(97)] {
            assert_eq!(listed(&voice(name, "1")), None, "{name:?}");
        }
        assert_eq!(listed(&voice("a\\/b", "1")).map(|listed| listed.chosen.name).as_deref(), Some("a/b"));
        let list = format!("[{{{}}}, {{{}}}]", voice("a/b", "1"), voice("a/c\\nreplaced a/b a/d", "1"));
        let catalog = Catalog::parse(&list, NOW).expect("a list");
        assert_eq!(catalog.to_text(), format!("fetched {NOW}\nvoice plain a/b character 10000000000 0\n"));
    }

    #[test]
    fn long_list_bounded() {
        let entry = |at: usize| format!("{{{}}}", voice(&format!("a/{at}"), "1"));
        let gone = |at: usize| format!(r#"{{"model_name": "g/{at}", "deprecated": 1, "replaced_by": "a/{at}"}}"#);
        let all: Vec<String> = (0..2_000).flat_map(|at| [entry(at), gone(at)]).collect();
        let catalog = Catalog::parse(&format!("[{}]", all.join(",")), NOW).expect("a list");
        assert_eq!((catalog.listed.len(), catalog.replaced.len()), (MOST_LISTED, MOST_REPLACED));
    }

    #[test]
    fn answer_without_a_list() {
        for body in ["", "[]", "{}", "null", "[[[[", "[{\"model_name\"", "<html>", "{\"error\": \"no\"}"] {
            assert!(matches!(Catalog::from_answer(200, body.as_bytes(), NOW), Err(Fault::Temporary(_))), "{body:?}");
        }
        assert!(matches!(Catalog::from_answer(200, b"\xFF", NOW), Err(Fault::Temporary(_))));
        assert!(matches!(Catalog::from_answer(503, LIST.as_bytes(), NOW), Err(Fault::Temporary(_))));
        assert!(matches!(Catalog::from_answer(404, LIST.as_bytes(), NOW), Err(Fault::Refused(_))));
        assert_eq!(Catalog::from_answer(200, LIST.as_bytes(), NOW), Ok(catalog()));
    }

    #[test]
    fn gone_model_goes_to_its_successor() {
        let price = Price::Tokens(TokenPrice { input: 300_000, cached: 60_000, output: 900_000 });
        let mut choices = Choices::default();
        choices.choose(CHAT, Chosen { name: "inclusionAI/Ling-3.0-flash".into(), price, ..Chosen::standard(CHAT) });
        assert!(refresh(&mut choices, &catalog()));
        assert_eq!(choices.chosen(CHAT).name, "inclusionAI/Ling-3.3-flash", "past one that is withdrawn itself");
        assert_eq!(choices.withdrawn(CHAT), Some("inclusionAI/Ling-3.0-flash"));
        assert!(!refresh(&mut choices, &catalog()), "and stays there");
    }

    #[test]
    fn dearer_successor_not_taken() {
        let standard = Chosen::standard(Slot::Voice);
        for (cents, next) in [("0.000099", "a/2"), ("0.00005", "a/2"), ("0.0001", standard.name.as_str())] {
            let mut choices = with_choice(Slot::Voice, "a/1");
            assert!(refresh(&mut choices, &succeeded("a/1", "a/2", cents)));
            assert_eq!(choices.chosen(Slot::Voice).name, next, "{cents} cents after 0.000099");
            assert_eq!(choices.withdrawn(Slot::Voice), Some("a/1"));
        }
        let mut choices = Choices::default();
        assert!(!refresh(&mut choices, &succeeded(&standard.name, "a/2", "1")), "nor for the default, which stays");
        assert_eq!(choices, Choices::default());
    }

    #[test]
    fn successor_dearer_in_one_part() {
        for (part, next) in [("1e-05", "a/2"), ("3e-05", "deepseek-ai/DeepSeek-V4.1-Flash-1214")] {
            let priced =
                PRICED.replace("\"cents_per_output_token\": 2e-05", &format!("\"cents_per_output_token\": {part}"));
            let gone = r#"{"model_name": "a/1", "deprecated": 1, "replaced_by": "a/2"}"#;
            let list = Catalog::parse(&format!("[{gone}, {{{}}}]", text("a/2", &priced, "")), NOW).expect("a list");
            let price = Price::Tokens(TokenPrice { input: 100_000, cached: 100_000, output: 200_000 });
            let mut choices = Choices::default();
            choices.choose(CHAT, Chosen { name: "a/1".into(), price, ..Chosen::standard(CHAT) });
            assert!(refresh(&mut choices, &list));
            assert_eq!(choices.chosen(CHAT).name, next, "what comes out at {part}");
        }
    }

    #[test]
    fn repeated_name_at_its_dearer_price() {
        for [first, second] in [["1", "0.0001"], ["0.0001", "1"]] {
            let list =
                format!("[{{{}}}, {{{}}}, {{{}}}]", voice("a/b", first), voice("a/c", "2"), voice("a/b", second));
            let catalog = Catalog::parse(&list, NOW).expect("a list");
            assert_eq!(names(&catalog, ListKind::Voice), ["a/b", "a/c"], "a line each");
            let price = catalog.find(ListKind::Voice, "a/b").map(|chosen| chosen.price);
            assert_eq!(price, Some(Price::Character(10_000_000_000)), "so that no more is spent than is booked");
        }
    }

    #[test]
    fn cut_list_refused() {
        for tenth in 1..10 {
            let cut = &LIST.as_bytes()[..LIST.len() * tenth / 10];
            assert!(matches!(Catalog::from_answer(200, cut, NOW), Err(Fault::Temporary(_))), "{tenth} tenths");
        }
    }

    #[test]
    fn damaged_list_refused() {
        let [first, last] = ["a/1", "a/2"].map(|name| format!("{{{}}}", voice(name, "1")));
        assert!(Catalog::parse(&format!("[{first}, {last}]\n"), NOW).is_some());
        for damage in ["{\"a\": }", "}", "]", "{\"a\": \"b}", "", "\0", "{\"a\" 1}", "[1}"] {
            assert_eq!(Catalog::parse(&format!("[{first}, {damage}, {last}]"), NOW), None, "{damage:?}");
        }
        assert_eq!(Catalog::parse(&format!("[{first}] {last}"), NOW), None, "nor one with more behind it");
    }

    #[test]
    fn successor_gone_too() {
        for name in ["inclusionAI/LingSante-3.1-air-VL", "example/Never-1"] {
            let mut choices = with_choice(CHAT, name);
            assert!(refresh(&mut choices, &catalog()));
            assert_eq!((choices.chosen(CHAT), choices.withdrawn(CHAT)), (Chosen::standard(CHAT), Some(name)));
        }
        let mut circle = catalog();
        circle.replaced = [("a/1", "a/2"), ("a/2", "a/1")].map(|(gone, next)| (gone.into(), next.into())).into();
        assert_eq!(circle.successor(ListKind::Text, "a/1"), None, "two that take each other's place end nowhere");
    }

    #[test]
    fn default_without_a_successor_stays() {
        let mut catalog = catalog();
        catalog.listed.retain(|(_, listed)| listed.chosen != Chosen::standard(CHAT));
        let mut choices = Choices::default();
        assert!(!refresh(&mut choices, &catalog), "nor is the owner told of it again and again");
        catalog.listed.clear();
        let mut choices = with_choice(Slot::Voice, "a/b");
        assert!(!refresh(&mut choices, &catalog), "a list with no voice at all says nothing of one");
    }

    #[test]
    fn price_follows_the_list() {
        let mut choices = with_choice(CHAT, "deepseek-ai/DeepSeek-V4-Pro");
        choices.withdraw(Slot::Voice, Some(Chosen { price: Price::Character(1), ..Chosen::standard(Slot::Voice) }));
        assert!(refresh(&mut choices, &catalog()));
        let chosen = choices.chosen(CHAT);
        assert_eq!(chosen.price, Price::Tokens(TokenPrice { input: 1_300_000, cached: 100_000, output: 2_600_000 }));
        assert!(!chosen.traits.sees_photos);
        assert_eq!(choices.chosen(Slot::Voice), Chosen::standard(Slot::Voice));
        assert!(choices.withdrawn(Slot::Voice).is_some(), "what the owner was not told of is still told");
    }

    #[test]
    fn kept_list_survives_its_file() {
        let catalog = catalog();
        let text = catalog.to_text();
        assert_eq!(Catalog::parse_kept(&text), Some(catalog.clone()), "{text}");
        for broken in
            ["text", "text featured", "voice plain a/b second 1 0", "kitchen plain a/b second 1 0", "replaced a"]
        {
            assert_eq!(Catalog::parse_kept(&format!("{text}{broken}\n")).as_ref(), Some(&catalog), "{broken}");
        }
        for text in ["", "\n", "fetched\n", "fetched soon\n", "voice plain a/b second 1 0\n"] {
            assert_eq!(Catalog::parse_kept(text), None, "{text:?}");
        }
    }

    #[test]
    fn day_old_list_is_old() {
        let catalog = Catalog { fetched: NOW, ..Catalog::default() };
        assert_eq!(
            [NOW, NOW + SECONDS_PER_DAY, NOW + SECONDS_PER_DAY + 1, NOW - 1].map(|now| catalog.is_old(now)),
            [false, false, true, true],
            "nor is one trusted from before the clock was set back"
        );
    }

    #[test]
    fn featured_first() {
        let catalog = catalog();
        let first = catalog.of(ListKind::Voice).next().expect("a voice");
        assert!(first.is_featured && first.chosen.name == "Qwen/Qwen3-TTS", "though Kokoro's maker comes before");
        assert_eq!((first.chosen.maker(), first.chosen.short_name()), ("Qwen", "Qwen3-TTS"));
        let alone = Chosen { name: "alone".into(), ..first.chosen.clone() };
        assert_eq!((alone.maker(), alone.short_name()), ("", "alone"));
    }
}
