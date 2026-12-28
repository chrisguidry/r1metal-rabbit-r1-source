//! TrueType font files as far as Graticule's hold: a character map of format 4 that lists no glyphs, glyphs' places of two bytes and the outlines of simple glyphs; any other form is refused.

use crate::base::bytes::{be16, be32};
use alloc::vec::Vec;

const TABLES: usize = 12;
const TABLE_BYTES: usize = 16;
const UNITS: usize = 18;
const LONG_OFFSETS: usize = 50;
const GLYPH_COUNT: usize = 4;
const ASCENT: usize = 4;
const DESCENT: usize = 6;
const WIDEST_ADVANCE: usize = 10;
const SUBTABLES: usize = 4;
const SUBTABLE_BYTES: usize = 8;
const SEGMENTED: u16 = 4;
const SEGMENT_BYTES: usize = 6;
const SEGMENTS: usize = 14;
const LAST_CODE: u32 = 0xFFFF;
const BOX: usize = 2;
const ENDS: usize = 10;
const ON_CURVE: u8 = 1;
const X_SHORT: u8 = 2;
const Y_SHORT: u8 = 4;
const REPEATED: u8 = 8;
const X_SAME: u8 = 16;
const Y_SAME: u8 = 32;

// A piece of a contour, from where the piece before it ends: a line, or a quadratic curve by its control point.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Piece {
    pub(crate) control: Option<(f32, f32)>,
    pub(crate) to: (f32, f32),
}

// A glyph's box, left, bottom, right and top, and its closed contours in font units, y upward; a contour begins where its last piece ends.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Outline {
    pub(crate) bounds: [i16; 4],
    pub(crate) contours: Vec<Vec<Piece>>,
}

/// A font file's tables.
#[derive(Clone, Copy)]
pub struct Face<'a> {
    map: &'a [u8],
    places: &'a [u8],
    glyphs: &'a [u8],
    count: u16,
    // The units of an em.
    pub(crate) units: u16,
    // The widest advance, every glyph's in a font of fixed pitch.
    pub(crate) advance: u16,
    // The units a line reaches over its baseline, and under it, a negative number.
    pub(super) ascent: i16,
    pub(super) descent: i16,
}

fn middle(one: (f32, f32), other: (f32, f32)) -> (f32, f32) {
    ((one.0 + other.0) / 2.0, (one.1 + other.1) / 2.0)
}

// A contour's points, each on its curve or a control between two that are, as pieces: two controls in a row have a point of the curve half way between them.
fn to_pieces(points: &[((f32, f32), bool)]) -> Vec<Piece> {
    let Some(&(last, is_last_on)) = points.last() else {
        return Vec::new();
    };
    let (first, is_first_on) = points[0];
    let start = if is_first_on {
        first
    } else if is_last_on {
        last
    } else {
        middle(last, first)
    };
    let (mut pieces, mut control) = (Vec::with_capacity(points.len() + 1), None);
    for &(point, is_on) in points {
        match (is_on, control.take()) {
            (true, held) => pieces.push(Piece { control: held, to: point }),
            (false, Some(held)) => {
                pieces.push(Piece { control: Some(held), to: middle(held, point) });
                control = Some(point);
            }
            (false, None) => control = Some(point),
        }
    }
    if control.is_some() || pieces.last().is_some_and(|piece| piece.to != start) {
        pieces.push(Piece { control, to: start });
    }
    // A contour that begins on its first point has that point as a piece of no length at its head.
    if is_first_on && pieces.len() > 1 {
        pieces.remove(0);
    }
    pieces
}

// The glyph a segment's delta gives a character, none where that is glyph 0, which stands for what a file lacks.
fn to_glyph(code: u32, delta: u16) -> Option<u16> {
    Some((code as u16).wrapping_add(delta)).filter(|glyph| *glyph != 0)
}

