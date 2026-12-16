use crate::codec::boolean::{Path, Paths};

// Costs count 256ths of a bit, the precision of a probability (RFC 6386, 7.1).
const FRACTION_BITS: u32 = 8;
pub(super) const ONE_BIT: u32 = 1 << FRACTION_BITS;
// The fraction bits of a logarithm worked out by repeated squaring, and the fixed point it squares in.
const LOG_FRACTION_BITS: u32 = 16;
const SQUARE_POINT: u32 = 30;

// log2(n) in 65536ths, by its whole part and its fraction's bits, one a squaring.
const fn log2(n: u32) -> u32 {
    let whole = u32::BITS - 1 - n.leading_zeros();
    let mut mantissa = (n as u64) << (SQUARE_POINT - whole);
    let mut fraction = 0;
    let mut bit = 0;
    while bit < LOG_FRACTION_BITS {
        mantissa = (mantissa * mantissa) >> SQUARE_POINT;
        fraction <<= 1;
        if mantissa >> (SQUARE_POINT + 1) != 0 {
            mantissa >>= 1;
            fraction |= 1;
        }
        bit += 1;
    }
    whole << LOG_FRACTION_BITS | fraction
}

// The cost of an event of `n` chances in 256: -log2(n / 256) in 256ths of a bit, rounded.
const BY_CHANCES: [u16; 257] = {
    let mut costs = [0u16; 257];
    let whole = (FRACTION_BITS << LOG_FRACTION_BITS) + (1 << (LOG_FRACTION_BITS - FRACTION_BITS - 1));
    let mut n = 1;
    while n < costs.len() {
        costs[n] = ((whole - log2(n as u32)) >> (LOG_FRACTION_BITS - FRACTION_BITS)) as u16;
        n += 1;
    }
    costs
};

// The cost of a bool whose chance of being false is `probability` in 256.
#[inline]
pub(super) const fn of_bool(probability: u8, bit: bool) -> u32 {
    let chances = if bit { 256 - probability as usize } else { probability as usize };
    BY_CHANCES[chances] as u32
}

// The cost of `zeros` false and `ones` true bools at `probability`.
pub(super) fn of_counts(probability: u8, [zeros, ones]: [u32; 2]) -> u32 {
    zeros * of_bool(probability, false) + ones * of_bool(probability, true)
}

// The cost of the bools down a path of a tree.
pub(super) const fn of_path((steps, depth): &Path, probabilities: &[u8]) -> u32 {
    let (mut sum, mut step) = (0, 0);
    while step < *depth {
        let (node, bit) = steps[step];
        sum += of_bool(probabilities[node / 2], bit);
        step += 1;
    }
    sum
}

// The costs of each leaf of a tree by its paths, from its first leaf on.
pub(super) const fn of_leaves<const LEAVES: usize>(paths: &Paths<LEAVES>, probabilities: &[u8]) -> [u32; LEAVES] {
    let mut costs = [0; LEAVES];
    let mut leaf = 0;
    while leaf < LEAVES {
        costs[leaf] = of_path(&paths.all()[leaf], probabilities);
        leaf += 1;
    }
    costs
}

// What a cost is worth in differences of pixels at `lambda`, the worth of a bit in 256ths of such a difference.
pub(super) const fn weigh(lambda: u32, cost: u32) -> u32 {
    (lambda * cost) >> (2 * FRACTION_BITS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costs_of_chances() {
        assert_eq!(BY_CHANCES[256], 0, "a certain event costs nothing");
        assert_eq!(BY_CHANCES[128], 256, "an even one a bit");
        assert_eq!(BY_CHANCES[64], 512, "one in four two bits");
        assert_eq!(BY_CHANCES[1], 2048, "one in 256 eight bits");
        assert_eq!(BY_CHANCES[192], 106, "three in four: 0.415 bits");
        assert_eq!(of_bool(255, true), 2048, "a true bool at the largest probability of false");
        assert_eq!(of_bool(1, true), 1, "and at the smallest: 0.0056 bits");
    }

    #[test]
    fn counts_cost_least_at_fit() {
        assert!(of_counts(192, [3, 1]) < of_counts(128, [3, 1]), "the fitting probability costs less");
    }
}
