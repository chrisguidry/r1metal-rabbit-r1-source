//! WebP files with a lossless picture: their chunks, and the picture as VP8L codes it.

mod huffman;
mod transform;

use super::Flaw;
use crate::base::bytes::le32;
use alloc::vec;
use alloc::vec::Vec;
use huffman::{Bits, Group};
use transform::Transform;

const RIFF: &[u8] = b"RIFF";
const FORM: &[u8] = b"WEBP";
const LOSSLESS: &[u8] = b"VP8L";
const HEAD: usize = 8;
const SIGNATURE: u32 = 0x2F;
const LOSSY: &str = "lossy WebP";
// The symbols of a literal, those of a copy's length and those of its distance.
const LITERALS: usize = 256;
const LENGTHS: usize = 24;
const DISTANCES: usize = 40;
const MAX_CACHE_BITS: u32 = 11;
const CACHE_FACTOR: u32 = 0x1E35_A7BD;
// The most groups of codes read: encoders make some 2600 at the most.
const MAX_GROUPS: usize = 4096;
// The distances that are told by where in the rows above a copy begins, each by its rows up over 8 less its columns to the left.
const NEAR: [u8; 120] = [
    0x18, 0x07, 0x17, 0x19, 0x28, 0x06, 0x27, 0x29, 0x16, 0x1A, 0x26, 0x2A, 0x38, 0x05, 0x37, 0x39, 0x15, 0x1B, 0x36,
    0x3A, 0x25, 0x2B, 0x48, 0x04, 0x47, 0x49, 0x14, 0x1C, 0x35, 0x3B, 0x46, 0x4A, 0x24, 0x2C, 0x58, 0x45, 0x4B, 0x34,
    0x3C, 0x03, 0x57, 0x59, 0x13, 0x1D, 0x56, 0x5A, 0x23, 0x2D, 0x44, 0x4C, 0x55, 0x5B, 0x33, 0x3D, 0x68, 0x02, 0x67,
    0x69, 0x12, 0x1E, 0x66, 0x6A, 0x22, 0x2E, 0x54, 0x5C, 0x43, 0x4D, 0x65, 0x6B, 0x32, 0x3E, 0x78, 0x01, 0x77, 0x79,
    0x53, 0x5D, 0x11, 0x1F, 0x64, 0x6C, 0x42, 0x4E, 0x76, 0x7A, 0x21, 0x2F, 0x75, 0x7B, 0x31, 0x3F, 0x63, 0x6D, 0x52,
    0x5E, 0x00, 0x74, 0x7C, 0x41, 0x4F, 0x10, 0x20, 0x62, 0x6E, 0x30, 0x73, 0x7D, 0x51, 0x5F, 0x40, 0x72, 0x7E, 0x61,
    0x6F, 0x50, 0x71, 0x7F, 0x60, 0x70,
];

/// A decoded picture, each pixel `0xAARRGGBB`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Image {
    pub pixels: Vec<u32>,
    pub width: usize,
}

/// True for a file that says that it is a WebP.
pub(crate) fn is_webp(file: &[u8]) -> bool {
    file.starts_with(RIFF) && file.get(HEAD..HEAD + FORM.len()) == Some(FORM)
}

/// Decodes a lossless WebP whose sides are no longer than `largest_side`; a lossy one and an animation are not read.
pub(crate) fn decode(file: &[u8], largest_side: usize) -> Result<Image, Flaw> {
    if !is_webp(file) {
        return Err(Flaw::Invalid("WebP signature"));
    }
    let mut rest = &file[HEAD + FORM.len()..];
    loop {
        let length = le32(rest, 4).ok_or(Flaw::Missing("VP8L"))? as usize;
        let (kind, body) = (&rest[..4], &rest[HEAD..]);
        match kind {
            LOSSLESS => return decode_picture(body.get(..length).ok_or(Flaw::Short)?, largest_side),
            b"VP8 " | b"ALPH" => return Err(Flaw::Unsupported(LOSSY)),
            b"ANIM" | b"ANMF" => return Err(Flaw::Unsupported("animated WebP")),
            _ => {}
        }
        // A chunk of an odd length has a byte behind it.
        rest = length.checked_next_multiple_of(2).and_then(|length| body.get(length..)).ok_or(Flaw::Short)?;
    }
}

