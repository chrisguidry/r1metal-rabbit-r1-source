//! A picture of someone in one ink: its figure lit and its ground clear, at the few sides it is drawn at.

use super::Surface;
use crate::base::pixel::Color;
use alloc::vec;
use alloc::vec::Vec;

/// The sides a portrait is drawn at.
pub(crate) const SIDES: [usize; 3] = [32, 48, 72];
// The side of the grid a picture is cut in two on, of which each of the sides takes whole cells.
const FINE: usize = 288;
const CELLS: usize = FINE * FINE;
const SHADES: usize = 256;
const HALF: u8 = 128;
// The least share of the picture that is clear where its ground is, one in so many.
const CLEAR_SHARE: usize = 50;
// Two tones are clear ones where they stand so far apart and hold so much of all the difference there is; a shade that runs from dark to light holds three quarters.
const TONE_GAP: f32 = 48.0;
const TONE_SHARE: f32 = 0.85;
// A portrait with less than one in so many of its pixels lit, or unlit, shows nothing.
const LEAST_SHARE: usize = 40;

/// A picture in one ink, a bit for each pixel of each of its sides.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Portrait {
    bits: Vec<u8>,
}

// The bytes the bits of a side take, and those of all sides.
const fn bytes_of(side: usize) -> usize {
    (side * side).div_ceil(u8::BITS as usize)
}

/// The bytes a portrait is kept in.
pub const PORTRAIT_BYTES: usize = bytes_of(SIDES[0]) + bytes_of(SIDES[1]) + bytes_of(SIDES[2]);

fn is_set(bits: &[u8], at: usize) -> bool {
    bits[at / 8] >> (at % 8) & 1 == 1
}

// The cut between the dark and the light of so many cells of each shade that tells them apart best, with how far apart the two are and their share of all the difference; none where all are of one shade.
fn cut(counts: &[usize; SHADES]) -> Option<(u8, f32, f32)> {
    let count = counts.iter().sum::<usize>() as f32;
    let shades = || counts.iter().enumerate().map(|(shade, n)| (shade as f32, *n as f32));
    let sum: f32 = shades().map(|(shade, n)| shade * n).sum();
    let squares: f32 = shades().map(|(shade, n)| shade * shade * n).sum();
    let spread = squares / count - (sum / count) * (sum / count);
    let (mut below, mut below_sum) = (0.0f32, 0.0f32);
    let mut best: Option<(u8, f32, f32)> = None;
    for (shade, n) in counts.iter().enumerate() {
        below += *n as f32;
        below_sum += shade as f32 * *n as f32;
        if below == 0.0 || below >= count {
            continue;
        }
        let gap = (sum - below_sum) / (count - below) - below_sum / below;
        let share = gap * gap * (below / count) * (1.0 - below / count) / spread;
        if best.is_none_or(|best| share > best.2) {
            best = Some((shade as u8, gap, share));
        }
    }
    best
}

fn count(shades: impl Iterator<Item = u8>) -> [usize; SHADES] {
    let mut counts = [0; SHADES];
    shades.for_each(|shade| counts[usize::from(shade)] += 1);
    counts
}

fn beside(at: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (at % FINE, at / FINE);
    let sides = [
        (x > 0).then(|| at - 1),
        (x + 1 < FINE).then(|| at + 1),
        (y > 0).then(|| at - FINE),
        (y + 1 < FINE).then(|| at + FINE),
    ];
    sides.into_iter().flatten()
}

// The figure of an opaque picture: the lighter of its two tones, or the darker where the lighter one is at its border.
fn figure_of(greys: &[u8]) -> Vec<bool> {
    let Some((cut, ..)) = cut(&count(greys.iter().copied())) else {
        return vec![false; CELLS];
    };
    let middle = FINE / 2;
    let mut border =
        [(middle, 1), (1, middle), (FINE - 2, middle), (middle, FINE - 2)].map(|(x, y)| greys[y * FINE + x]);
    border.sort_unstable();
    let is_dark = border[1] > cut;
    greys.iter().map(|grey| (*grey > cut) != is_dark).collect()
}

// The cells of a kind that the kind's own cells join to the edge of what is not clear.
fn reach(is_clear: &[bool], is_of: impl Fn(usize) -> bool) -> Vec<bool> {
    // At the picture's own edge the ground lies as it does beside a clear cell.
    let is_edge = |at: usize| beside(at).filter(|beside| !is_clear[*beside]).count() < 4;
    let mut reached: Vec<bool> = (0..CELLS).map(|at| is_of(at) && is_edge(at)).collect();
    let mut next: Vec<usize> = (0..CELLS).filter(|at| reached[*at]).collect();
    while let Some(at) = next.pop() {
        for beside in beside(at).filter(|beside| is_of(*beside)) {
            if !core::mem::replace(&mut reached[beside], true) {
                next.push(beside);
            }
        }
    }
    reached
}

