//! JPEG pictures: the units a 4:2:0 file is coded in and where it ends, baseline files decoded straight to the size a screen shows them at, and how a file's EXIF has a picture stand.

mod decode;
mod exif;

pub use decode::{Columns, Error, Jpeg, Plan};
pub(crate) use exif::{MIRRORED, UPRIGHT};
pub use exif::{oriented, shown_size};

const MARKER: u8 = 0xFF;
const END_OF_IMAGE: u8 = 0xD9;
const BLOCK: usize = 8;
/// The side of an MCU of a 4:2:0 picture in pixels.
pub const UNIT_PIXELS: u32 = 2 * BLOCK as u32;
const UNIT_BLOCKS: u32 = 6;

/// Blocks a 4:2:0 picture is coded in.
pub const fn blocks(width: u32, height: u32) -> u32 {
    width.div_ceil(UNIT_PIXELS) * height.div_ceil(UNIT_PIXELS) * UNIT_BLOCKS
}

/// MCUs between restart markers: one row, so a reader decodes the rows on all cores at once.
pub const fn restart_interval(width: u32) -> u32 {
    width.div_ceil(UNIT_PIXELS)
}

/// Bytes of the file in `bytes`, up to its last end of image.
pub fn file_end(bytes: &[u8]) -> Option<usize> {
    let end = [MARKER, END_OF_IMAGE];
    bytes.windows(end.len()).rposition(|pair| pair == end).map(|at| at + end.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const START_OF_IMAGE: u8 = 0xD8;

    #[test]
    fn units_and_file_end() {
        assert_eq!(UNIT_PIXELS, 16);
        assert_eq!(
            [blocks(1440, 1440), blocks(72, 52), blocks(16, 16)],
            [90 * 90 * 6, 5 * 4 * 6, 6],
            "units of 16 pixels, the last ones part outside the picture"
        );
        assert_eq!([restart_interval(1440), restart_interval(72)], [90, 5]);
        assert_eq!(file_end(&[MARKER, END_OF_IMAGE, 7, MARKER, END_OF_IMAGE, 0, 0]), Some(5), "the last end counts");
        assert_eq!([file_end(&[MARKER, START_OF_IMAGE, 1, 2]), file_end(&[])], [None, None]);
    }
}
