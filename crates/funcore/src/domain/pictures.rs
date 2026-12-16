//! The pictures a conversation shows of its photos, Signal's and the robot's: which kind of file one is, the size it is drawn at, and the order its thread decodes them in.

use crate::codec::jpeg::Jpeg;
use crate::gfx::palette::Roles;
use crate::gfx::png::Png;
use crate::gfx::{Picture, to_fit};
use crate::storage::{PICTURE_EXTENSION, PNG_EXTENSION};
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

// The longest side of a picture Signal sends at its highest quality (Signal-Android's `PushMediaConstraints`, `LEVEL_3`): a PNG longer is not inflated, and nothing is drawn taller.
const LARGEST_SIDE: usize = 4096;

// A photo's file with the picture it was decoded to, none where it could not be.
pub(crate) type Photo = (String, Option<Picture>);
// The pictures decoded for a width, as a report holds them until it is taken.
pub(super) type Given = Option<(Vec<Photo>, usize)>;

/// What a photo's file is, as it is drawn.
pub enum Kind {
    Jpeg,
    // A PNG this reader reads, no larger than Signal sends.
    Png(Png),
    // Neither.
    Other,
}

/// What a photo's file holds.
pub fn kind_of(file: &[u8]) -> Kind {
    if Jpeg::read(file).is_ok() {
        return Kind::Jpeg;
    }
    Png::read(file, LARGEST_SIDE).map_or(Kind::Other, Kind::Png)
}

// The extension and the size in pixels of a file that is drawn, a JPEG's as it stands once oriented; none for any other file.
pub(super) fn drawn_form(file: &[u8]) -> Option<(&'static str, (usize, usize))> {
    match kind_of(file) {
        Kind::Jpeg => Jpeg::read(file).ok().map(|jpeg| (PICTURE_EXTENSION, jpeg.upright_size())),
        Kind::Png(png) => Some((PNG_EXTENSION, (png.width, png.height))),
        Kind::Other => None,
    }
}

/// The area a picture is fitted into to stand `wide` pixels across.
pub const fn area(wide: usize) -> (usize, usize) {
    (wide, LARGEST_SIDE)
}

/// The size a JPEG that stands at `size` is decoded at to stand `wide` pixels across, never larger than it is.
pub fn decoded_size(size: (usize, usize), wide: usize) -> (usize, usize) {
    to_fit(size, area(wide))
}

// How tall a photo told to be of `size` stands where it stands `wide` pixels across, never larger than it is: the place it is given before its picture is decoded; none where no size is told.
pub(crate) fn standing_height(size: (usize, usize), wide: usize) -> Option<usize> {
    (size.0 > 0 && size.1 > 0).then(|| decoded_size(size, wide).1)
}

// What a conversation's pictures' thread and the main loop share: the photos wanted decoded at a width, those of them still to decode, the one the thread decodes, and the colours a picture is drawn over.
#[derive(Default)]
pub(super) struct State {
    wanted: Option<(Vec<String>, usize)>,
    asked: Option<(VecDeque<String>, usize)>,
    decoding: Option<(String, usize)>,
    roles: Roles,
}

impl State {
    // Takes the photos the screen wants decoded, by their files, the width they stand at and the colours they are drawn over, in place of the order that stood, but for the photo the thread decodes at that width, which comes without being asked again; true where that is news for the thread.
    pub(super) fn want(&mut self, wanted: Option<(Vec<String>, usize)>, roles: Roles) -> bool {
        self.roles = roles;
        if self.wanted == wanted {
            return false;
        }
        let decoding = &self.decoding;
        let is_under_way = |file: &String, wide: usize| {
            decoding.as_ref().is_some_and(|(held, held_wide)| held == file && *held_wide == wide)
        };
        self.asked = wanted
            .clone()
            .map(|(files, wide)| (files.into_iter().filter(|file| !is_under_way(file, wide)).collect(), wide));
        self.wanted = wanted;
        true
    }

    // The next photo to decode, the width it stands at and the colours it is drawn over; none while no order holds one.
    pub(super) fn take_next(&mut self) -> Option<(String, usize, Roles)> {
        let (files, wide) = self.asked.as_mut()?;
        let next = files.pop_front().map(|file| (file, *wide, self.roles));
        if files.is_empty() {
            self.asked = None;
        }
        if let Some((file, wide, _)) = &next {
            self.decoding = Some((file.clone(), *wide));
        }
        next
    }

