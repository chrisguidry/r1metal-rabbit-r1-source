use super::{DISTANCES, Flaw, LENGTHS, LITERALS};
use alloc::vec;
use alloc::vec::Vec;

const MAX_LENGTH: usize = 15;
// The symbols a code's lengths are written in: the lengths themselves, then the last one again and two runs of none.
const LENGTH_SYMBOLS: usize = 19;
const REPEAT: usize = 16;
const SHORT_GAP: usize = 17;
// The order the lengths of those symbols come in.
const LENGTH_ORDER: [usize; LENGTH_SYMBOLS] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
// The length that is repeated where none came yet.
const FIRST_LENGTH: u8 = 8;

// A picture's bits, the lowest of each byte first.
pub(super) struct Bits<'a> {
    bytes: &'a [u8],
    // The bits taken off `bytes` and not yet read, and how many they are.
    held: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    pub(super) const fn new(bytes: &'a [u8]) -> Bits<'a> {
        Bits { bytes, held: 0, count: 0 }
    }

    // Reads a number of 32 bits at the most.
    pub(super) fn read(&mut self, count: u32) -> Result<u32, Flaw> {
        while self.count < count {
            let (first, rest) = self.bytes.split_first().ok_or(Flaw::Short)?;
            self.bytes = rest;
            self.held |= u64::from(*first) << self.count;
            self.count += u8::BITS;
        }
        let value = self.held & ((1 << count) - 1);
        self.held >>= count;
        self.count -= count;
        Ok(value as u32)
    }
}

// A prefix code: how many symbols have each length, and the symbols in the order of their codes.
pub(super) struct Code {
    counts: [u16; MAX_LENGTH + 1],
    symbols: Vec<u16>,
}

impl Code {
    // Lengths that leave a code unused, or use one twice, make none, but for a single symbol, which takes no bits.
    fn from_lengths(lengths: &[u8]) -> Result<Code, Flaw> {
        let mut counts = [0u16; MAX_LENGTH + 1];
        lengths.iter().filter(|length| **length > 0).for_each(|length| counts[usize::from(*length)] += 1);
        let mut symbols = Vec::new();
        for length in 1..=MAX_LENGTH as u8 {
            symbols.extend((0..lengths.len()).filter(|at| lengths[*at] == length).map(|at| at as u16));
        }
        let taken: u32 = (1..=MAX_LENGTH).map(|length| u32::from(counts[length]) << (MAX_LENGTH - length)).sum();
        if symbols.len() != 1 && taken != 1 << MAX_LENGTH {
            return Err(Flaw::Invalid("prefix code"));
        }
        Ok(Code { counts, symbols })
    }

    fn read_from(bits: &mut Bits<'_>, symbols: usize) -> Result<Code, Flaw> {
        let mut lengths = vec![0u8; symbols];
        if bits.read(1)? == 1 {
            let has_two = bits.read(1)? == 1;
            let first_bits = if bits.read(1)? == 1 { 8 } else { 1 };
            let first = bits.read(first_bits)?;
            let second = if has_two { Some(bits.read(8)?) } else { None };
            for symbol in [Some(first), second].into_iter().flatten() {
                *lengths.get_mut(symbol as usize).ok_or(Flaw::Invalid("prefix code"))? = 1;
            }
            return Code::from_lengths(&lengths);
        }
        let mut length_lengths = [0u8; LENGTH_SYMBOLS];
        let count = bits.read(4)? as usize + 4;
        for symbol in LENGTH_ORDER.iter().take(count) {
            length_lengths[*symbol] = bits.read(3)? as u8;
        }
        let code = Code::from_lengths(&length_lengths)?;
        let mut left = symbols;
        if bits.read(1)? == 1 {
            let count_bits = 2 + 2 * bits.read(3)?;
            left = bits.read(count_bits)? as usize + 2;
        }
        let (mut at, mut last) = (0, FIRST_LENGTH);
        while at < symbols && left > 0 {
            left -= 1;
            let symbol = code.read(bits)?;
            let (length, run) = match symbol {
                REPEAT => (last, 3 + bits.read(2)?),
                SHORT_GAP => (0, 3 + bits.read(3)?),
                symbol if symbol > SHORT_GAP => (0, 11 + bits.read(7)?),
                symbol => (symbol as u8, 1),
            };
            let room = lengths.get_mut(at..at + run as usize).ok_or(Flaw::Invalid("prefix code"))?;
            room.fill(length);
            at += run as usize;
            if symbol < REPEAT && length > 0 {
                last = length;
            }
        }
        Code::from_lengths(&lengths)
    }

    pub(super) fn read(&self, bits: &mut Bits<'_>) -> Result<usize, Flaw> {
        if let [symbol] = self.symbols[..] {
            return Ok(usize::from(symbol));
        }
        // The codes of a length follow each other, from twice the end of those a bit shorter.
        let (mut code, mut first, mut place) = (0u32, 0u32, 0usize);
        for count in self.counts.iter().skip(1) {
            code |= bits.read(1)?;
            let count = u32::from(*count);
            if code < first + count {
                return Ok(usize::from(self.symbols[place + (code - first) as usize]));
            }
            place += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Flaw::Broken)
    }
}

// The codes of a pixel: green, with a copy's length and the cached colours, then red, blue, alpha and a copy's distance.
pub(super) struct Group {
    pub(super) green: Code,
    pub(super) red: Code,
    pub(super) blue: Code,
    pub(super) alpha: Code,
    pub(super) distance: Code,
}

impl Group {
    pub(super) fn read(bits: &mut Bits<'_>, cached: usize) -> Result<Group, Flaw> {
        Ok(Group {
            green: Code::read_from(bits, LITERALS + LENGTHS + cached)?,
            red: Code::read_from(bits, LITERALS)?,
            blue: Code::read_from(bits, LITERALS)?,
            alpha: Code::read_from(bits, LITERALS)?,
            distance: Code::read_from(bits, DISTANCES)?,
        })
    }
}
