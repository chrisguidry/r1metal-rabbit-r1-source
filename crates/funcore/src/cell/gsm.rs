//! The GSM alphabet a SIM keeps its network's name in.

use alloc::string::String;

const SEPTET_BITS: usize = 7;
// The default alphabet by its codes, its escape as a blank (3GPP TS 23.038, 6.2.1).
const ALPHABET: &str = "@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞ ÆæßÉ !\"#¤%&'()*+,-./0123456789:;<=>?¡ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÑÜ§¿abcdefghijklmnopqrstuvwxyzäöñüà";

// The text of `count` characters packed in 7 bits each, the first in the lowest bits.
pub(super) fn unpack(packed: &[u8], count: usize) -> String {
    let is_set = |bit: usize| packed.get(bit / 8).is_some_and(|byte| byte >> (bit % 8) & 1 == 1);
    let to_code = |at: usize| (0..SEPTET_BITS).map(|bit| usize::from(is_set(at * SEPTET_BITS + bit)) << bit).sum();
    (0..count).filter_map(|at| ALPHABET.chars().nth(to_code(at))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_text() {
        assert_eq!(ALPHABET.chars().count(), 1 << SEPTET_BITS, "a character for every code");
        assert_eq!(unpack(&[0xC8, 0x32, 0x9B, 0xFD, 0x06], 5), "Hello");
        assert_eq!(unpack(&[0xD4, 0x02, 0xBB, 0x10, 0x89, 0x01], 6), "Télé_1");
        assert_eq!(unpack(&[], 0), "");
    }
}
