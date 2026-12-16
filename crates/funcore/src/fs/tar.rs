//! POSIX ustar tape archives: the header and padding of a file, and a header read.

use crate::base::bytes::until_zero;
use alloc::format;
use alloc::string::String;

/// The bytes of a block of a tape.
pub const BLOCK: usize = 512;
/// The two empty blocks that end a tape.
pub const END: [u8; 2 * BLOCK] = [0; 2 * BLOCK];
const NAME: (usize, usize) = (0, 100);
const MODE: (usize, usize) = (100, 8);
const OWNER: (usize, usize) = (108, 8);
const GROUP: (usize, usize) = (116, 8);
const SIZE: (usize, usize) = (124, 12);
const MODIFIED: (usize, usize) = (136, 12);
const SUM: (usize, usize) = (148, 8);
const KIND: usize = 156;
const MAGIC: usize = 257;
const FILE: u8 = b'0';
const USTAR: &[u8] = b"ustar\x0000";
const FILE_MODE: u64 = 0o644;

fn write_octal(field: &mut [u8], value: u64) -> bool {
    let digits = field.len() - 1;
    let text = format!("{value:0digits$o}");
    if text.len() != digits {
        return false;
    }
    field[..digits].copy_from_slice(text.as_bytes());
    field[digits] = 0;
    true
}

// The header block of a file; none if a field does not fit.
fn fill_header(name: &str, size: u64, modified: u64) -> Option<[u8; BLOCK]> {
    let mut block = [0u8; BLOCK];
    let field = |span: (usize, usize)| span.0..span.0 + span.1;
    if name.is_empty() || name.len() > NAME.1 {
        return None;
    }
    block[..name.len()].copy_from_slice(name.as_bytes());
    let has_room = write_octal(&mut block[field(MODE)], FILE_MODE)
        && write_octal(&mut block[field(OWNER)], 0)
        && write_octal(&mut block[field(GROUP)], 0)
        && write_octal(&mut block[field(SIZE)], size)
        && write_octal(&mut block[field(MODIFIED)], modified);
    if !has_room {
        return None;
    }
    block[KIND] = FILE;
    block[MAGIC..MAGIC + USTAR.len()].copy_from_slice(USTAR);
    // The sum counts its own field as blanks, and is written as six digits, a zero byte and a blank.
    block[field(SUM)].fill(b' ');
    let sum: u64 = block.iter().map(|byte| u64::from(*byte)).sum();
    write_octal(&mut block[SUM.0..SUM.0 + SUM.1 - 1], sum).then_some(block)
}

/// The header block of a file, `modified` in seconds since 1970, or why a tape cannot hold it.
pub fn header(name: &str, size: u64, modified: u64) -> Result<[u8; BLOCK], String> {
    fill_header(name, size, modified).ok_or_else(|| format!("{name}: a tape archive has no room for it"))
}

/// The zero bytes that fill the last block of a file of `size` bytes.
pub fn padding(size: u64) -> &'static [u8] {
    &END[..(BLOCK - (size % BLOCK as u64) as usize) % BLOCK]
}

fn parse_octal(field: &[u8]) -> Option<u64> {
    let digits = core::str::from_utf8(field).ok()?.trim_matches(|padding: char| padding == '\0' || padding == ' ');
    u64::from_str_radix(digits, 8).ok()
}

/// What a header block of a tape tells: a file's name, its bytes and `modified` in seconds since 1970, or the tape's end.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Head {
    File { name: String, size: u64, modified: u64 },
    End,
}