fn decode_picture(body: &[u8], largest_side: usize) -> Result<Image, Flaw> {
    let mut bits = Bits::new(body);
    if bits.read(8)? != SIGNATURE {
        return Err(Flaw::Invalid("VP8L signature"));
    }
    let (width, height) = (bits.read(14)? as usize + 1, bits.read(14)? as usize + 1);
    // Whether any pixel is clear is only a hint.
    bits.read(1)?;
    if bits.read(3)? != 0 {
        return Err(Flaw::Unsupported("VP8L version"));
    }
    if width > largest_side || height > largest_side {
        return Err(Flaw::Unsupported("picture size"));
    }
    let mut transforms: Vec<Transform> = Vec::new();
    // What is coded is narrower than the picture where several of its pixels are packed into one.
    let mut coded_width = width;
    while bits.read(1)? == 1 {
        let transform = Transform::read(&mut bits, (coded_width, height))?;
        if transforms.iter().any(|earlier| core::mem::discriminant(earlier) == core::mem::discriminant(&transform)) {
            return Err(Flaw::Invalid("repeated transform"));
        }
        coded_width = transform.coded_width(coded_width);
        transforms.push(transform);
    }
    let mut pixels = read_pixels(&mut bits, (coded_width, height), true)?;
    for transform in transforms.iter().rev() {
        transform.undo(&mut pixels, height);
    }
    Ok(Image { pixels, width })
}

// The number of tiles of `1 << bits` pixels a length takes.
const fn tiles(length: usize, bits: u32) -> usize {
    length.div_ceil(1 << bits)
}

// The colours seen last, each at a place its bits tell.
struct Cache {
    colours: Vec<u32>,
    bits: u32,
}

impl Cache {
    fn note(&mut self, pixel: u32) {
        if self.bits > 0 {
            self.colours[(CACHE_FACTOR.wrapping_mul(pixel) >> (u32::BITS - self.bits)) as usize] = pixel;
        }
    }
}

// Where the groups of codes apply, a pixel's green and red naming the group of a tile.
struct Tiles {
    groups: Vec<u32>,
    bits: u32,
    across: usize,
}

impl Tiles {
    fn group_at(&self, x: usize, y: usize) -> usize {
        (self.groups[(y >> self.bits) * self.across + (x >> self.bits)] >> 8 & 0xFFFF) as usize
    }
}

// Reads a picture's pixels, and first the codes they are written in; only the picture itself may have more than one group of them, one of its transforms' never.
fn read_pixels(bits: &mut Bits<'_>, (width, height): (usize, usize), is_picture: bool) -> Result<Vec<u32>, Flaw> {
    let cache_bits = if bits.read(1)? == 1 { bits.read(4)? } else { 0 };
    if cache_bits > MAX_CACHE_BITS {
        return Err(Flaw::Invalid("colour cache"));
    }
    let mut cache = Cache { colours: vec![0; if cache_bits > 0 { 1 << cache_bits } else { 0 }], bits: cache_bits };
    let tiled = if is_picture && bits.read(1)? == 1 {
        let tile = bits.read(3)? + 2;
        let across = tiles(width, tile);
        Some(Tiles { groups: read_pixels(bits, (across, tiles(height, tile)), false)?, bits: tile, across })
    } else {
        None
    };
    let last = tiled.iter().flat_map(|tiled| &tiled.groups).map(|group| (group >> 8 & 0xFFFF) as usize).max();
    let count = last.unwrap_or_default() + 1;
    if count > MAX_GROUPS {
        return Err(Flaw::Unsupported("VP8L code groups"));
    }
    let groups = (0..count).map(|_| Group::read(bits, cache.colours.len())).collect::<Result<Vec<Group>, Flaw>>()?;
    let count = width * height;
    let mut pixels: Vec<u32> = Vec::with_capacity(count);
    while pixels.len() < count {
        let (x, y) = (pixels.len() % width, pixels.len() / width);
        let group = &groups[tiled.as_ref().map_or(0, |tiled| tiled.group_at(x, y))];
        let symbol = group.green.read(bits)?;
        if symbol < LITERALS {
            let (red, blue, alpha) = (group.red.read(bits)?, group.blue.read(bits)?, group.alpha.read(bits)?);
            let pixel = u32::from_be_bytes([alpha, red, symbol, blue].map(|channel| channel as u8));
            cache.note(pixel);
            pixels.push(pixel);
        } else if symbol < LITERALS + LENGTHS {
            let length = read_run(bits, symbol - LITERALS)?;
            let code = group.distance.read(bits)?;
            let distance = to_distance(read_run(bits, code)?, width);
            let from = pixels.len().checked_sub(distance).ok_or(Flaw::Invalid("VP8L copy"))?;
            if length > count - pixels.len() {
                return Err(Flaw::Invalid("VP8L copy"));
            }
            // A copy may run into what it writes itself.
            for at in from..from + length {
                let pixel = pixels[at];
                cache.note(pixel);
                pixels.push(pixel);
            }
        } else {
            let pixel = *cache.colours.get(symbol - LITERALS - LENGTHS).ok_or(Flaw::Invalid("VP8L colour"))?;
            cache.note(pixel);
            pixels.push(pixel);
        }
    }
    Ok(pixels)
}

