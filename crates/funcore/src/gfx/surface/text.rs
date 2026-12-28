use super::{Surface, halves, to_weight, toward_halves};
use crate::base::pixel::Color;
use crate::gfx::Rect;
use crate::gfx::emoji::Emoji;
use crate::gfx::font::{Font, Strike};
use crate::gfx::glyph::{self, Glyph};
use crate::gfx::unifont::{self, Drawing};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Lettering {
    pub(crate) is_strong: bool,
    pub(crate) is_stressed: bool,
}

impl Surface<'_> {
    // Writes over what the surface holds: a letter's ink is mixed into the pixels its outline covers in part.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn text(
        &mut self,
        within: Rect,
        font: &Font,
        (x, y): (i32, i32),
        text: &str,
        ink: Color,
        scale: i32,
        lettering: Lettering,
    ) -> i32 {
        let scale = scale.max(1);
        let (strike, zoom) = font.strike(scale, lettering);
        let (cell, height, reach) = (font.width as i32 * scale, font.height as i32 * scale, strike.reach * zoom);
        let after = x + font.text_width(text) * scale;
        let Some(visible) = self.to_visible(Rect::new(x - reach, y, after - x + 2 * reach, height), within) else {
            return after;
        };
        let mut pen = x;
        for (glyph, character, _) in glyph::glyphs(text.chars()) {
            // No letter reaches further left of its pen than its strike's reach, so none from here on is visible.
            if pen - reach >= visible.right() {
                break;
            }
            let width = glyph.cells() as i32 * cell;
            let place = Rect::new(pen, y, width, height);
            match glyph {
                Glyph::Emoji(emoji) => self.emoji_within(visible, place, &emoji),
                Glyph::Drawing(drawing) => self.drawing_within(visible, place, &drawing, ink, scale),
                Glyph::Letter if pen + width + reach > visible.x => {
                    self.letter_within(
                        visible,
                        (pen - reach, y),
                        strike.drawing(font.place(character)),
                        strike,
                        zoom,
                        ink,
                    );
                }
                Glyph::Letter | Glyph::Nothing => {}
            }
            pen += width;
        }
        after
    }

    // A letter's drawing from its top left corner, each share over `zoom` screen pixels a side: the ink where a pixel is covered whole, mixed into what lies there by the share where it is covered in part.
    fn letter_within(
        &mut self,
        visible: Rect,
        (left, top): (i32, i32),
        shares: &[u8],
        strike: &Strike,
        zoom: i32,
        ink: Color,
    ) {
        let (word, columns) = (self.format.pack(ink), strike.columns as i32);
        let over = halves(word);
        let shade = |pixel: &mut u32, share: u8| match share {
            0 => {}
            u8::MAX => *pixel = word,
            share => *pixel = toward_halves(*pixel, over, to_weight(share)),
        };
        if zoom == 1 {
            let rows = (visible.y - top).max(0)..(visible.bottom() - top).min(strike.rows as i32);
            let across = (visible.x - left).max(0)..(visible.right() - left).min(columns);
            for row in rows.filter(|_| across.start < across.end) {
                let line = &shares[(row * columns) as usize..][across.start as usize..across.end as usize];
                let at = (top + row) as usize * self.stride + (left + across.start) as usize;
                self.pixels[at..at + line.len()].iter_mut().zip(line).for_each(|(pixel, share)| shade(pixel, *share));
            }
            return;
        }
        for (row, line) in shares.chunks(strike.columns).enumerate() {
            for (column, share) in line.iter().enumerate().filter(|(_, share)| **share != 0) {
                let square = Rect::new(left + column as i32 * zoom, top + row as i32 * zoom, zoom, zoom);
                let Some(part) = square.clip(visible) else {
                    continue;
                };
                for y in part.y..part.bottom() {
                    let at = y as usize * self.stride + part.x as usize;
                    self.pixels[at..at + part.w as usize].iter_mut().for_each(|pixel| shade(pixel, *share));
                }
            }
        }
    }

    // A drawing grown as tall as its cells, `scale` screen pixels to each of its own.
    fn drawing_within(&mut self, within: Rect, place: Rect, drawing: &Drawing, ink: Color, scale: i32) {
        let side = (place.h / scale.max(1)).clamp(0, unifont::GROWN_ROWS as i32) as usize;
        // A grown row is a word: what it lights lies within that many columns of the drawing's rows.
        let drawn = Rect::new(place.x, place.y, u32::BITS as i32 * scale, side as i32 * scale);
        if drawn.clip(within).is_none() {
            return;
        }
        for (row, bits) in drawing.grown(side).into_iter().take(side).enumerate() {
            for (first, run) in unifont::runs(bits) {
                let square =
                    Rect::new(place.x + first as i32 * scale, place.y + row as i32 * scale, run as i32 * scale, scale);
                if let Some(visible) = square.clip(within) {
                    self.fill(visible, ink);
                }
            }
        }
    }

    // An emoji's picture in its own colours, each run of one colour a fill, the ground left where it has none.
    fn emoji_within(&mut self, within: Rect, place: Rect, emoji: &Emoji) {
        let side = Emoji::side(place.h);
        let scale = (place.w / side as i32).min(place.h / side as i32).max(1);
        let left = place.x + (place.w - side as i32 * scale) / 2;
        let top = place.y + (place.h - side as i32 * scale) / 2;
        if Rect::new(left, top, side as i32 * scale, side as i32 * scale).clip(within).is_none() {
            return;
        }
        for row in 0..side {
            let mut first = 0;
            while first < side {
                let colour = emoji.pixel(side, first, row);
                let run = (first..side).take_while(|x| emoji.pixel(side, *x, row) == colour).count();
                let square =
                    Rect::new(left + first as i32 * scale, top + row as i32 * scale, run as i32 * scale, scale);
                if let (Some(colour), Some(visible)) = (colour, square.clip(within)) {
                    self.fill(visible, colour);
                }
                first += run;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::font::{graticule_12x24, graticule_16x32};
    use crate::gfx::support::{RGBX, speckle};
    use crate::gfx::surface::WHITE;
    use alloc::vec;
    use alloc::vec::Vec;

    const STRONG: Lettering = Lettering { is_strong: true, is_stressed: false };
    const STRESSED: Lettering = Lettering { is_strong: false, is_stressed: true };

    // A pixel word with another mixed into it by a share of 255, each byte by itself: none at 0, the other at 255.
    fn mixed(under: u32, over: u32, share: u8) -> u32 {
        let weight = u32::from(share) + u32::from(share >> 7);
        let byte = |at: u32| ((under >> at & 0xFF) * (256 - weight) + (over >> at & 0xFF) * weight) >> 8 << at;
        byte(0) | byte(8) | byte(16) | byte(24)
    }

    #[test]
    fn lettering_draws_other_styles() {
        const WIDTH: usize = 64;
        let font = graticule_12x24();
        let lettered = |lettering: Lettering| {
            let mut memory = vec![0u32; WIDTH * 24];
            let mut surface = Surface::new(&mut memory, WIDTH as u32, 24, WIDTH, RGBX).unwrap();
            assert_eq!(
                surface.text(surface.bounds(), &font, (12, 0), "Hg", WHITE, 1, lettering),
                36,
                "a lettering moves no letter from its cell"
            );
            memory
        };
        let (plain, strong, stressed) = (lettered(Lettering::default()), lettered(STRONG), lettered(STRESSED));
        let lit = |memory: &[u32]| memory.iter().map(|pixel| u64::from(pixel & 0xFF)).sum::<u64>();
        assert!(lit(&strong) > lit(&plain), "the strong style's strokes cover more");
        assert!(stressed != plain && stressed != strong, "the stressed style is drawn of a file of its own");
        let reach = font.strike(1, STRESSED).0.reach as usize;
        let is_outside = |at: usize| !(12 - reach..36 + reach).contains(&(at % WIDTH));
        assert!(
            (0..WIDTH * 24).all(|at| !is_outside(at) || stressed[at] == 0),
            "and hangs over its cells by no more than its strike's reach"
        );
        assert!((0..WIDTH * 24).all(|at| (12..36).contains(&(at % WIDTH)) || plain[at] == 0 && strong[at] == 0));
    }

    #[allow(clippy::too_many_arguments)]
    fn by_pixels(
        surface: &mut Surface<'_>,
        within: Rect,
        font: &Font,
        x: i32,
        y: i32,
        text: &str,
        ink: Color,
        lettering: Lettering,
    ) {
        let (strike, _) = font.strike(1, lettering);
        let Some(visible) = within.clip(surface.bounds()) else {
            return;
        };
        let word = surface.format.pack(ink);
        for (place, character) in text.chars().enumerate() {
            let left = x + place as i32 * font.width as i32 - strike.reach;
            for (at, share) in strike.drawing(font.place(character)).iter().enumerate() {
                let (pixel_x, pixel_y) = (left + (at % strike.columns) as i32, y + (at / strike.columns) as i32);
                if visible.contains(pixel_x, pixel_y) {
                    let pixel = &mut surface.pixels[pixel_y as usize * surface.stride + pixel_x as usize];
                    *pixel = mixed(*pixel, word, *share);
                }
            }
        }
    }

    #[test]
    fn letters_mixed_by_their_shares() {
        const WIDTH: u32 = 200;
        const STRIDE: usize = 211;
        let places: [(i32, i32, Rect); 6] = [
            (0, 0, Rect::new(0, 0, 200, 40)),
            (3, 4, Rect::new(5, 3, 37, 11)),
            (-7, -5, Rect::new(0, 0, 200, 40)),
            (170, 20, Rect::new(0, 0, 200, 40)),
            (-30, 9, Rect::new(-50, -50, 500, 500)),
            (12, -40, Rect::new(0, 0, 200, 40)),
        ];
        let ink = Color(0xFF_B000);
        let ground: Vec<u32> = (0..STRIDE as u32 * 40).map(speckle).collect();
        for font in [graticule_12x24(), graticule_16x32()] {
            let is_letter = |character: &char| {
                font.has(*character)
                    && glyph::glyphs([*character].into_iter()).next().map(|read| read.0) == Some(Glyph::Letter)
            };
            let letters: Vec<char> = (0x20u32..0x2600).filter_map(char::from_u32).filter(is_letter).collect();
            assert!(letters.len() > 200, "the letters the font draws: {}", letters.len());
            for line in letters.chunks(17) {
                let line: alloc::string::String = line.iter().collect();
                for (x, y, within) in places {
                    for (is_strong, is_stressed) in [(false, false), (true, false), (false, true), (true, true)] {
                        let lettering = Lettering { is_strong, is_stressed };
                        let (mut drawn, mut truth) = (ground.clone(), ground.clone());
                        let mut surface = Surface::new(&mut drawn, WIDTH, 40, STRIDE, RGBX).unwrap();
                        let after = surface.text(within, &font, (x, y), &line, ink, 1, lettering);
                        by_pixels(
                            &mut Surface::new(&mut truth, WIDTH, 40, STRIDE, RGBX).unwrap(),
                            within,
                            &font,
                            x,
                            y,
                            &line,
                            ink,
                            lettering,
                        );
                        assert!(drawn == truth, "{line:?} at ({x}, {y}) within {within:?}, {lettering:?}");
                        assert_eq!(after, x + line.chars().count() as i32 * font.width as i32);
                    }
                }
            }
        }
        assert_eq!(
            [0, 128, 255].map(|share| mixed(0x0040_6080, 0x00FF_B000, share)),
            [0x0040_6080, 0x00A0_883F, 0x00FF_B000],
            "what lies under a letter where it covers none of a pixel, half way where it covers half, the ink where all"
        );
    }

    #[test]
    fn drawing_in_two_cells() {
        let Some((Glyph::Drawing(sign), _, _)) = glyph::glyphs("\u{4E2D}".chars()).next() else {
            panic!("a character the font lacks is Unifont's drawing")
        };
        for (font, scale) in [(graticule_12x24(), 1), (graticule_16x32(), 1), (graticule_12x24(), 2)] {
            let (cell, height) = (font.width as i32 * scale, font.height as i32 * scale);
            let (width, grown) = (3 * cell, sign.grown(font.height as usize));
            let (mut memory, mut alone) = (vec![0u32; (width * height) as usize], vec![0u32; (cell * height) as usize]);
            let plain = Lettering::default();
            let mut surface = Surface::new(&mut memory, width as u32, height as u32, width as usize, RGBX).unwrap();
            assert_eq!(
                surface.text(surface.bounds(), &font, (0, 0), "\u{4E2D}\u{200B}A", WHITE, scale, plain),
                width,
                "two cells, none and one"
            );
            let mut letter = Surface::new(&mut alone, cell as u32, height as u32, cell as usize, RGBX).unwrap();
            letter.text(letter.bounds(), &font, (0, 0), "A", WHITE, scale, plain);
            for (y, x) in (0..height).flat_map(|y| (0..width).map(move |x| (y, x))) {
                let pixel = memory[(y * width + x) as usize];
                if x < 2 * cell {
                    let is_lit = grown[(y / scale) as usize] & (0x8000_0000 >> (x / scale)) != 0;
                    assert_eq!(
                        pixel,
                        if is_lit { RGBX.pack(WHITE) } else { 0 },
                        "({x}, {y}): the drawing grown to the font's {} rows, {scale} a pixel, over both its cells",
                        font.height
                    );
                } else {
                    assert_eq!(pixel, alone[(y * cell + x - 2 * cell) as usize], "({x}, {y}): the letter behind it");
                }
            }
        }
    }

    #[test]
    fn emoji_in_own_colours() {
        let Some((Glyph::Emoji(face), _, _)) = glyph::glyphs("\u{1F600}".chars()).next() else {
            panic!("a face is an emoji")
        };
        for (font, scale) in [(graticule_12x24(), 1), (graticule_16x32(), 1), (graticule_16x32(), 2)] {
            let (side, cell) = (font.height as usize, font.width as i32 * scale);
            let (width, height) = (3 * cell as usize, side * scale as usize);
            let mut memory = vec![0u32; width * height];
            let mut surface = Surface::new(&mut memory, width as u32, height as u32, width, RGBX).unwrap();
            let (whole, plain) = (surface.bounds(), Lettering::default());
            assert_eq!(surface.text(whole, &font, (0, 0), "\u{1F600}\u{FE0F}A", WHITE, scale, plain), 3 * cell);
            for (y, x) in (0..height).flat_map(|y| (0..2 * cell as usize).map(move |x| (y, x))) {
                let colour = face.pixel(side, x / scale as usize, y / scale as usize);
                assert_eq!(
                    memory[y * width + x],
                    colour.map_or(0, |colour| RGBX.pack(colour)),
                    "({x}, {y}) of the picture {side} a side, {scale} a pixel: its own colour whatever the writing's"
                );
            }
        }
        let font = graticule_12x24();
        let mut memory = vec![0u32; 24 * 24];
        let mut part = Surface::new(&mut memory, 24, 24, 24, RGBX).unwrap();
        part.text(Rect::new(5, 7, 9, 11), &font, (0, 0), "\u{1F600}", WHITE, 1, Lettering::default());
        let is_within = |at: usize| Rect::new(5, 7, 9, 11).contains((at % 24) as i32, (at / 24) as i32);
        assert!(
            (0..24 * 24).all(|at| is_within(at) || memory[at] == 0) && memory.iter().any(|pixel| *pixel != 0),
            "and no further than where it may be drawn"
        );
    }

    #[test]
    fn cut_text_as_whole() {
        let text = "a\u{1F600}b\u{4E2D}c\u{1F600}\u{5D0}";
        for (font, scale) in
            [(graticule_12x24(), 1), (graticule_16x32(), 1), (graticule_12x24(), 2), (graticule_12x24(), 4)]
        {
            let cell = font.width as i32 * scale;
            let (width, height) = (24 * cell, font.height as i32 * scale);
            let within = Rect::new(3 * cell, 0, 2 * cell + 5, height);
            for x in (-12 * cell..width).step_by(7) {
                let draw = |area: Option<Rect>| {
                    let mut memory = vec![0u32; (width * height) as usize];
                    let mut surface =
                        Surface::new(&mut memory, width as u32, height as u32, width as usize, RGBX).unwrap();
                    let area = area.unwrap_or(surface.bounds());
                    surface.text(area, &font, (x, 0), text, WHITE, scale, Lettering::default());
                    memory
                };
                let (whole, cut) = (draw(None), draw(Some(within)));
                let is_within = |at: usize| within.contains(at as i32 % width, at as i32 / width);
                assert!(
                    (0..whole.len()).all(|at| cut[at] == if is_within(at) { whole[at] } else { 0 }),
                    "letters, emoji and drawings at {x}, {scale} a pixel: within the area as drawn whole, nothing outside"
                );
            }
        }
    }

    #[test]
    fn scaled_text_from_its_size() {
        let (font, plain) = (graticule_12x24(), Lettering::default());
        let drawn = |scale: i32| {
            let side = (24 * scale) as usize;
            let mut memory = vec![0u32; side * side];
            let mut surface = Surface::new(&mut memory, side as u32, side as u32, side, RGBX).unwrap();
            assert_eq!(surface.text(surface.bounds(), &font, (0, 0), "5%", WHITE, scale, plain), 24 * scale);
            memory
        };
        let (once, twice, four) = (drawn(1), drawn(2), drawn(4));
        let (grown, zoom) = font.strike(2, plain);
        assert_eq!(zoom, 1);
        for (at, character) in "5%".chars().enumerate() {
            for (cell, share) in grown.drawing(font.place(character)).iter().enumerate() {
                let (x, y) = (at * 24 + cell % 24, cell / 24);
                assert_eq!(
                    twice[y * 48 + x],
                    mixed(0, RGBX.pack(WHITE), *share),
                    "({x}, {y}): at twice the size the letter is its outline filled at that size"
                );
            }
        }
        assert!(
            (0..48 * 48).any(|at| twice[at] != once[(at / 48 / 2) * 24 + at % 48 / 2]),
            "which is no letter of the first size in squares"
        );
        for y in 0..96 {
            for x in 0..96 {
                assert_eq!(four[y * 96 + x], once[(y / 4) * 24 + x / 4], "({x}, {y}): a size without a strike is");
            }
        }
        for within in
            [Rect::new(5, 7, 20, 31), Rect::new(37, -4, 9, 90), Rect::new(0, 50, 96, 22), Rect::new(100, 9, 5, 5)]
        {
            let mut cut = vec![0u32; 96 * 96];
            let mut part = Surface::new(&mut cut, 96, 96, 96, RGBX).unwrap();
            assert_eq!(part.text(within, &font, (0, 0), "5%", WHITE, 4, plain), 96);
            let expected = |at: usize| if within.contains((at % 96) as i32, (at / 96) as i32) { four[at] } else { 0 };
            assert!(
                (0..96 * 96).all(|at| cut[at] == expected(at)),
                "within {within:?} as much as lies there, and nothing else"
            );
        }
        let mut memory = four;
        let mut over = Surface::new(&mut memory, 96, 96, 96, RGBX).unwrap();
        assert_eq!(
            over.text(over.bounds(), &font, (-50, 80), "5", WHITE, 4, plain),
            -2,
            "and writing that hangs over the edges is cut there"
        );
        assert_eq!(over.text(over.bounds(), &font, (0, 0), "5", WHITE, 0, plain), 12, "no scale is the first");
    }
}
