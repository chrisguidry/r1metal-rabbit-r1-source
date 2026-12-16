//! Raw frames read out of their packed lines, and the parts of a frame a picture is made of.

use crate::base::simd::{self, PACKED_BYTES, PACKED_CODES};
use crate::hw::camera::frame::Frame;

// The byte of a line where the group of packed codes that holds pixel `x` begins.
const fn group_byte(x: usize) -> usize {
    x / PACKED_CODES * PACKED_BYTES
}

#[derive(Clone, Copy)]
pub(super) struct Raw<'a> {
    bytes: &'a [u8],
    frame: Frame,
}

impl<'a> Raw<'a> {
    pub(super) fn new(bytes: &'a [u8], frame: Frame) -> Option<Raw<'a>> {
        let is_even = frame.width().is_multiple_of(2) && frame.lines.is_multiple_of(2);
        (is_even && bytes.len() >= frame.bytes()).then_some(Raw { bytes, frame })
    }

    #[cfg(test)]
    const fn width(&self) -> usize {
        self.frame.width() as usize
    }

    #[cfg(test)]
    const fn lines(&self) -> usize {
        self.frame.lines as usize
    }

    #[cfg(test)]
    pub(super) fn at(&self, x: usize, y: usize) -> u32 {
        let mut pair = [0u16; 2];
        self.line(y, x & !1, &mut pair);
        u32::from(pair[x % 2])
    }

    // Reads as many pixels of line `y` as `codes` holds, from the even place `left` on.
    pub(super) fn line(&self, y: usize, left: usize, codes: &mut [u16]) {
        let stride = self.frame.line_bytes() as usize;
        let line = &self.bytes[y * stride..(y + 1) * stride];
        let (byte, skip) = (group_byte(left), left % PACKED_CODES);
        if skip == 0 {
            return simd::unpack(&line[byte..], codes);
        }
        // A place inside a group: the group's codes from the place on, then whole groups.
        let mut group = [0u16; PACKED_CODES];
        simd::unpack(&line[byte..], &mut group);
        let head = codes.len().min(PACKED_CODES - skip);
        codes[..head].copy_from_slice(&group[skip..skip + head]);
        if head < codes.len() {
            simd::unpack(&line[byte + PACKED_BYTES..], &mut codes[head..]);
        }
    }
}

/// A square part of a frame, in pixels, with its corner on a colour quad.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Square {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) side: u32,
}

impl Square {
    /// The largest square in the middle of a frame.
    pub const fn middle_of(frame: Frame) -> Square {
        let side = if frame.width() < frame.lines { frame.width() } else { frame.lines } & !1;
        Square { left: ((frame.width() - side) / 2) & !1, top: ((frame.lines - side) / 2) & !1, side }
    }

    // The square as a window of the frame.
    pub(crate) const fn window(self) -> Window {
        Window { left: self.left, top: self.top, width: self.side, lines: self.side }
    }
}

/// A part of a frame of any shape, in pixels, with its corner on a colour quad.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Window {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) width: u32,
    pub(super) lines: u32,
}

impl Window {
    // All of a frame.
    pub(crate) const fn whole(frame: Frame) -> Window {
        Window { left: 0, top: 0, width: frame.width(), lines: frame.lines }
    }

    pub(super) fn on_quads_in(&self, frame: Frame) -> bool {
        let is_inside = self.left + self.width <= frame.width() && self.top + self.lines <= frame.lines;
        let is_even = [self.left, self.top, self.width, self.lines, frame.width(), frame.lines]
            .iter()
            .all(|length| length.is_multiple_of(2));
        is_inside && is_even && self.width != 0 && self.lines != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::camera::frame::fake::packed;

    #[test]
    fn packed_pixels() {
        let frame = Frame::whole(8, 4);
        let bytes = packed(frame, |x, y| 100 * y + x + 500);
        let raw = Raw::new(&bytes, frame).unwrap();
        assert_eq!((raw.width(), raw.lines()), (8, 4));
        for y in 0..4 {
            for x in 0..8 {
                assert_eq!(raw.at(x, y), (100 * y + x + 500) as u32, "column {x} of line {y}");
            }
        }
        assert_eq!(&bytes[..5], [0xF4, 0xD5, 0x67, 0xDF, 0x7D], "four pixels in five bytes, lowest bits first");
        assert!(Raw::new(&bytes[..bytes.len() - 1], frame).is_none());
        assert!(Raw::new(&bytes, Frame::whole(8, 3)).is_none());
    }

    #[test]
    fn line_end_pixels() {
        let frame = Frame::whole(1632, 2);
        let bytes = packed(frame, |x, y| if y == 0 { x % 1024 } else { 1023 });
        let raw = Raw::new(&bytes, frame).unwrap();
        assert_eq!((raw.at(1630, 0), raw.at(1631, 0)), (1630 % 1024, 1631 % 1024));
        assert_eq!(raw.at(1631, 1), 1023);
    }

    #[test]
    fn middle_square() {
        assert_eq!(Square::middle_of(Frame::whole(1632, 1224)), Square { left: 204, top: 0, side: 1224 });
        assert_eq!(Square::middle_of(Frame::whole(3264, 2448)), Square { left: 408, top: 0, side: 2448 });
        assert_eq!(Square::middle_of(Frame::whole(1280, 720)), Square { left: 280, top: 0, side: 720 });
        assert_eq!(Square::middle_of(Frame::whole(10, 16)), Square { left: 0, top: 2, side: 10 });
    }
}