/// A header block read; none for a bad sum or a file of another kind.
pub fn parse_head(block: &[u8; BLOCK]) -> Option<Head> {
    if block.iter().all(|byte| *byte == 0) {
        return Some(Head::End);
    }
    let field = |span: (usize, usize)| &block[span.0..span.0 + span.1];
    let sum_field = SUM.0..SUM.0 + SUM.1;
    let sum: u64 = block
        .iter()
        .enumerate()
        .map(|(index, byte)| if sum_field.contains(&index) { u64::from(b' ') } else { u64::from(*byte) })
        .sum();
    if parse_octal(field(SUM))? != sum || block[KIND] != FILE {
        return None;
    }
    let name = String::from(core::str::from_utf8(until_zero(field(NAME))).ok()?);
    Some(Head::File { name, size: parse_octal(field(SIZE))?, modified: parse_octal(field(MODIFIED))? })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn header_fields() {
        let block = header("20261011/log", 550_616, 1_791_697_759).unwrap();
        assert_eq!(&block[..13], b"20261011/log\0");
        assert_eq!(&block[100..108], b"0000644\0");
        assert_eq!((&block[108..116], &block[116..124]), (&b"0000000\0"[..], &b"0000000\0"[..]));
        assert_eq!(&block[124..136], b"00002063330\0");
        assert_eq!(&block[136..148], b"15262621537\0");
        assert_eq!((block[156], &block[257..265]), (b'0', &b"ustar\x0000"[..]));
        let sum: u64 = block
            .iter()
            .enumerate()
            .map(|(index, byte)| if (148..156).contains(&index) { 32 } else { u64::from(*byte) })
            .sum();
        assert_eq!(&block[148..156], format!("{sum:06o}\0 ").as_bytes(), "the sum is taken with its own field blank");
        assert!(block[265..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn oversize_fields() {
        let longest = "n".repeat(100);
        assert!(header(&longest, 0, 0).is_ok_and(|block| block[..100] == *longest.as_bytes() && block[100] == b'0'));
        assert!(header(&"n".repeat(101), 0, 0).is_err() && header("", 0, 0).is_err());
        assert!(header("log", 0o77_777_777_777, 0).is_ok() && header("log", 0o100_000_000_000, 0).is_err());
        assert_eq!(header("20261011/log", 0, u64::MAX), Err("20261011/log: a tape archive has no room for it".into()));
        assert_eq!([0, 1, 511, 512, 513, 550_616].map(|size| padding(size).len()), [0, 511, 1, 0, 511, 296]);
        assert_eq!((END.len(), END.iter().all(|byte| *byte == 0)), (1024, true));
    }

    #[test]
    fn tape_round_trip() {
        let files = [("20261011/log", &b"a line\n"[..], 1_791_697_759), ("20261011/power", b"", 7)];
        let mut tape = Vec::new();
        for (name, content, modified) in files {
            tape.extend_from_slice(&header(name, content.len() as u64, modified).unwrap());
            tape.extend_from_slice(content);
            tape.extend_from_slice(padding(content.len() as u64));
        }
        tape.extend_from_slice(&END);
        let head_at = |at: usize| parse_head(tape[at..at + BLOCK].try_into().unwrap());
        let mut at = 0;
        for (name, content, modified) in files {
            assert_eq!(
                head_at(at),
                Some(Head::File { name: name.into(), size: content.len() as u64, modified }),
                "{name}: its head where the file before it ends, as a tape read block by block has it"
            );
            assert_eq!(&tape[at + BLOCK..at + BLOCK + content.len()], content, "{name}: its bytes behind its head");
            at += BLOCK + content.len() + padding(content.len() as u64).len();
        }
        assert_eq!((head_at(at), tape.len() - at), (Some(Head::End), END.len()), "then the tape's end");
        let mut corrupt = header("20261011/log", 7, 1_791_697_759).unwrap();
        corrupt[3] = b'x';
        assert_eq!(parse_head(&corrupt), None, "a head whose sum does not hold");
        let mut folder = header("20261011", 0, 0).unwrap();
        folder[156] = b'5';
        folder[148..156].fill(b' ');
        let sum: u64 = folder.iter().map(|byte| u64::from(*byte)).sum();
        folder[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        assert_eq!(parse_head(&folder), None, "a folder, whose sum holds, is no file");
    }
}