impl<'a> Face<'a> {
    pub fn parse(data: &'a [u8]) -> Option<Face<'a>> {
        let table = |name: &[u8; 4]| {
            let records = data.get(TABLES..)?.as_chunks::<TABLE_BYTES>().0.iter().take(usize::from(be16(data, 4)?));
            let record = records.into_iter().find(|record| record[..4] == name[..])?;
            let (offset, length) = (be32(record, 8)? as usize, be32(record, 12)? as usize);
            data.get(offset..offset.checked_add(length)?)
        };
        let (head, map, line) = (table(b"head")?, table(b"cmap")?, table(b"hhea")?);
        let subtables = map.get(SUBTABLES..)?.as_chunks::<SUBTABLE_BYTES>().0.iter().take(usize::from(be16(map, 2)?));
        let segmented = subtables
            .filter_map(|record| map.get(be32(record, 4)? as usize..))
            .find(|subtable| be16(subtable, 0) == Some(SEGMENTED))?;
        // The last of a map's four lists tells where each segment lists its glyphs, nought where its delta gives them.
        let bytes = usize::from(be16(segmented, SEGMENT_BYTES)?);
        let listed = segmented.get(SEGMENTS + 2 + 3 * bytes..)?.get(..bytes)?;
        if be16(head, LONG_OFFSETS)? != 0 || listed.iter().any(|byte| *byte != 0) {
            return None;
        }
        Some(Face {
            map: segmented,
            places: table(b"loca")?,
            glyphs: table(b"glyf")?,
            count: be16(table(b"maxp")?, GLYPH_COUNT)?,
            units: be16(head, UNITS)?,
            advance: be16(line, WIDEST_ADVANCE)?,
            ascent: be16(line, ASCENT)? as i16,
            descent: be16(line, DESCENT)? as i16,
        })
    }

    // A segment of the character map: its first and last character, and the delta from a character to its glyph.
    fn segment(&self, at: usize) -> Option<(u32, u32, u16)> {
        let bytes = usize::from(be16(self.map, SEGMENT_BYTES)?);
        let field = |list: usize| be16(self.map, SEGMENTS + list * bytes + 2 * at + if list > 0 { 2 } else { 0 });
        let (last, first, delta) = (field(0).filter(|_| 2 * at < bytes)?, field(1)?, field(2)?);
        Some((u32::from(first), u32::from(last), delta))
    }

    /// Every character the file draws with its glyph, ascending.
    pub fn characters(&self) -> impl Iterator<Item = (char, u16)> + '_ {
        (0..).map_while(|at| self.segment(at)).flat_map(|(first, last, delta)| {
            (first..=last.min(LAST_CODE - 1))
                .filter_map(move |code| Some((char::from_u32(code)?, to_glyph(code, delta)?)))
        })
    }

    pub(crate) fn glyph(&self, character: char) -> Option<u16> {
        let code = u32::from(character);
        let (first, _, delta) = (0..).map_while(|at| self.segment(at)).find(|(_, last, _)| *last >= code)?;
        to_glyph(code, delta).filter(|_| first <= code && code < LAST_CODE)
    }

    fn place(&self, glyph: u16) -> Option<usize> {
        Some(2 * usize::from(be16(self.places, 2 * usize::from(glyph))?))
    }

