//! Who a line is of, in one ink beside it: their picture, their initials or an icon, with a badge on its corner.

use super::DISC;
use crate::base::math::round;
use crate::base::pixel::Color;
use crate::gfx::portrait::{Portrait, SIDES};
use crate::gfx::stamp::Stamp;
use crate::gfx::{BLACK, Lettering, Surface, WHITE, font};
use crate::ui::kit::Kit;
use alloc::string::String;
use alloc::sync::Arc;
use core::hash::{Hash, Hasher};

// The badge's disc of the picture's side, and the ring cut clear about it.
const BADGE_SHARE: f32 = 18.0 / 40.0;
const RING_SHARE: f32 = 2.0 / 40.0;
// An icon of its disc's side, in a badge and alone.
const MARK_SHARE: f32 = 0.8;
const ICON_SHARE: f32 = 0.75;

// What a face shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(in crate::ui) enum Look {
    Portrait(Arc<Portrait>),
    Initials(String),
    Icon(&'static str),
}

// How large a line shows its face: one among many, one with two lines beside it, and the one chosen alone.
#[derive(Clone, Copy)]
pub(in crate::ui) enum FaceSize {
    Small,
    Line,
    Large,
}

impl FaceSize {
    pub(in crate::ui) const fn side(self) -> i32 {
        SIDES[self as usize] as i32
    }
}

// Drawn once at each of its sides, so that a line that comes by draws nothing anew.
pub(in crate::ui) struct Face {
    stamps: [Stamp; SIDES.len()],
}

impl Face {
    pub(in crate::ui) fn new(kit: &Kit<'_>, look: &Look, badge: Option<&'static str>) -> Face {
        let paint = |plate: &mut Surface<'_>| {
            match look {
                Look::Portrait(portrait) => portrait.paint(plate, WHITE),
                Look::Initials(letters) => paint_initials(kit, plate, letters, badge.is_some()),
                Look::Icon(icon) => {
                    let side = round(plate.width() as f32 * ICON_SHARE);
                    let at = (plate.width() - side) / 2;
                    kit.paint_icon(plate, icon, (at, at), side, (WHITE, BLACK));
                }
            }
            // A small one has no room for a badge that could be read.
            if let Some(badge) = badge.filter(|_| plate.width() > FaceSize::Small.side()) {
                paint_badge(kit, plate, badge);
            }
        };
        Face { stamps: SIDES.map(|side| Stamp::paint(side, paint)) }
    }

    pub(in crate::ui) const fn stamp(&self, size: FaceSize) -> &Stamp {
        &self.stamps[size as usize]
    }

    pub(super) fn paint(&self, plate: &mut Surface<'_>, size: FaceSize, (x, y): (i32, i32), ink: Color) {
        plate.stamp(self.stamp(size), plate.bounds(), x, y, ink);
    }
}

// Two faces drawn alike are one.
impl PartialEq for Face {
    fn eq(&self, other: &Face) -> bool {
        self.stamps.iter().map(Stamp::id).eq(other.stamps.iter().map(Stamp::id))
    }
}

impl Eq for Face {}

impl Hash for Face {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.stamps.iter().for_each(|stamp| stamp.id().hash(state));
    }
}

impl core::fmt::Debug for Face {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Face").finish_non_exhaustive()
    }
}

// The letters cut out of a disc, large where they fill no more than half of it, and out of the way of a badge.
fn paint_initials(kit: &Kit<'_>, plate: &mut Surface<'_>, letters: &str, has_badge: bool) {
    let side = plate.width();
    kit.paint_icon(plate, DISC, (0, 0), side, (WHITE, BLACK));
    // In the same letters in every look.
    let [large, small] = [font::graticule_16x32(), font::graticule_12x24()];
    let font = if large.height as i32 * 2 <= side { large } else { small };
    let drop = if has_badge && side > FaceSize::Small.side() { round(side as f32 * RING_SHARE) } else { 0 };
    let at = ((side - font.text_width(letters)) / 2, (side - font.height as i32) / 2 + drop);
    plate.text(plate.bounds(), &font, at, letters, BLACK, 1, Lettering::default());
}

// On the upper right corner, its icon cut out of a disc, and the disc out of the picture.
fn paint_badge(kit: &Kit<'_>, plate: &mut Surface<'_>, icon: &str) {
    let whole = plate.width();
    let (side, ring) = (round(whole as f32 * BADGE_SHARE), round(whole as f32 * RING_SHARE).max(1));
    kit.paint_icon(plate, DISC, (whole - side, 0), side, (BLACK, BLACK));
    let (disc, mark) = (side - 2 * ring, round((side - 2 * ring) as f32 * MARK_SHARE));
    let (left, top) = (whole - side + ring, ring);
    kit.paint_icon(plate, DISC, (left, top), disc, (WHITE, BLACK));
    let inset = (disc - mark) / 2;
    kit.paint_icon(plate, icon, (left + inset, top + inset), mark, (BLACK, WHITE));
}
