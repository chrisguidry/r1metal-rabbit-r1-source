//! The MT6765's JPEG encoder: the quality it codes at, the room its jobs are given, how long one may take and what its report may tell.

use alloc::format;
use alloc::string::String;

/// The quality a photo is coded at, of 100, which the encoder is handed as a code of its own.
pub const QUALITY: u32 = 95;
const FILE_BYTES_PER_PIXEL: usize = 2;
/// Milliseconds before a job counts as stuck; the encoder codes 232 megapixels a second.
pub const JOB_TIMEOUT_MS: u32 = 1000;

/// Bytes of a 4:2:0 picture as the encoder takes it: luma, then chroma of half as many.
pub const fn picture_bytes(pixels: usize) -> usize {
    pixels + pixels / 2
}

/// Bytes of room for the file of a picture.
pub const fn file_bytes(pixels: usize) -> usize {
    FILE_BYTES_PER_PIXEL * pixels
}

/// The error text of bytes without an end of image.
pub fn to_unended_text(bytes: usize) -> String {
    format!("the encoder's {bytes} bytes do not end a picture")
}

/// The bytes the encoder tells it wrote, where the room it was given holds them; else the error text.
pub fn check_size(bytes: usize, room: usize) -> Result<usize, String> {
    if bytes <= room { Ok(bytes) } else { Err(format!("the encoder tells of {bytes} bytes in a room of {room}")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_values() {
        assert_eq!([picture_bytes(2048 * 2048), picture_bytes(16 * 16)], [6_291_456, 384]);
        assert_eq!(to_unended_text(7), "the encoder's 7 bytes do not end a picture");
        assert_eq!(
            [check_size(8, 8), check_size(9, 8)],
            [Ok(8), Err("the encoder tells of 9 bytes in a room of 8".into())],
            "a size past the room is no file's, whatever an earlier job left there"
        );
    }
}
