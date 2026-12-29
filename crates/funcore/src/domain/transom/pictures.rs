//! The pictures of those the inbox's rows are of, each in one ink: which is fetched next, and what came of those that were.

use super::service::is_plain_word;
use crate::base::code::{base64, unbase64};
use crate::codec::webp::{self, Image};
use crate::domain::pictures;
use crate::gfx::png::Png;
use crate::gfx::portrait::Portrait;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;

// The most pictures held.
const MAX_HELD: usize = 64;
// The longest side of a picture a server takes.
const LARGEST_SIDE: usize = 1024;
// The faults in a row after which the network is left alone until the next live feed.
const MAX_FAULTS: usize = 2;

/// The width a JPEG is decoded at.
pub const JPEG_WIDTH: usize = 288;

/// What a picture's file holds, where it is one the R1 draws.
pub enum Kind {
    WebP(Image),
    Png(Png),
    Jpeg,
}

/// What a picture's file holds; none where it is lossy WebP, damaged or larger than a server takes.
pub fn kind_of(file: &[u8]) -> Option<Kind> {
    if webp::is_webp(file) {
        return webp::decode(file, LARGEST_SIDE).ok().map(Kind::WebP);
    }
    let (_, (width, height)) = pictures::drawn_form(file)?;
    match pictures::kind_of(file) {
        _ if width.max(height) > LARGEST_SIDE => None,
        pictures::Kind::Jpeg => Some(Kind::Jpeg),
        pictures::Kind::Png(png) => Some(Kind::Png(png)),
        pictures::Kind::Other => None,
    }
}

/// What came of a picture that was asked for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// It is drawn, or it is none the R1 draws.
    Read(Option<Portrait>),
    /// The server did not give it.
    Refused,
    /// The network failed.
    Lost,
}

/// The pictures held, by their addresses, each of which names one version of one picture.
#[derive(Default)]
pub(super) struct Pictures {
    // None for a file the R1 does not draw.
    held: BTreeMap<String, Option<Arc<Portrait>>>,
    // Those that did not come, which wait for the next live feed.
    missed: BTreeSet<String>,
    faults: usize,
    // A thread fetches them.
    is_fetching: bool,
    // Some of those held are in no file.
    is_unsaved: bool,
}

impl Pictures {
    pub(super) fn parse(text: &str) -> Pictures {
        let to_held = |line: &str| {
            let (address, bits) = line.split_once(' ').filter(|(address, _)| is_plain_word(address))?;
            let portrait = if bits.is_empty() { None } else { Some(Portrait::from_bytes(&unbase64(bits)?)?) };
            Some((address.into(), portrait.map(Arc::new)))
        };
        Pictures { held: text.lines().take(MAX_HELD).filter_map(to_held).collect(), ..Pictures::default() }
    }

    pub(super) fn to_text(&self) -> String {
        let bits = |portrait: &Option<Arc<Portrait>>| portrait.as_ref().map(|it| base64(it.as_bytes()));
        self.held.iter().map(|(address, held)| format!("{address} {}\n", bits(held).unwrap_or_default())).collect()
    }

    /// Those of another sign-in are let go of, while the thread that fetches them goes on.
    pub(super) fn clear(&mut self) {
        *self = Pictures { is_fetching: self.is_fetching, ..Pictures::default() };
    }

    pub(super) fn get(&self, address: &str) -> Option<Arc<Portrait>> {
        self.held.get(address).cloned().flatten()
    }

    /// Asks again for those that did not come.
    pub(super) fn retry(&mut self) {
        self.missed.clear();
        self.faults = 0;
    }