    // A glyph's outline, of no contour where it draws nothing; none for a glyph the file lacks or one made of other glyphs.
    pub(crate) fn outline(&self, glyph: u16) -> Option<Outline> {
        let data = self.glyphs.get(self.place(glyph).filter(|_| glyph < self.count)?..self.place(glyph + 1)?)?;
        if data.is_empty() {
            return Some(Outline::default());
        }
        let contours = usize::try_from(be16(data, 0)? as i16).ok()?;
        let bounds = [0, 1, 2, 3].map(|side| be16(data, BOX + 2 * side).map_or(0, |edge| edge as i16));
        let ends: Vec<usize> =
            (0..contours).map(|at| be16(data, ENDS + 2 * at).map(usize::from)).collect::<Option<_>>()?;
        let count = ends.last().map_or(0, |last| last + 1);
        let mut rest = data.get(ENDS + 2 * contours..)?;
        rest = rest.get(2 + usize::from(be16(rest, 0)?)..)?;
        let mut flags = Vec::with_capacity(count);
        while flags.len() < count {
            let (&flag, after) = rest.split_first()?;
            rest = after;
            let mut times = 1;
            if flag & REPEATED != 0 {
                let (&more, after) = rest.split_first()?;
                (rest, times) = (after, 1 + usize::from(more));
            }
            flags.extend(core::iter::repeat_n(flag, times));
        }
        flags.truncate(count);
        let mut axis = |short: u8, same: u8| {
            let mut at = 0i32;
            let steps = flags.iter().map(|flag| {
                let step = match (flag & short != 0, flag & same != 0) {
                    (true, is_positive) => {
                        let (&size, after) = rest.split_first()?;
                        rest = after;
                        if is_positive { i32::from(size) } else { -i32::from(size) }
                    }
                    (false, true) => 0,
                    (false, false) => {
                        let step = be16(rest, 0)? as i16;
                        rest = rest.get(2..)?;
                        i32::from(step)
                    }
                };
                at += step;
                Some(at as f32)
            });
            steps.collect::<Option<Vec<f32>>>()
        };
        let (across, up) = (axis(X_SHORT, X_SAME)?, axis(Y_SHORT, Y_SAME)?);
        let points: Vec<((f32, f32), bool)> =
            (0..count).map(|at| ((across[at], up[at]), flags[at] & ON_CURVE != 0)).collect();
        let starts = core::iter::once(0).chain(ends.iter().map(|end| end + 1));
        let contours = starts.zip(&ends).map(|(start, end)| points.get(start..=*end).map(to_pieces));
        Some(Outline { bounds, contours: contours.collect::<Option<_>>()? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Lettering;
    use crate::gfx::font::outlines;

    fn regular() -> Face<'static> {
        Face::parse(outlines(Lettering::default())).expect("the embedded file is read")
    }

    #[test]
    fn contour_points_as_pieces() {
        let (on, off) = (|x: f32, y: f32| ((x, y), true), |x: f32, y: f32| ((x, y), false));
        let line = |x: f32, y: f32| Piece { control: None, to: (x, y) };
        let curve = |cx: f32, cy: f32, x: f32, y: f32| Piece { control: Some((cx, cy)), to: (x, y) };
        assert_eq!(
            to_pieces(&[on(0.0, 0.0), on(4.0, 0.0), on(4.0, 4.0)]),
            [line(4.0, 0.0), line(4.0, 4.0), line(0.0, 0.0)],
            "points of the curve alone are joined by lines, the last to the first"
        );
        assert_eq!(
            to_pieces(&[on(0.0, 0.0), off(4.0, 0.0), on(4.0, 4.0), off(0.0, 4.0)]),
            [curve(4.0, 0.0, 4.0, 4.0), curve(0.0, 4.0, 0.0, 0.0)],
            "a control between two points bends the piece between them, the closing one too"
        );
        assert_eq!(
            to_pieces(&[off(0.0, 0.0), off(4.0, 0.0), off(4.0, 4.0), off(0.0, 4.0)]),
            [
                curve(0.0, 0.0, 2.0, 0.0),
                curve(4.0, 0.0, 4.0, 2.0),
                curve(4.0, 4.0, 2.0, 4.0),
                curve(0.0, 4.0, 0.0, 2.0)
            ],
            "controls alone have a point of the curve half way between each two, and begin half way from the last"
        );
        assert_eq!(
            to_pieces(&[off(2.0, 0.0), on(4.0, 2.0), on(0.0, 2.0)]),
            [curve(2.0, 0.0, 4.0, 2.0), line(0.0, 2.0)],
            "one that begins on a control begins at its last point"
        );
        assert!(to_pieces(&[]).is_empty());
    }

    #[test]
    fn characters_and_glyphs() {
        let face = regular();
        assert_eq!((face.units, face.advance), (1000, 600), "an em of 1000 units, a cell of 600");
        assert_eq!((face.ascent, face.descent), (960, -240), "and a line twice the cell's width");
        let characters: Vec<(char, u16)> = face.characters().collect();
        assert_eq!(characters.len(), 228);
        assert!(characters.windows(2).all(|pair| pair[0].0 < pair[1].0), "ascending, each once");
        for (character, glyph) in &characters {
            assert_eq!(face.glyph(*character), Some(*glyph), "{character:?}");
            assert!(face.outline(*glyph).is_some(), "{character:?} has an outline");
        }
        assert_eq!((characters[0], face.glyph('A')), ((' ', 1), Some(34)), "the glyphs in the characters' order");
        for none in ['\u{1F}', '\u{7F}', '\u{100}', '\u{2500}', '\u{FFFF}', '\u{1F600}'] {
            assert_eq!(face.glyph(none), None, "{none:?}");
        }
    }

    #[test]
    fn outlines_in_their_boxes() {
        let face = regular();
        let space = face.outline(face.glyph(' ').unwrap()).unwrap();
        assert!(space.contours.is_empty(), "a space draws nothing");
        let dash = face.outline(face.glyph('-').unwrap()).unwrap();
        assert_eq!(dash.contours.len(), 1);
        assert!(dash.contours[0].len() == 4 && dash.contours[0].iter().all(|piece| piece.control.is_none()));
        assert_eq!((dash.bounds[0], dash.bounds[2]), (128, 472), "a level stroke from 128 to 472");
        let ring = face.outline(face.glyph('o').unwrap()).unwrap();
        assert_eq!(ring.contours.len(), 2, "a ring is an outline about a hole");
        // Twice the area a contour's points enclose, signed by the way it runs.
        let turn = |contour: &Vec<Piece>| {
            let points = contour.iter().map(|piece| piece.to);
            points.clone().zip(points.cycle().skip(1)).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f32>()
        };
        assert!(turn(&ring.contours[0]) * turn(&ring.contours[1]) < 0.0, "which runs the other way round");
        for (character, glyph) in face.characters() {
            let outline = face.outline(glyph).unwrap();
            let [left, bottom, right, top] = outline.bounds.map(f32::from);
            for contour in &outline.contours {
                assert!(contour.len() >= 2, "{character:?}: a contour encloses something");
                assert!(
                    contour.iter().all(|piece| {
                        let (x, y) = piece.to;
                        x >= left && x <= right && y >= bottom && y <= top
                    }),
                    "{character:?}: every point of its curves lies in its box"
                );
            }
        }
        assert_eq!(face.outline(229), None, "a glyph past the file's last");
    }

    #[test]
    fn every_face_reads() {
        for (is_strong, is_stressed) in [(false, false), (true, false), (false, true), (true, true)] {
            let face = Face::parse(outlines(Lettering { is_strong, is_stressed })).expect("the embedded file is read");
            assert_eq!((face.characters().count(), face.advance), (228, 600));
        }
    }

    #[test]
    fn refuses_other_files() {
        assert!(Face::parse(b"nope").is_none());
        let file = outlines(Lettering::default());
        assert!(Face::parse(&file[..TABLES + TABLE_BYTES]).is_none(), "a file cut short");
        let is_read_with = |at: usize, bytes: &[u8]| {
            let mut other = file.to_vec();
            other[at..at + bytes.len()].copy_from_slice(bytes);
            Face::parse(&other).is_some()
        };
        let place = |part: &[u8]| file.windows(part.len()).position(|other| other == part).expect("a part of the file");
        assert!(!is_read_with(place(b"glyf"), b"CFF "), "outlines of another kind");
        let head = be32(file, place(b"head") + 8).expect("where the table lies") as usize;
        assert!(!is_read_with(head + LONG_OFFSETS, &[0, 1]), "glyphs' places of four bytes");
        let map = regular().map;
        let lists = place(map) + SEGMENTS + 2 + 3 * usize::from(be16(map, SEGMENT_BYTES).expect("a list's length"));
        assert!(!is_read_with(lists, &[0, 2]), "a segment that lists its glyphs");
    }
}
