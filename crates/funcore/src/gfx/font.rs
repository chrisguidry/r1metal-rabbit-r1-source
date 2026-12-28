//! Graticule Mono as the screen draws it: strikes of its font files, as `to_strike` makes them and `examples/glyphs.rs` writes them. A strike is five numbers (its characters' count, its cell's width and height, the columns a drawing reaches past the cell at either side, the rows above its baseline), its characters ascending, and each one's drawing: the share of every pixel its outline covers, 0 to 255, row by row.

use super::icon::quadratic;
use super::key::Key;
use super::mask::{Mask, SHADES};
use super::truetype::{Face, Outline};
use super::{Lettering, glyph};
use crate::base::bytes::le32;
use crate::base::math::ceil;
use alloc::vec::Vec;

const FIELDS: usize = 5;
const FIELD_BYTES: usize = size_of::<u32>();
const CODE_BYTES: usize = 3;
const FALLBACK: char = '?';
const QUOTE_SUBSTITUTES: [(char, char); 2] = [('\u{201F}', '"'), ('\u{201B}', '\'')];
const LATIN: usize = 1 << u8::BITS;
// A curve is filled as pieces that leave it by less than a shade's share of a pixel.
const FLAT: f32 = 1.0 / SHADES as f32;
/// The cells of the two fonts.
pub const CELLS: [(u32, u32); 2] = [(12, 24), (16, 32)];
/// The scales a font has a strike of its own for, drawn from the outline at that size.
pub const SCALES: [u32; 3] = [1, 2, 3];
/// The styles of the font files: the plain one, which has a strike at every scale, then those a lettering picks, strong, stressed and both.
pub const STYLES: [&str; 4] = ["Regular", "Bold", "Italic", "BoldItalic"];

macro_rules! asset {
    ($name:literal) => {
        include_bytes!(concat!("../../assets/graticule/", $name))
    };
}

