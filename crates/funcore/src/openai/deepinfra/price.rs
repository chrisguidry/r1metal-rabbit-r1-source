//! What DeepInfra asks for a model, in trillionths of a dollar a unit.

use alloc::format;
use alloc::string::String;

// Trillionths of a dollar in a cent, and in a millionth of a dollar.
const PER_CENT: f64 = 1e10;
const PER_MICRO: u64 = 1_000_000;
// Past any price: a thousand dollars a unit.
const MOST: f64 = 1e15;

const TOKENS: &str = "tokens";
const SECOND: &str = "second";
const CHARACTER: &str = "character";
const IMAGE: &str = "image";

/// The price of a language model's tokens: those that go in, those of them read from the cache, and those that come out.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TokenPrice {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

impl TokenPrice {
    // The price of a model that asks `share` of the price of what goes in for what the cache gives; the whole where none is told.
    pub(super) fn from_share(input: u64, share: Option<f64>, output: u64) -> TokenPrice {
        let share = share.filter(|share| (0.0..=1.0).contains(share)).unwrap_or(1.0);
        TokenPrice { input, cached: (input as f64 * share + 0.5) as u64, output }
    }

    // What so many tokens cost in millionths of a dollar, `cached` of the `input` read from the cache.
    pub(crate) const fn micros(self, input: u64, cached: u64, output: u64) -> u64 {
        let trillionths = input
            .saturating_sub(cached)
            .saturating_mul(self.input)
            .saturating_add(cached.saturating_mul(self.cached))
            .saturating_add(output.saturating_mul(self.output));
        to_micros(trillionths)
    }
}

/// What a model is paid by, and its price.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Price {
    Tokens(TokenPrice),
    // A second of sound written down.
    Second(u64),
    // A character read aloud.
    Character(u64),
    Image(u64),
}

const fn to_micros(trillionths: u64) -> u64 {
    trillionths.saturating_add(PER_MICRO / 2) / PER_MICRO
}

// The trillionths of a dollar in so many cents, to the nearest; zero is a price, and what is no price is none.
pub(super) fn from_cents(cents: f64) -> Option<u64> {
    let trillionths = cents * PER_CENT;
    (0.0..MOST).contains(&trillionths).then_some((trillionths + 0.5) as u64)
}

impl Price {
    /// What so many units cost in millionths of a dollar, to the nearest; tokens as those that go in.
    pub fn micros(&self, units: u64) -> u64 {
        match self {
            Price::Tokens(price) => price.micros(units, 0, 0),
            Price::Second(each) | Price::Character(each) | Price::Image(each) => to_micros(units.saturating_mul(*each)),
        }
    }

    // The words a file keeps it by.
    pub(super) fn to_words(self) -> String {
        match self {
            Price::Tokens(TokenPrice { input, cached, output }) => format!("{TOKENS} {input} {cached} {output}"),
            Price::Second(each) => format!("{SECOND} {each}"),
            Price::Character(each) => format!("{CHARACTER} {each}"),
            Price::Image(each) => format!("{IMAGE} {each}"),
        }
    }

    // The price the next words of a file's line tell, which it takes.
    pub(super) fn take<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<Price> {
        let unit = words.next()?;
        let mut number = || words.next()?.parse::<u64>().ok();
        match unit {
            TOKENS => Some(Price::Tokens(TokenPrice { input: number()?, cached: number()?, output: number()? })),
            SECOND => number().map(Price::Second),
            CHARACTER => number().map(Price::Character),
            IMAGE => number().map(Price::Image),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cents_to_trillionths() {
        assert_eq!(
            [9.8e-06, 0.000333, 9.9e-05, 1.5, 0.0].map(from_cents),
            [Some(98_000), Some(3_330_000), Some(990_000), Some(15_000_000_000), Some(0)],
            "a token, a second, a character and an image as DeepInfra lists them, and a model that costs nothing"
        );
        assert_eq!([-1.0, f64::NAN, f64::INFINITY, 1e30].map(from_cents), [None; 4]);
    }

    #[test]
    fn cached_share_of_input() {
        assert_eq!(
            TokenPrice::from_share(98_000, Some(0.03), 294_000),
            TokenPrice { input: 98_000, cached: 2_940, output: 294_000 }
        );
        for share in [None, Some(-1.0), Some(2.0), Some(f64::NAN)] {
            assert_eq!(TokenPrice::from_share(98_000, share, 1).cached, 98_000, "{share:?}: as what goes in");
        }
    }

    #[test]
    fn units_at_their_price() {
        assert_eq!(Price::Second(3_330_000).micros(780), 2_597, "13 minutes of sound for a quarter of a cent");
        assert_eq!(Price::Character(990_000).micros(1_000), 990);
        assert_eq!(Price::Image(15_000_000_000).micros(1), 15_000);
        assert_eq!([1, 2].map(|units| Price::Second(250_000).micros(units)), [0, 1], "to the nearest millionth");
        assert_eq!(Price::Character(0).micros(1_000), 0);
    }

    #[test]
    fn price_overflow_saturates() {
        let most = u64::MAX / PER_MICRO;
        assert_eq!(Price::Image(u64::MAX).micros(2), most);
        let dear = TokenPrice { input: u64::MAX, cached: u64::MAX, output: u64::MAX };
        assert_eq!(dear.micros(u64::MAX, 7, u64::MAX), most);
        assert_eq!(dear.micros(1, 5, 0), most, "more read from the cache than went in");
    }
}