    /// The first of the `shown` ones to fetch; none where all are there, or where no room is left for more.
    pub(super) fn next<'a>(&self, shown: impl Iterator<Item = &'a str> + Clone) -> Option<&'a str> {
        let is_known = |address: &str| self.held.contains_key(address) || self.missed.contains(address);
        let is_full =
            || shown.clone().filter(|it| self.held.contains_key(*it)).collect::<BTreeSet<_>>().len() >= MAX_HELD;
        let mut wanted = shown.clone().filter(|address| self.faults < MAX_FAULTS && !is_known(address));
        wanted.next().filter(|_| !is_full())
    }

    /// True where a thread is to be started for them, which there is one of at the most.
    pub(super) fn begin(&mut self, is_wanted: bool) -> bool {
        is_wanted && !core::mem::replace(&mut self.is_fetching, true)
    }

    /// Notes that the thread ends; true where they are to be written.
    pub(super) fn end(&mut self) -> bool {
        self.is_fetching = false;
        core::mem::take(&mut self.is_unsaved)
    }

    /// Takes what came of one; where there is no room, those not `shown` are let go of. True where it is drawn.
    pub(super) fn take(&mut self, address: String, outcome: Outcome, shown: &BTreeSet<&str>) -> bool {
        self.faults = if outcome == Outcome::Lost { self.faults + 1 } else { 0 };
        let Outcome::Read(portrait) = outcome else {
            self.missed.insert(address);
            return false;
        };
        if self.held.len() >= MAX_HELD {
            self.held.retain(|address, _| shown.contains(address.as_str()));
        }
        let is_drawn = portrait.is_some();
        self.held.insert(address, portrait.map(Arc::new));
        self.is_unsaved = true;
        is_drawn
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const CUP: &[u8] = include_bytes!("../../../assets/webp/cup.webp");
    const LOSSY: &[u8] = include_bytes!("../../../assets/webp/lossy.webp");

    fn portrait() -> Portrait {
        let Some(Kind::WebP(image)) = kind_of(CUP) else { panic!("no picture") };
        Portrait::from_pixels(&image.pixels, image.width).unwrap()
    }

    fn addresses(count: usize) -> Vec<String> {
        (0..count).map(|at| format!("/@a{at}/picture?v=1")).collect()
    }

    // Takes a picture that shows alone.
    fn take(pictures: &mut Pictures, address: &str, outcome: Outcome) {
        pictures.take(address.into(), outcome, &BTreeSet::from([address]));
    }

    #[test]
    fn files_that_are_drawn() {
        assert!(matches!(kind_of(include_bytes!("../../../assets/jpeg/grey.jpg")), Some(Kind::Jpeg)));
        for file in [LOSSY, b"<svg/>", b""] {
            assert!(kind_of(file).is_none());
        }
    }

    #[test]
    fn text_keeps_what_is_held() {
        let mut pictures = Pictures::default();
        take(&mut pictures, "/drawn", Outcome::Read(Some(portrait())));
        take(&mut pictures, "/unread", Outcome::Read(None));
        let kept = Pictures::parse(&pictures.to_text());
        assert_eq!((kept.get("/drawn").as_deref(), kept.get("/unread")), (Some(&portrait()), None));
        assert_eq!(kept.next(["/drawn", "/unread", "/new"].into_iter()), Some("/new"), "neither is fetched again");
    }

    #[test]
    fn damaged_text_is_fetched_anew() {
        let pictures = Pictures::parse("/short QUJD\n/garbage !\nno-space\n\u{E9} \n");
        assert_eq!(pictures.next(["/short"].into_iter()), Some("/short"));
        assert_eq!(pictures.to_text(), "");
    }

    #[test]
    fn what_did_not_come_waits_for_the_next_feed() {
        let mut pictures = Pictures::default();
        take(&mut pictures, "/gone", Outcome::Refused);
        assert_eq!(pictures.next(["/gone", "/other"].into_iter()), Some("/other"));
        (0..MAX_FAULTS).for_each(|_| take(&mut pictures, "/other", Outcome::Lost));
        assert_eq!(pictures.next(["/third"].into_iter()), None, "the network is left alone");
        pictures.retry();
        assert_eq!(pictures.next(["/gone"].into_iter()), Some("/gone"));
    }

    #[test]
    fn no_more_are_held_than_there_is_room_for() {
        let (mut pictures, all) = (Pictures::default(), addresses(MAX_HELD + 1));
        let earlier = &all[..MAX_HELD];
        earlier.iter().for_each(|address| take(&mut pictures, address, Outcome::Read(None)));
        assert_eq!(pictures.next(all.iter().map(String::as_str)), None, "all that are held show");
        take(&mut pictures, &all[MAX_HELD], Outcome::Read(None));
        assert_eq!(pictures.held.len(), 1, "those that show no more make room");
    }
}