// A font's strikes: the plain style's at each of `SCALES`, then the other styles' at the first.
struct Strikes {
    plain: [&'static [u8]; SCALES.len()],
    lettered: [&'static [u8]; STYLES.len() - 1],
}

static SMALL: Strikes = Strikes {
    plain: [asset!("regular-12x24.bin"), asset!("regular-24x48.bin"), asset!("regular-36x72.bin")],
    lettered: [asset!("bold-12x24.bin"), asset!("italic-12x24.bin"), asset!("bolditalic-12x24.bin")],
};
static LARGE: Strikes = Strikes {
    plain: [asset!("regular-16x32.bin"), asset!("regular-32x64.bin"), asset!("regular-48x96.bin")],
    lettered: [asset!("bold-16x32.bin"), asset!("italic-16x32.bin"), asset!("bolditalic-16x32.bin")],
};
static OUTLINES: [&[u8]; STYLES.len()] = [
    asset!("GraticuleMono-Regular.ttf"),
    asset!("GraticuleMono-Bold.ttf"),
    asset!("GraticuleMono-Italic.ttf"),
    asset!("GraticuleMono-BoldItalic.ttf"),
];

// Where a lettering's style stands among `STYLES`.
fn style(lettering: Lettering) -> usize {
    usize::from(lettering.is_strong) + 2 * usize::from(lettering.is_stressed)
}

// The font file a lettering is drawn from.
pub(crate) fn outlines(lettering: Lettering) -> &'static [u8] {
    OUTLINES[style(lettering)]
}

/// A font file's strike for a cell `scale` times as large, as the firmware reads it: every character's outline as the file has it, filled; none for a file not read or a glyph that leaves the cell's rows.
pub fn to_strike(file: &[u8], (width, height): (u32, u32), scale: u32) -> Option<Vec<u8>> {
    let face = Face::parse(file)?;
    let (cell, rows) = (width * scale, height * scale);
    let pixel = cell as f32 / f32::from(face.advance);
    // The baseline lies under the whole rows of the font's ascent in the cell, so that a flat foot ends on a row.
    let line = (i32::from(face.ascent) - i32::from(face.descent)).max(1);
    let baseline = scale * u32::try_from(i32::from(face.ascent) * height as i32 / line).ok()?;
    let outlines: Vec<(char, Outline)> =
        face.characters().map(|(character, glyph)| Some((character, face.outline(glyph)?))).collect::<Option<_>>()?;
    let past = |units: i32| ceil(units as f32 * pixel).max(0.0) as u32;
    let boxes = || outlines.iter().map(|(_, outline)| outline.bounds.map(i32::from));
    let reach = boxes().map(|[left, _, right, _]| past(-left).max(past(right - i32::from(face.advance)))).max()?;
    if boxes().any(|[_, bottom, _, top]| past(top) > baseline || past(-bottom) > rows - baseline) {
        return None;
    }
    let fields = [outlines.len() as u32, cell, rows, reach, baseline];
    let mut strike: Vec<u8> = fields.iter().flat_map(|field| field.to_le_bytes()).collect();
    for (character, _) in &outlines {
        strike.extend(&u32::from(*character).to_be_bytes()[size_of::<u32>() - CODE_BYTES..]);
    }
    let place = |(x, y): (f32, f32)| (reach as f32 + x * pixel, baseline as f32 - y * pixel);
    let (mut mask, mut points) = (Mask::new((cell + 2 * reach) as usize, rows as usize), Vec::new());
    for (_, outline) in &outlines {
        mask.clear();
        for contour in &outline.contours {
            points.clear();
            let mut from = contour.last().map_or((0.0, 0.0), |piece| place(piece.to));
            for piece in contour {
                let to = place(piece.to);
                match piece.control {
                    Some(control) => points.extend(quadratic(from, place(control), to, (1, FLAT))),
                    None => points.push(to),
                }
                from = to;
            }
            mask.outline(points.iter().copied());
        }
        strike.extend(mask.shades());
    }
    Some(strike)
}

#[derive(Clone, Copy)]
pub(super) struct Strike {
    codes: &'static [[u8; CODE_BYTES]],
    drawings: &'static [u8],
    width: u32,
    pub(crate) rows: usize,
    // The shares a row of a drawing: its cell's and its reach's at either side.
    pub(crate) columns: usize,
    pub(super) reach: i32,
    baseline: u32,
}

impl Strike {
    fn read(data: &'static [u8]) -> Option<Strike> {
        let field = |at: usize| le32(data, at * FIELD_BYTES).map(|value| value as usize);
        let (count, width, rows, reach, baseline) = (field(0)?, field(1)?, field(2)?, field(3)?, field(4)?);
        let columns = reach.checked_mul(2)?.checked_add(width)?;
        let (codes, drawings) = data.get(FIELDS * FIELD_BYTES..)?.split_at_checked(count.checked_mul(CODE_BYTES)?)?;
        let is_whole = count > 0 && width > 0 && rows > 0 && baseline <= rows;
        (is_whole && Some(drawings.len()) == count.checked_mul(columns)?.checked_mul(rows)).then_some(Strike {
            codes: codes.as_chunks().0,
            drawings,
            width: width as u32,
            rows,
            columns,
            reach: reach as i32,
            baseline: baseline as u32,
        })
    }

    fn find(&self, character: char) -> Option<usize> {
        let code = u32::from(character).to_be_bytes();
        self.codes.binary_search(code[size_of::<u32>() - CODE_BYTES..].first_chunk()?).ok()
    }

    // The drawing at a place among the strike's characters.
    pub(super) fn drawing(&self, place: usize) -> &'static [u8] {
        let bytes = self.columns * self.rows;
        &self.drawings[place * bytes..][..bytes]
    }
}

#[derive(Clone)]
pub(crate) struct Font {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) baseline: u32,
    plain: [Strike; SCALES.len()],
    lettered: [Strike; STYLES.len() - 1],
    latin: [u16; LATIN],
    pub(crate) id: u64,
}