// The figure of a picture on a clear ground: all that is not clear, but for a detail that lies within it in a tone of its own.
fn figure_on_clear(greys: &[u8], is_clear: &[bool]) -> Vec<bool> {
    let opaque = || greys.iter().zip(is_clear).filter(|(_, is_clear)| !**is_clear).map(|(grey, _)| *grey);
    let solid = || is_clear.iter().map(|is_clear| !is_clear).collect();
    let tones = cut(&count(opaque())).filter(|(_, gap, share)| *gap >= TONE_GAP && *share >= TONE_SHARE);
    let Some((cut, ..)) = tones else { return solid() };
    // The cells of each tone that lie within, and how many it has in all.
    let [(dark, dark_count), (light, light_count)] = [false, true].map(|is_light| {
        let is_of = |at: usize| !is_clear[at] && (greys[at] > cut) == is_light;
        let mut within = reach(is_clear, is_of);
        within.iter_mut().enumerate().for_each(|(at, is_in)| *is_in = !*is_in && is_of(at));
        (within, (0..CELLS).filter(|at| is_of(*at)).count())
    });
    let within = |cells: &[bool]| cells.iter().filter(|is_in| **is_in).count();
    let (dark_within, light_within) = (within(&dark), within(&light));
    let (detail, held, count, rest) = if light_within >= dark_within {
        (light, dark_within, light_count, dark_count)
    } else {
        (dark, light_within, dark_count, light_count)
    };
    // What a mere rim lies about is no detail, unless something of the rim's tone stands in it.
    if count > rest && held * CLEAR_SHARE < count {
        return solid();
    }
    is_clear.iter().zip(&detail).map(|(is_clear, is_detail)| !is_clear && !is_detail).collect()
}

impl Portrait {
    /// Reads a picture's figure out of its pixels, each `0xAARRGGBB`; none of one that shows nothing in one ink.
    pub fn from_pixels(pixels: &[u32], width: usize) -> Option<Portrait> {
        let height = pixels.len().checked_div(width).filter(|height| *height > 0)?;
        let (mut greys, mut is_clear) = (Vec::with_capacity(CELLS), Vec::with_capacity(CELLS));
        // The pixels a cell stands for, one at the least.
        let span = |cell: usize, length: usize| {
            let first = cell * length / FINE;
            first..((cell + 1) * length / FINE).max(first + 1)
        };
        for row in 0..FINE {
            for column in 0..FINE {
                let (mut light, mut opacity, mut count) = (0u64, 0u64, 0u64);
                for y in span(row, height) {
                    for pixel in &pixels[y * width..][span(column, width)] {
                        let [alpha, red, green, blue] = pixel.to_be_bytes().map(u64::from);
                        light += alpha * (299 * red + 587 * green + 114 * blue) / 1000;
                        opacity += alpha;
                        count += 1;
                    }
                }
                greys.push(light.checked_div(opacity).unwrap_or_default() as u8);
                is_clear.push(opacity < u64::from(HALF) * count);
            }
        }
        let clear = is_clear.iter().filter(|is_clear| **is_clear).count();
        let figure = if clear * CLEAR_SHARE >= CELLS { figure_on_clear(&greys, &is_clear) } else { figure_of(&greys) };
        Portrait::from_figure(&figure)
    }

    fn from_figure(figure: &[bool]) -> Option<Portrait> {
        let mut bits = Vec::with_capacity(PORTRAIT_BYTES);
        for side in SIDES {
            let (first, step) = (bits.len(), FINE / side);
            bits.resize(first + bytes_of(side), 0);
            for (y, x) in (0..side).flat_map(|y| (0..side).map(move |x| (y, x))) {
                let row = |down: usize| &figure[(y * step + down) * FINE + x * step..][..step];
                let lit = (0..step).flat_map(row).filter(|is_lit| **is_lit).count();
                if 2 * lit > step * step && is_in_disc((x, y), side) {
                    let at = y * side + x;
                    bits[first + at / 8] |= 1 << (at % 8);
                }
            }
        }
        let portrait = Portrait { bits };
        let side = SIDES[SIDES.len() - 1];
        let within = || (0..side * side).filter(|at| is_in_disc((at % side, at / side), side));
        let (lit, all) = (within().filter(|at| is_set(portrait.side(SIDES.len() - 1), *at)).count(), within().count());
        (lit.min(all - lit) * LEAST_SHARE >= all).then_some(portrait)
    }

    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Portrait> {
        (bytes.len() == PORTRAIT_BYTES).then(|| Portrait { bits: bytes.into() })
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.bits
    }

    fn side(&self, place: usize) -> &[u8] {
        let first: usize = SIDES[..place].iter().map(|side| bytes_of(*side)).sum();
        &self.bits[first..first + bytes_of(SIDES[place])]
    }

