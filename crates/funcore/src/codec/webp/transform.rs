use super::huffman::Bits;
use super::{Flaw, read_pixels, tiles};
use alloc::vec::Vec;

const OPAQUE_BLACK: u32 = 0xFF00_0000;
// The channels of a pixel, every other one, so that a sum of two stays in its own room.
const ODD: u32 = 0xFF00_FF00;
const EVEN: u32 = 0x00FF_00FF;

// What an encoder did to the pixels before it coded them, each once at the most.
pub(super) enum Transform {
    // Each pixel less what its neighbours lead to expect, in one of 14 ways for each tile.
    Predicted { ways: Vec<u32>, bits: u32 },
    // Red and blue less a share of green, and blue less one of red, by three factors for each tile.
    Crossed { factors: Vec<u32>, bits: u32 },
    // Red and blue less green.
    LessGreen,
    // Each pixel the place of its colour among a few, several of them packed into one where the colours are 16 or less.
    Indexed { colours: Vec<u32>, bits: u32, width: usize },
}

fn add(a: u32, b: u32) -> u32 {
    let sum = |mask: u32| (a & mask).wrapping_add(b & mask) & mask;
    // The highest channel's carry leaves the word.
    sum(ODD) | sum(EVEN)
}

fn average(a: u32, b: u32) -> u32 {
    ((a ^ b) & 0xFEFE_FEFE) / 2 + (a & b)
}

fn each_channel(channel: impl Fn(usize) -> i32) -> u32 {
    u32::from_be_bytes(core::array::from_fn(|at| channel(at).clamp(0, 255) as u8))
}

fn channels(pixel: u32) -> [i32; 4] {
    pixel.to_be_bytes().map(i32::from)
}

// The one of the pixel to the left and the one above that is nearer to left and above less the corner between them.
fn select(left: u32, above: u32, corner: u32) -> u32 {
    let ([l, a, c], mut lean) = ([left, above, corner].map(channels), 0);
    for at in 0..4 {
        lean += (a[at] - c[at]).abs() - (l[at] - c[at]).abs();
    }
    // The guess is as far from left as above is from the corner, and as far from above as left is.
    if lean < 0 { left } else { above }
}

fn predict(way: u32, left: u32, above: &[u32]) -> u32 {
    let [corner, up, after] = [above[0], above[1], above[2]];
    match way {
        1 => left,
        2 => up,
        3 => after,
        4 => corner,
        5 => average(average(left, after), up),
        6 => average(left, corner),
        7 => average(left, up),
        8 => average(corner, up),
        9 => average(up, after),
        10 => average(average(left, corner), average(up, after)),
        11 => select(left, up, corner),
        12 => {
            let [l, u, c] = [left, up, corner].map(channels);
            each_channel(|at| l[at] + u[at] - c[at])
        }
        13 => {
            let [m, c] = [average(left, up), corner].map(channels);
            each_channel(|at| m[at] + (m[at] - c[at]) / 2)
        }
        _ => OPAQUE_BLACK,
    }
}

// A signed factor's share of a channel, in thirty-seconds.
const fn share(factor: u32, channel: u32) -> u32 {
    ((factor as u8 as i8 as i32 * channel as u8 as i8 as i32) >> 5) as u32
}

impl Transform {
    pub(super) fn read(bits: &mut Bits<'_>, (width, height): (usize, usize)) -> Result<Transform, Flaw> {
        let kind = bits.read(2)?;
        match kind {
            0 | 1 => {
                let tile = bits.read(3)? + 2;
                let pixels = read_pixels(bits, (tiles(width, tile), tiles(height, tile)), false)?;
                Ok(match kind {
                    0 => Transform::Predicted { ways: pixels, bits: tile },
                    _ => Transform::Crossed { factors: pixels, bits: tile },
                })
            }
            2 => Ok(Transform::LessGreen),
            _ => {
                let count = bits.read(8)? as usize + 1;
                let mut colours = read_pixels(bits, (count, 1), false)?;
                // Each colour is told by what it is more than the one before it.
                (1..count).for_each(|at| colours[at] = add(colours[at], colours[at - 1]));
                let bits = match count {
                    ..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                Ok(Transform::Indexed { colours, bits, width })
            }
        }
    }

    // The width of what is coded behind this transform, where the picture before it is so wide.
    pub(super) const fn coded_width(&self, width: usize) -> usize {
        match self {
            Transform::Indexed { bits, .. } => tiles(width, *bits),
            _ => width,
        }
    }

    // Makes the pixels again what they were before the transform.
    pub(super) fn undo(&self, pixels: &mut Vec<u32>, height: usize) {
        let width = pixels.len() / height;
        match self {
            Transform::Predicted { ways, bits } => {
                for at in 0..pixels.len() {
                    let (x, y) = (at % width, at / width);
                    let expected = match (x, y) {
                        (0, 0) => OPAQUE_BLACK,
                        (_, 0) => pixels[at - 1],
                        (0, _) => pixels[at - width],
                        _ => {
                            let way = ways[(y >> bits) * tiles(width, *bits) + (x >> bits)] >> 8 & 0xF;
                            // Behind the last pixel of the row above comes the first of this one.
                            predict(way, pixels[at - 1], &pixels[at - width - 1..at])
                        }
                    };
                    pixels[at] = add(pixels[at], expected);
                }
            }
            Transform::Crossed { factors, bits } => {
                for (at, pixel) in pixels.iter_mut().enumerate() {
                    let factor = factors[((at / width) >> bits) * tiles(width, *bits) + ((at % width) >> bits)];
                    let green = *pixel >> 8;
                    let red = (*pixel >> 16).wrapping_add(share(factor, green)) & 0xFF;
                    let blue = pixel.wrapping_add(share(factor >> 8, green)).wrapping_add(share(factor >> 16, red));
                    *pixel = *pixel & ODD | red << 16 | blue & 0xFF;
                }
            }
            Transform::LessGreen => {
                for pixel in pixels {
                    let green = *pixel >> 8 & 0xFF;
                    *pixel = add(*pixel, green << 16 | green);
                }
            }
            Transform::Indexed { colours, bits, width: whole } => {
                let depth = u8::BITS >> bits;
                let colour = |at: usize| {
                    let (x, y) = (at % whole, at / whole);
                    let packed = pixels[y * width + (x >> bits)] >> 8 & 0xFF;
                    let place = packed >> ((x & ((1 << bits) - 1)) as u32 * depth) & ((1 << depth) - 1);
                    // A place behind the last colour is clear.
                    colours.get(place as usize).copied().unwrap_or_default()
                };
                *pixels = (0..whole * height).map(colour).collect();
            }
        }
    }
}