impl Font {
    fn of(strikes: &Strikes) -> Option<Font> {
        let [first, twice, thrice] = strikes.plain.map(Strike::read);
        let [strong, stressed, both] = strikes.lettered.map(Strike::read);
        let (plain, lettered) = ([first?, twice?, thrice?], [strong?, stressed?, both?]);
        let base = plain[0];
        let is_of_font = |strike: &Strike, scale: u32| {
            let cell = (strike.width, strike.rows, strike.baseline);
            strike.codes == base.codes
                && cell == (base.width * scale, base.rows * scale as usize, base.baseline * scale)
        };
        let fits = plain.iter().zip(SCALES).all(|(strike, scale)| is_of_font(strike, scale))
            && lettered.iter().all(|strike| is_of_font(strike, SCALES[0]));
        let mut font = Font {
            width: base.width,
            height: base.rows as u32,
            baseline: base.baseline,
            plain,
            lettered,
            latin: [0; LATIN],
            id: Key::default().word(u64::from(base.width)).word(base.rows as u64).value(),
        };
        font.latin = core::array::from_fn(|code| font.find(char::from(code as u8)) as u16);
        fits.then_some(font)
    }

    fn substitute(&self, character: char) -> Option<char> {
        QUOTE_SUBSTITUTES
            .iter()
            .find(|(missing, _)| *missing == character)
            .map(|(_, plain)| *plain)
            .filter(|plain| !self.has(character) && self.has(*plain))
    }

    pub(super) fn ink_top(&self, characters: &str) -> u32 {
        let strike = &self.plain[0];
        let first = |character: char| {
            strike
                .drawing(self.place(character))
                .chunks(strike.columns)
                .position(|row| row.iter().any(|&share| share != 0))
        };
        characters.chars().filter_map(first).min().map_or(self.height, |row| row as u32)
    }

    pub(crate) fn text_width(&self, text: &str) -> i32 {
        glyph::cells_of(text) as i32 * self.width as i32
    }

    // The cells a room of that many pixels holds.
    pub(crate) fn cells(&self, room: i32) -> usize {
        (room / (self.width as i32).max(1)).max(0) as usize
    }

    pub(crate) fn has(&self, character: char) -> bool {
        self.plain[0].find(character).is_some()
    }

    pub(crate) fn can_draw(&self, character: char) -> bool {
        self.has(character) || self.substitute(character).is_some()
    }

    // The character whose letter is drawn for `character`: its own, the plain mark's for a quotation mark the font lacks, else the fallback's.
    pub(crate) fn drawn(&self, character: char) -> char {
        if self.has(character) { character } else { self.substitute(character).unwrap_or(FALLBACK) }
    }

    fn find(&self, character: char) -> usize {
        self.plain[0].find(self.drawn(character)).unwrap_or(0)
    }

    // Where a character's drawing lies in each of the font's strikes.
    pub(crate) fn place(&self, character: char) -> usize {
        self.latin.get(character as usize).map_or_else(|| self.find(character), |place| usize::from(*place))
    }

    // The strike text of a scale and lettering is drawn from, and the screen pixels a side each of its own takes: a lettering's style at its one size, the plain one at the scale where it has that strike.
    pub(super) fn strike(&self, scale: i32, lettering: Lettering) -> (&Strike, i32) {
        let grown = SCALES.iter().position(|own| i64::from(*own) == i64::from(scale));
        match (style(lettering).checked_sub(1), grown) {
            (Some(lettered), _) => (&self.lettered[lettered], scale),
            (None, Some(grown)) => (&self.plain[grown], 1),
            (None, None) => (&self.plain[0], scale),
        }
    }
}

pub(crate) fn graticule_12x24() -> Font {
    Font::of(&SMALL).expect("embedded font is valid")
}

