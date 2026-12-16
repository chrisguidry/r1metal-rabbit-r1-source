use super::kit::Kit;
use crate::base::pixel::Color;
use crate::gfx::Rect;
use crate::gfx::pen::Pen;

const STROKES: usize = 7;
// The strokes each digit lights, a bit each: top, upper right, lower right, foot, lower left, upper left, middle.
const DIGITS: [u8; 10] = [
    0b011_1111, 0b000_0110, 0b101_1011, 0b100_1111, 0b110_0110, 0b110_1101, 0b111_1101, 0b000_0111, 0b111_1111,
    0b110_1111,
];
const COLON: char = ':';
pub(super) const POINT: char = '.';
// What a stroke keeps clear of the corner it ends at.
const SLIT: f32 = 1.0;

fn stroke(at: usize, (width, height, thick): (f32, f32, f32)) -> [(f32, f32); 6] {
    let half = thick / 2.0;
    let (top, middle, foot) = (half, height / 2.0, height - half);
    let across = |y: f32| {
        [
            (half + SLIT, y),
            (thick + SLIT, y - half),
            (width - thick - SLIT, y - half),
            (width - half - SLIT, y),
            (width - thick - SLIT, y + half),
            (thick + SLIT, y + half),
        ]
    };
    let down = |x: f32, from: f32, to: f32| {
        [
            (x, from + SLIT),
            (x + half, from + half + SLIT),
            (x + half, to - half - SLIT),
            (x, to - SLIT),
            (x - half, to - half - SLIT),
            (x - half, from + half + SLIT),
        ]
    };
    match at {
        0 => across(top),
        1 => down(width - half, top, middle),
        2 => down(width - half, middle, foot),
        3 => across(foot),
        4 => down(half, middle, foot),
        5 => down(half, top, middle),
        _ => across(middle),
    }
}

// Where the squares of a colon or a point stand under a figure's top, none for a digit.
fn squares(letter: char, height: i32, thick: i32) -> [Option<i32>; 2] {
    match letter {
        COLON => [Some(height / 4 - thick / 2), Some(3 * height / 4 - thick / 2)],
        POINT => [Some(height - thick), None],
        _ => [None, None],
    }
}

// Draws a figure on the display: its digits, and small at their foot what stands beside them, its sign and its unit.
pub(super) fn draw_figure(pen: &mut Pen<'_, '_>, kit: &Kit<'_>, digits: &str, beside: [&str; 2]) {
    let (ruler, roles) = (kit.ruler, kit.roles);
    let (left, top) = (ruler.display_inset(), ruler.figure_top());
    let mut x = draw_digits(pen, kit, (left, top), digits, roles.text) + ruler.gap;
    let foot = top + ruler.figure_height() - ruler.small();
    for part in beside {
        x = pen.text(None, &ruler.body, (x, foot), part, roles.text_dim, 1);
    }
}

// Draws digits of seven strokes, a colon as two squares, a point as one, and any other character as a digit unlit; returns their right edge.
fn draw_digits(pen: &mut Pen<'_, '_>, kit: &Kit<'_>, (left, top): (i32, i32), text: &str, colour: Color) -> i32 {
    let (ruler, roles) = (kit.ruler, kit.roles);
    let (height, thick, gap, width) =
        (ruler.figure_height(), ruler.tick_width(), ruler.digit_gap(), ruler.digit_width());
    let size = (width as f32, height as f32, thick as f32);
    let is_square = |letter: char| squares(letter, height, thick)[0].is_some();
    let step = |letter: char| if is_square(letter) { thick + gap } else { width + gap };
    for is_lit in [false, true] {
        let ink = if is_lit { colour } else { roles.surface() };
        pen.cover(ink, roles.background, |mask| {
            let mut x = left;
            for letter in text.chars() {
                let lit = letter.to_digit(10).map_or(0, |digit| DIGITS[digit as usize]);
                for at in (0..STROKES).filter(|at| !is_square(letter) && (lit >> at & 1 == 1) == is_lit) {
                    let corners = stroke(at, size).map(|(across, down)| (x as f32 + across, top as f32 + down));
                    mask.outline(corners.into_iter());
                }
                x += step(letter);
            }
        });
    }
    let mut x = left;
    for letter in text.chars() {
        for down in squares(letter, height, thick).into_iter().flatten() {
            pen.fill(Rect::new(x, top + down, thick, thick), colour);
        }
        x += step(letter);
    }
    (x - gap).max(left)
}