    // Takes the pictures of the photo the thread decoded for a width into what the report holds: added to those of that width, in place of those of another.
    pub(super) fn give(&mut self, given: &mut Given, drawn: Vec<Photo>, wide: usize) {
        self.decoding = None;
        match given {
            Some((held, held_wide)) if *held_wide == wide => held.extend(drawn),
            other => *other = Some((drawn, wide)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::png::samples::grey_png;

    const BASELINE: &[u8] = include_bytes!("../../assets/jpeg/colours_420.jpg");
    const ROLES: Roles = Roles::of(&crate::gfx::palette::PALETTES[0]);

    #[test]
    fn each_wish_asked_once() {
        let mut state = State::default();
        let files = |names: &[&str]| names.iter().map(|name| String::from(*name)).collect::<Vec<_>>();
        let wish = Some((files(&["a.jpg", "b.jpg", "c.jpg"]), 480));
        assert!(!state.want(None, ROLES) && state.take_next().is_none(), "nothing wanted, nothing asked");
        assert!(state.want(wish.clone(), ROLES) && !state.want(wish, ROLES));
        let (file, wide, roles) = state.take_next().expect("an order");
        assert_eq!((file.as_str(), wide), ("a.jpg", 480), "one photo at a time");
        assert!(roles == ROLES, "drawn over the colours that came with the wish");
        assert!(state.want(None, ROLES) && state.take_next().is_none(), "what is wanted no more is decoded no more");
        assert!(state.want(Some((files(&["a.jpg"]), 400)), ROLES), "another width is another wish");
        assert_eq!(state.take_next().map(|(file, wide, _)| (file, wide)), Some((String::from("a.jpg"), 400)));
        assert!(state.take_next().is_none(), "once");
    }

    #[test]
    fn photo_under_way_asked_once() {
        let mut state = State::default();
        let wish =
            |names: &[&str], wide| Some((names.iter().map(|name| String::from(*name)).collect::<Vec<_>>(), wide));
        let next = |state: &mut State| state.take_next().map(|(file, wide, _)| (file, wide));
        let picture = |file: &str| alloc::vec![(String::from(file), None)];
        let mut given = None;
        state.want(wish(&["a.jpg", "b.jpg", "c.jpg"], 480), ROLES);
        assert_eq!(next(&mut state), Some((String::from("a.jpg"), 480)));
        state.give(&mut given, picture("a.jpg"), 480);
        assert_eq!(next(&mut state), Some((String::from("b.jpg"), 480)), "the second is under way");
        assert!(state.want(wish(&["b.jpg", "c.jpg"], 480), ROLES), "the first came back: the wish holds it no more");
        assert_eq!(
            next(&mut state),
            Some((String::from("c.jpg"), 480)),
            "the photo under way is not decoded a second time"
        );
        state.give(&mut given, picture("b.jpg"), 480);
        assert_eq!(
            given.as_ref().map(|(drawn, wide)| (drawn.len(), *wide)),
            Some((2, 480)),
            "the report holds what was given for a width"
        );
        assert!(state.want(wish(&["b.jpg", "c.jpg"], 400), ROLES), "at another width");
        assert_eq!(next(&mut state), Some((String::from("b.jpg"), 400)), "every photo is asked anew");
        state.give(&mut given, picture("b.jpg"), 400);
        assert_eq!(given.map(|(drawn, wide)| (drawn.len(), wide)), Some((1, 400)), "in place of another width's");
        assert!(state.want(wish(&["b.jpg"], 480), ROLES));
        assert_eq!(next(&mut state), Some((String::from("b.jpg"), 480)), "one given is asked where it is wanted again");
    }

    #[test]
    fn decoded_size_fits_room() {
        assert_eq!(decoded_size((1600, 1200), 480), (480, 360), "a wide one, as wide as the room");
        assert_eq!(decoded_size((1200, 1600), 480), (480, 640), "a tall one too");
        assert_eq!(decoded_size((300, 200), 480), (300, 200), "a small one keeps its size");
        assert_eq!(decoded_size((480, 9000), 480), (218, LARGEST_SIDE), "none taller than Signal sends");
    }

    #[test]
    fn place_before_picture() {
        for size in [(1600, 1200), (1200, 1600), (300, 200), (480, 9000)] {
            assert_eq!(
                standing_height(size, 464),
                Some(decoded_size(size, 464).1),
                "a photo told to be {size:?} is given the height its picture stands at"
            );
        }
        assert_eq!(standing_height((1600, 1200), 464), Some(348));
        assert_eq!([standing_height((0, 0), 464), standing_height((1600, 0), 464)], [None, None], "no size told");
    }

    #[test]
    fn kinds_of_files() {
        assert!(matches!(kind_of(BASELINE), Kind::Jpeg), "a baseline JPEG");
        assert!(matches!(kind_of(b"GIF89a"), Kind::Other));
        assert!(matches!(kind_of(b"RIFF0000WEBPVP8 "), Kind::Other), "a WebP is none");
        let mut progressive = BASELINE.to_vec();
        let at =
            progressive.windows(5).position(|head| head == [0xFF, 0xC0, 0x00, 0x11, 0x08]).expect("a frame header");
        progressive[at + 1] = 0xC2;
        assert!(matches!(kind_of(&progressive), Kind::Other), "a progressive JPEG is none");
        assert_eq!(area(480), (480, LARGEST_SIDE));
        assert_eq!(
            [drawn_form(BASELINE), drawn_form(&grey_png(10, 4)), drawn_form(&progressive), drawn_form(b"<html>")],
            [Some(("jpg", (72, 52))), Some(("png", (10, 4))), None, None],
            "a file that is drawn, by the extension its name takes and its size"
        );
    }

    #[test]
    fn png_side_limit() {
        let side = LARGEST_SIDE as u32;
        assert!(matches!(kind_of(&grey_png(side, 1)), Kind::Png(_)));
        assert!(matches!(kind_of(&grey_png(1, side)), Kind::Png(_)));
        assert!(matches!(kind_of(&grey_png(side + 1, 1)), Kind::Other), "wider than Signal sends");
        assert!(matches!(kind_of(&grey_png(1, side + 1)), Kind::Other), "taller");
    }
}