pub(crate) fn graticule_16x32() -> Font {
    Font::of(&LARGE).expect("embedded font is valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRONG: Lettering = Lettering { is_strong: true, is_stressed: false };
    const STRESSED: Lettering = Lettering { is_strong: false, is_stressed: true };

    fn drawing(font: &Font, character: char) -> &'static [u8] {
        font.plain[0].drawing(font.place(character))
    }

    #[test]
    fn strikes_are_the_files_outlines() {
        for (strikes, cell) in [&SMALL, &LARGE].into_iter().zip(CELLS) {
            for (held, scale) in strikes.plain.into_iter().zip(SCALES) {
                let made = to_strike(OUTLINES[0], cell, scale).expect("the file's strike");
                assert!(made == held, "{cell:?} at {scale}: the strike kept is the one the plain file gives");
            }
            for (held, file) in strikes.lettered.into_iter().zip(&OUTLINES[1..]) {
                let made = to_strike(file, cell, SCALES[0]).expect("the file's strike");
                assert!(made == held, "{cell:?}: the strike kept is the one its style's file gives");
            }
        }
        assert_eq!(to_strike(b"nope", CELLS[0], 1), None, "no font file");
        assert_eq!(to_strike(OUTLINES[0], (12, 16), 1), None, "a cell its letters leave at the foot");
    }

    #[test]
    fn embedded_fonts_cover_ascii_and_german() {
        for (font, (width, height)) in [graticule_12x24(), graticule_16x32()].into_iter().zip(CELLS) {
            assert_eq!((font.width, font.height), (width, height));
            assert_eq!(drawing(&font, 'A').len(), (width * height) as usize, "a share a pixel of its cell");
            for character in (' '..='~').chain("äöüÄÖÜß".chars()) {
                assert!(font.has(character), "missing {character:?}");
            }
            assert_ne!(drawing(&font, 'A'), drawing(&font, 'B'));
            assert!(drawing(&font, ' ').iter().all(|&share| share == 0));
            let shares = drawing(&font, 'H');
            assert!(
                shares.contains(&0xFF) && shares.iter().any(|share| !matches!(share, 0 | 0xFF)),
                "an upright stroke covers pixels whole and, at its edges, in part"
            );
        }
        assert_eq!((graticule_12x24().baseline, graticule_16x32().baseline), (19, 25), "the ascent's whole rows");
    }

    #[test]
    fn ink_top_rows() {
        let (large, small) = (graticule_16x32(), graticule_12x24());
        assert_eq!(large.ink_top("0123456789:"), 6, "the digits of the clock begin six rows down their cell");
        assert_eq!((large.ink_top(" "), large.ink_top("")), (32, 32), "nothing lit, nothing above it");
        assert!(small.ink_top("y") > small.ink_top("d") && small.ink_top(":0") == small.ink_top("0"));
    }

    #[test]
    fn text_widths() {
        let (small, large) = (graticule_12x24(), graticule_16x32());
        assert_eq!((small.text_width("ab"), large.text_width("ab"), small.text_width("")), (24, 32, 0));
        assert_eq!(
            small.text_width("a\u{1F600}\u{200B}\u{4E2D}"),
            5 * 12,
            "a letter takes a cell, an emoji and a wide drawing two each, what is drawn as nothing none"
        );
    }

    #[test]
    fn latin_table_matches_strike() {
        for font in [graticule_12x24(), graticule_16x32()] {
            for character in (0..=u8::MAX).map(char::from) {
                assert_eq!(font.place(character), font.find(character), "{character:?}");
            }
            let missing = (0..=u8::MAX).map(char::from).find(|character| !font.has(*character));
            let missing = missing.expect("one the font lacks");
            assert_eq!(font.place(missing), font.place('?'), "{missing:?}, which the font lacks, as `?`");
            assert_eq!(font.place('\u{20AC}'), font.find('\u{20AC}'), "a character past the table");
        }
    }

    #[test]
    fn missing_quote_substituted() {
        for font in [graticule_12x24(), graticule_16x32()] {
            for (missing, plain) in [('\u{201F}', '"'), ('\u{201B}', '\'')] {
                assert!(!font.has(missing) && font.can_draw(missing), "{missing:?} is none of the font's, and drawn");
                assert_eq!((font.place(missing), font.drawn(missing)), (font.place(plain), plain), "{missing:?}");
            }
            for own in ['\u{201C}', '\u{201D}', '\u{201E}', '\u{2018}', '\u{2019}', '\u{201A}'] {
                assert!(font.has(own) && font.place(own) != font.place('?') && font.drawn(own) == own, "{own:?}");
            }
            assert!(
                !font.can_draw('\u{1F407}') && font.place('\u{1F407}') == font.place('?'),
                "anything else the font lacks is no quotation mark, and drawn as `?`"
            );
        }
    }

    #[test]
    fn strikes_by_scale_and_lettering() {
        let lit = |strike: &Strike, font: &Font| -> u32 {
            strike.drawing(font.place('H')).iter().map(|share| u32::from(*share)).sum()
        };
        for font in [graticule_12x24(), graticule_16x32()] {
            let plain = Lettering::default();
            let (own, zoom) = font.strike(1, plain);
            assert_eq!((own.columns, own.rows, own.reach, zoom), (font.width as usize, font.height as usize, 0, 1));
            for scale in [2, 3] {
                let (grown, zoom) = font.strike(scale, plain);
                assert_eq!(
                    (grown.columns, grown.rows, zoom),
                    ((font.width as i32 * scale) as usize, (font.height as i32 * scale) as usize, 1),
                    "a scale the font has a strike for is drawn from the outline at that size"
                );
            }
            let (squares, zoom) = font.strike(4, plain);
            assert_eq!((squares.rows, zoom), (font.height as usize, 4), "any other in squares of the first");
            let (strong, _) = font.strike(1, STRONG);
            assert!(strong.reach == 0 && lit(strong, &font) > lit(own, &font), "the strong style's strokes cover more");
            let (stressed, _) = font.strike(1, STRESSED);
            assert!(
                stressed.reach > 0 && stressed.columns == (font.width as i32 + 2 * stressed.reach) as usize,
                "the stressed style's letters hang over their cell at either side"
            );
            let both = Lettering { is_strong: true, is_stressed: true };
            assert!(lit(font.strike(1, both).0, &font) > lit(stressed, &font));
            assert_eq!(font.strike(2, STRONG).1, 2, "a lettering has one size, drawn in squares where it is scaled");
        }
        assert_eq!(
            [Lettering::default(), STRONG, STRESSED].map(|lettering| outlines(lettering).is_empty()),
            [false; 3],
            "and a font file each"
        );
    }

    #[test]
    fn rejects_other_strikes() {
        let one = |fields: [u32; FIELDS], rest: usize| -> &'static [u8] {
            let bytes = fields.iter().flat_map(|field| field.to_le_bytes()).chain(core::iter::repeat_n(0, rest));
            bytes.collect::<Vec<u8>>().leak()
        };
        assert!(Strike::read(b"nope").is_none());
        assert!(Strike::read(one([1, 2, 2, 1, 1], CODE_BYTES + 8)).is_some(), "a cell of two and one at either side");
        for (fields, rest, what) in [
            ([1, 2, 2, 1, 1], CODE_BYTES + 7, "a drawing cut short"),
            ([1, 0, 2, 0, 1], CODE_BYTES, "no width"),
            ([1, 2, 0, 0, 0], CODE_BYTES, "no height"),
            ([0, 2, 2, 0, 1], 0, "no character"),
            ([1, 2, 2, 0, 3], CODE_BYTES + 4, "a baseline under its rows"),
            ([u32::MAX, u32::MAX, u32::MAX, u32::MAX, 0], CODE_BYTES, "sizes past any file"),
        ] {
            assert!(Strike::read(one(fields, rest)).is_none(), "{what}");
        }
    }
}
