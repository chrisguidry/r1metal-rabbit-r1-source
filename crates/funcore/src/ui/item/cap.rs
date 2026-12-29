use super::typed::LEAD_MARK;
use super::{Aside, DISC, FaceSize, Item, Role, paint_blocks, paint_face, split_room, split_value};
use crate::base::pixel::Color;
use crate::gfx::palette::{self, Roles};
use crate::gfx::{Lettering, Surface};
use crate::ui::field::{cut, fit_name, paint_field, write_name};
use crate::ui::gauge::Sweep;
use crate::ui::kit::{Kit, draw_card};
use alloc::string::String;
use core::fmt::Write;

// Fills a cap and returns its fill and its legend's colour: lit for the chosen line, unlit under a legend that steps back for a line that can do nothing now.
fn paint_ground(plate: &mut Surface<'_>, roles: &Roles, item: &Item, is_lit: bool) -> (Color, Color) {
    let (fill, ink) = match (item.is_faint, is_lit) {
        (false, true) => (roles.text, roles.background),
        (false, false) => (roles.text_dim, roles.background),
        (true, true) => (roles.surface(), roles.text),
        (true, false) => (roles.surface(), roles.text_dim),
    };
    let bounds = plate.bounds();
    plate.fill(bounds, roles.background);
    draw_card(plate, bounds, fill);
    (fill, ink)
}

// The pacing sweep of a cap without icon, lead or blocks: between its name and what it holds.
pub(in crate::ui) fn cap_sweep(kit: &Kit<'_>, (name, held): (&str, &str), (width, height): (usize, usize)) -> Sweep {
    let ruler = kit.ruler;
    Sweep {
        start: ruler.cap_inset() + ruler.heading.text_width(name) + ruler.gap,
        end: width as i32 - ruler.cap_edge() - ruler.body.text_width(held) - ruler.gap,
        top: (height as i32 - ruler.block().1) / 2,
    }
}

pub(super) fn paint_pad(kit: &Kit<'_>, plate: &mut Surface<'_>, item: &Item, number: usize, is_lit: bool) {
    let (ruler, roles) = (kit.ruler, kit.roles);
    let (fill, ink) = paint_ground(plate, &roles, item, is_lit);
    let (width, height) = (plate.width(), plate.height());
    let (inset, gap, large, cell) = (ruler.cap_inset(), ruler.gap, ruler.large(), ruler.cell());
    let name_top = height - inset - large;
    let (whole, plain) = (plate.bounds(), Lettering::default());
    let mut legend = String::new();
    match item.palette {
        Some(at) => {
            legend.push(palette::letter(at));
            plate.text(whole, &ruler.heading, (inset, inset), &legend, ink, 1, plain);
            paint_blocks(kit, plate, item, (width - inset - gap, inset + large / 2), Some(roles.background));
        }
        None => {
            let _ = write!(legend, "{number}");
            let left = width - inset - legend.len() as i32 * cell;
            plate.text(whole, &ruler.heading, (left, inset), &legend, ink, 1, plain);
        }
    }
    if let Some(icon) = item.icon {
        let side = ruler.card_icon(name_top - inset, large);
        kit.paint_icon(plate, icon, (inset, name_top - side), side, (ink, fill));
    }
    paint_field(kit, plate, &ruler.heading, (inset, name_top), &item.name, width - 2 * inset, ink);
}

pub(super) fn paint_cap(kit: &Kit<'_>, plate: &mut Surface<'_>, item: &Item, is_lit: bool) {
    let (ruler, roles) = (kit.ruler, kit.roles);
    let (fill, ink) = paint_ground(plate, &roles, item, is_lit);
    let (width, height) = (plate.width(), plate.height());
    let (large, small, cell, gap) = (ruler.large(), ruler.small(), ruler.cell(), ruler.gap);
    let (whole, plain) = (plate.bounds(), Lettering::default());
    let mut left = paint_face(kit, plate, item, FaceSize::Small, ruler.cap_inset(), ink);
    let action = item.icon.filter(|_| item.role == Role::Action).map(|icon| (icon, ink));
    if let Some((icon, colour)) = item.is_recording.then_some((DISC, roles.alert)).or(action) {
        kit.paint_icon(plate, icon, (left, (height - small) / 2), small, (colour, fill));
        left += small + gap;
    }
    let mut right = width - ruler.cap_edge();
    if item.has_lead {
        plate.text(whole, &ruler.heading, (right + gap, (height - large) / 2), LEAD_MARK, ink, 1, plain);
    }
    if item.aside != Aside::Nothing {
        right = paint_blocks(kit, plate, item, (right - gap, height / 2), Some(roles.background)) - gap;
    }
    // A figure's label is small, its value large and what follows from the value small; any other line's name is large and what it holds small.
    let is_figure = matches!(item.role, Role::Figure | Role::Primary(_));
    let (heading, body) = (&ruler.heading, &ruler.body);
    let is_named = item.role == Role::Named;
    let (mut held, is_preview) = item.detail();
    // What someone wrote has the cap to itself, and the display tells who and when.
    if item.face.is_some() {
        held = "";
    }
    if is_named {
        let (font, parts) = fit_name(ruler, &item.name, right - left);
        let name_width: i32 = parts.iter().map(|part| font.text_width(part)).sum();
        // What does not fit whole behind the name is left to the display: a price cut short would tell another.
        if name_width + 2 * cell + body.text_width(held) > right - left {
            held = "";
        }
    }
    let name_font = if is_figure { body } else { heading };
    let (value, held) = if is_figure { split_value(held) } else { ("", held) };
    let space = if value.is_empty() || held.is_empty() { 0 } else { ruler.small_cell() };
    let behind = heading.text_width(value) + space + body.text_width(held);
    let room = (right - left - if behind == 0 { 0 } else { 2 * cell }).max(0);
    let (name_room, behind_room) =
        if is_named { (room - behind, behind) } else { split_room(room, (name_font.text_width(&item.name), behind)) };
    let value_room = heading.text_width(value).min(behind_room);
    let held_room = (behind_room - value_room - space).max(0);
    let held = if is_preview { cut(held, body.cells(held_room)) } else { held };
    let held_left = right - body.text_width(held).min(held_room);
    let top = |line: u32| (height - line as i32) / 2;
    let name_at = (left, top(name_font.height));
    if is_named {
        write_name(ruler, plate, name_at, &item.name, name_room, ink);
    } else {
        paint_field(kit, plate, name_font, name_at, &item.name, name_room, ink);
    }
    paint_field(kit, plate, heading, (held_left - space - value_room, top(heading.height)), value, value_room, ink);
    paint_field(kit, plate, body, (held_left, top(body.height)), held, right - held_left, ink);
}