// A length or a distance, by its symbol and the bits behind it.
fn read_run(bits: &mut Bits<'_>, symbol: usize) -> Result<usize, Flaw> {
    if symbol < 4 {
        return Ok(symbol + 1);
    }
    let extra = (symbol as u32 - 2) >> 1;
    Ok(((2 + (symbol & 1)) << extra) + bits.read(extra)? as usize + 1)
}

fn to_distance(code: usize, width: usize) -> usize {
    match NEAR.get(code - 1) {
        Some(near) => (usize::from(near >> 4) * width + 8).saturating_sub(usize::from(near & 0xF)).max(1),
        None => code - NEAR.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::checksum::crc32;

    macro_rules! asset {
        ($name:literal) => {
            include_bytes!(concat!("../../../assets/webp/", $name))
        };
    }

    type Drawing = (&'static str, &'static [u8], (usize, usize), u32);

    // Drawings of a few shapes and shades, each with the sides it has and the checksum of its pixels, a byte for each of red, green, blue and alpha.
    const DRAWINGS: [Drawing; 6] = [
        ("clear", asset!("cup.webp"), (48, 48), 0x6D20_90B0),
        ("of two colours", asset!("two.webp"), (41, 23), 0x8E4B_EFB6),
        ("of shades", asset!("shades.webp"), (64, 64), 0x3CE9_85C0),
        ("of noise", asset!("plasma.webp"), (60, 44), 0xB3B4_9E35),
        ("with a soft edge", asset!("soft.webp"), (72, 72), 0xEEE5_D96E),
        ("of shapes again and again", asset!("shapes.webp"), (96, 40), 0x5E0B_8A8A),
    ];
    const SIDE: usize = 1024;

    #[test]
    fn drawings_come_out_as_they_were() {
        for (name, file, (width, height), checksum) in DRAWINGS {
            let image = decode(file, SIDE).unwrap_or_else(|flaw| panic!("{name}: {flaw}"));
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|pixel| pixel.rotate_left(8).to_be_bytes()).collect();
            assert_eq!((image.width, image.pixels.len(), crc32(&bytes)), (width, width * height, checksum), "{name}");
        }
    }

    #[test]
    fn what_is_not_read_says_why() {
        let clear = DRAWINGS[0].1;
        for (file, largest_side, flaw) in [
            (&asset!("lossy.webp")[..], SIDE, Flaw::Unsupported(LOSSY)),
            (clear, 47, Flaw::Unsupported("picture size")),
            (&clear[..12], SIDE, Flaw::Missing("VP8L")),
            (&clear[..clear.len() - 8], SIDE, Flaw::Short),
            (b"\x89PNG\r\n\x1A\n", SIDE, Flaw::Invalid("WebP signature")),
            (b"", SIDE, Flaw::Invalid("WebP signature")),
        ] {
            assert_eq!(decode(file, largest_side), Err(flaw));
        }
    }

    #[test]
    fn damaged_files_end_in_a_flaw_or_a_picture_of_their_size() {
        for (name, file, ..) in DRAWINGS {
            let body = file.len().min(400);
            for bit in 0..body * 8 {
                let mut damaged = file.to_vec();
                damaged[bit / 8] ^= 1 << (bit % 8);
                let is_whole = |image: &Image| image.pixels.len().is_multiple_of(image.width);
                assert!(decode(&damaged, 128).as_ref().map_or(true, is_whole), "{name}, bit {bit}");
            }
            // The last byte may be one behind a chunk of an odd length.
            for length in 0..body.min(file.len() - 1) {
                assert!(decode(&file[..length], SIDE).is_err(), "{name}, cut to {length}");
            }
        }
    }
}