    // Lights the figure on a plate of one of the sides.
    pub(crate) fn paint(&self, plate: &mut Surface<'_>, ink: Color) {
        let side = plate.width() as usize;
        let Some(place) = SIDES.iter().position(|one| *one == side) else { return };
        let bits = self.side(place);
        for at in (0..side * side).filter(|at| is_set(bits, *at)) {
            plate.fill(super::Rect::new((at % side) as i32, (at / side) as i32, 1, 1), ink);
        }
    }
}

// True for a pixel within the disc that fills a side.
const fn is_in_disc((x, y): (usize, usize), side: usize) -> bool {
    // Twice the way from the middle, so that it is counted in whole numbers.
    let (across, down) = ((2 * x + 1).abs_diff(side), (2 * y + 1).abs_diff(side));
    across * across + down * down <= side * side
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: u32 = 0;
    const WHITE: u32 = 0xFFFF_FFFF;
    const BLACK: u32 = 0xFF00_0000;
    const GREEN: u32 = 0xFF20_8040;
    const SIDE: usize = 96;

    // A picture whose every pixel is told by how far it is from the middle.
    fn picture(colour: impl Fn(usize) -> u32) -> Vec<u32> {
        let way = |at: usize| at.abs_diff(SIDE / 2);
        (0..SIDE * SIDE).map(|at| colour(way(at % SIDE).max(way(at / SIDE)))).collect()
    }

    // The middle row of the largest side, from its left edge to its middle.
    fn row(pixels: &[u32]) -> Option<String> {
        let portrait = Portrait::from_pixels(pixels, SIDE)?;
        let side = SIDES[2];
        let mark = |x: usize| if is_set(portrait.side(2), side / 2 * side + x) { '#' } else { '.' };
        Some((2..side / 2).step_by(6).map(mark).collect())
    }

    use alloc::string::String;

    #[test]
    fn figure_is_lit_and_ground_clear() {
        let table: [(&str, Vec<u32>, &str); 8] = [
            ("a shape on a clear ground", picture(|way| if way < 32 { GREEN } else { CLEAR }), "..####"),
            ("a black one all the same", picture(|way| if way < 32 { BLACK } else { CLEAR }), "..####"),
            (
                "a light label within it is a hole",
                picture(|way| {
                    if way < 16 {
                        WHITE
                    } else if way < 32 {
                        GREEN
                    } else {
                        CLEAR
                    }
                }),
                "..##..",
            ),
            (
                "a rim of another tone lies about no detail",
                picture(|way| {
                    if way < 28 {
                        GREEN
                    } else if way < 32 {
                        WHITE
                    } else {
                        CLEAR
                    }
                }),
                "..####",
            ),
            (
                "but about one where it holds something",
                picture(|way| {
                    if (8..28).contains(&way) {
                        WHITE
                    } else if way < 32 {
                        GREEN
                    } else {
                        CLEAR
                    }
                }),
                "..#..#",
            ),
            ("light on dark", picture(|way| if way < 32 { WHITE } else { BLACK }), "..####"),
            ("dark on light", picture(|way| if way < 32 { BLACK } else { WHITE }), "..####"),
            ("a dark ring on light", picture(|way| if (16..32).contains(&way) { BLACK } else { WHITE }), "..##.."),
        ];
        for (name, pixels, lit) in table {
            assert_eq!(row(&pixels).as_deref(), Some(lit), "{name}");
        }
    }

    #[test]
    fn parts_of_two_tones_side_by_side_all_show() {
        // Bars with the clear ground between them, every other one white.
        let bar = |x: usize| {
            if x % 16 < 4 {
                CLEAR
            } else if (x / 16).is_multiple_of(2) {
                WHITE
            } else {
                GREEN
            }
        };
        let pixels: Vec<u32> = (0..SIDE * SIDE).map(|at| bar(at % SIDE)).collect();
        let portrait = Portrait::from_pixels(&pixels, SIDE).unwrap();
        let lit = (0..SIDES[2]).filter(|x| is_set(portrait.side(2), SIDES[2] / 2 * SIDES[2] + x)).count();
        assert_eq!(lit, 6 * 9, "three quarters of each of the six");
    }

    #[test]
    fn picture_that_shows_nothing_is_none() {
        for pixels in [vec![WHITE; SIDE * SIDE], vec![CLEAR; SIDE * SIDE], Vec::new(), vec![GREEN]] {
            assert_eq!(Portrait::from_pixels(&pixels, SIDE), None);
        }
        assert_eq!(Portrait::from_pixels(&[WHITE], 0), None);
    }

    #[test]
    fn kept_and_read_again() {
        let portrait = Portrait::from_pixels(&picture(|way| if way < 32 { GREEN } else { CLEAR }), SIDE).unwrap();
        assert_eq!(portrait.as_bytes().len(), PORTRAIT_BYTES);
        assert_eq!(Portrait::from_bytes(portrait.as_bytes()), Some(portrait));
        assert_eq!(Portrait::from_bytes(&[0; 7]), None);
    }
}
