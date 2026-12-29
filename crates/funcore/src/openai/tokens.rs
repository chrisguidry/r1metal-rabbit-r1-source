// The token counts of the language model and the image model, and their price.

use super::deepinfra::price::TokenPrice;
use super::models::Model;
use super::money::dollars;
use crate::base::json::{number_at, text_at};
use alloc::format;
use alloc::string::String;

const LONG_CONTEXT_TOKENS: u64 = 272_000;
const RATE_UNIT: u64 = 1000;
const LISTED: &str = "the listed price";
// Millionths of a dollar a token of the image model's.
const TEXT_IN: u64 = 5;
const IMAGE_IN: u64 = 8;
const IMAGE_OUT: u64 = 30;

// Millionths of a dollar a thousand tokens, from OpenAI's price pages.
const fn rates(model: Model, is_long: bool) -> Rates {
    let [plain, cache_read, cache_write, cache_write_12h, output] = match (model, is_long) {
        (Model::Luna, false) => [100, 10, 125, 250, 500],
        (Model::Luna, true) => [200, 20, 250, 500, 750],
        (Model::Terra, false) => [1_000, 50, 1_250, 2_500, 5_000],
        (Model::Terra, true) => [2_000, 100, 2_500, 5_000, 7_500],
        (Model::Sol, false) => [2_000, 100, 2_500, 5_000, 10_000],
        (Model::Sol, true) => [4_000, 200, 5_000, 10_000, 15_000],
        (Model::Astra, false) => [8_000, 400, 10_000, 20_000, 40_000],
        (Model::Astra, true) => [16_000, 800, 20_000, 40_000, 60_000],
    };
    Rates { plain, cache_read, cache_write, cache_write_12h, output }
}

struct Rates {
    plain: u64,
    cache_read: u64,
    cache_write: u64,
    cache_write_12h: u64,
    output: u64,
}

/// The tokens of an answer: all input, those read from the cache, those written into it, of which those stored 12 hours, and the output, thought included; and the model that answered, which prices them where no price is `listed`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Usage {
    pub input: u64,
    pub cache_reads: u64,
    pub cache_writes: u64,
    pub cache_writes_12h: u64,
    pub(super) output: u64,
    pub(super) model: Model,
    pub(super) listed: Option<TokenPrice>,
}

impl Usage {
    pub(super) fn parse(response: &str) -> Usage {
        let count = |path: &[&str]| number_at::<u64>(response, path).unwrap_or(0);
        Usage {
            input: count(&["usage", "input_tokens"]),
            cache_reads: count(&["usage", "input_tokens_details", "cached_tokens"]),
            cache_writes: count(&["usage", "input_tokens_details", "cache_write_tokens"]),
            cache_writes_12h: count(&["usage", "input_tokens_details", "cache_write_tokens_details", "ttl_12h_tokens"]),
            output: count(&["usage", "output_tokens"]),
            model: text_at(response, &["model"]).map_or_else(Model::default, Model::named),
            listed: None,
        }
    }

    /// The same tokens at the listed price of the model asked for, whatever model's name the answer gives.
    pub(crate) fn priced(self, price: TokenPrice) -> Usage {
        Usage { listed: Some(price), ..self }
    }

    pub(super) fn is_counted(&self) -> bool {
        Usage { model: Model::default(), listed: None, ..*self } != Usage::default()
    }

    // The cost in millionths of a dollar, to the nearest; a count no answer could hold costs the most there is.
    pub(super) const fn micros(&self) -> u64 {
        if let Some(price) = self.listed {
            return price.micros(self.input, self.cache_reads, self.output);
        }
        let rates = rates(self.model, self.input > LONG_CONTEXT_TOKENS);
        let plain = self.input.saturating_sub(self.cache_reads).saturating_sub(self.cache_writes);
        let long_writes =
            if self.cache_writes_12h < self.cache_writes { self.cache_writes_12h } else { self.cache_writes };
        let units = plain
            .saturating_mul(rates.plain)
            .saturating_add(self.cache_reads.saturating_mul(rates.cache_read))
            .saturating_add((self.cache_writes - long_writes).saturating_mul(rates.cache_write))
            .saturating_add(long_writes.saturating_mul(rates.cache_write_12h))
            .saturating_add(self.output.saturating_mul(rates.output));
        units.saturating_add(RATE_UNIT / 2) / RATE_UNIT
    }

    /// The log text of the usage and its cost.
    pub fn to_log_line(self) -> String {
        // The answer's model is one of OpenAI's by its name alone: at a listed price it is not named.
        let payee = if self.listed.is_some() { LISTED } else { self.model.to_word() };
        format!(
            "{} tokens in, {} of them read from the cache and {} written into it, {} out, {} millionths of a dollar by {payee}",
            self.input,
            self.cache_reads,
            self.cache_writes,
            self.output,
            self.micros()
        )
    }
}

/// The tokens the service counted for a picture: text and picture in, picture out.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Picture {
    pub(super) text: u64,
    pub(super) image: u64,
    pub(super) out: u64,
}

impl core::ops::AddAssign for Picture {
    fn add_assign(&mut self, other: Picture) {
        self.text = self.text.saturating_add(other.text);
        self.image = self.image.saturating_add(other.image);
        self.out = self.out.saturating_add(other.out);
    }
}

impl Picture {
    pub(super) fn parse(document: &str) -> Picture {
        let count = |path: &[&str]| number_at(document, path).unwrap_or(0);
        Picture {
            text: count(&["usage", "input_tokens_details", "text_tokens"]),
            image: count(&["usage", "input_tokens_details", "image_tokens"]),
            out: count(&["usage", "output_tokens"]),
        }
    }

    pub(super) fn is_counted(&self) -> bool {
        *self != Picture::default()
    }

    // A count no answer could hold costs the most there is.
    pub(super) const fn micros(&self) -> u64 {
        self.text
            .saturating_mul(TEXT_IN)
            .saturating_add(self.image.saturating_mul(IMAGE_IN))
            .saturating_add(self.out.saturating_mul(IMAGE_OUT))
    }

    /// The log text of a picture's cost.
    pub fn to_log_line(self) -> String {
        let Picture { text, image, out } = self;
        format!("{text} tokens of text and {image} of picture in, {out} out, {}", dollars(self.micros()))
    }

    /// The log text of the cost of an answer without a picture.
    pub fn to_paid_text(self) -> String {
        format!("{} paid", dollars(self.micros()))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    // What a picture of the size and quality asked for counts.
    pub(in crate::openai) const PICTURE: Picture = Picture { text: 426, image: 1024, out: 439 };

    #[test]
    fn picture_cost() {
        assert_eq!(
            (PICTURE.micros(), dollars(PICTURE.micros())),
            (23_492, "$0.02".into()),
            "a picture at this quality costs a little over two cents"
        );
        assert!(PICTURE.is_counted() && !Picture::default().is_counted());
        assert_eq!(PICTURE.to_log_line(), "426 tokens of text and 1024 of picture in, 439 out, $0.02");
        assert_eq!(PICTURE.to_paid_text(), "$0.02 paid");
    }

    #[test]
    fn usage_and_cost() {
        let done = r#"{"status": "completed", "usage": {"input_tokens": 51234, "input_tokens_details": {"cached_tokens": 50000, "cache_write_tokens": 1000}, "output_tokens": 2100, "output_tokens_details": {"reasoning_tokens": 1800}, "total_tokens": 53334}}"#;
        let usage = Usage::parse(done);
        assert_eq!(
            usage,
            Usage {
                input: 51_234,
                cache_reads: 50_000,
                cache_writes: 1_000,
                cache_writes_12h: 0,
                output: 2_100,
                model: Model::Luna,
                listed: None
            }
        );
        assert_eq!(
            usage.micros(),
            1_698,
            "234 in at $0.10 a million, 50,000 read from the cache at $0.01, 1,000 written into it at $0.125, 2,100 out at $0.50"
        );
        assert_eq!(
            (
                Usage { input: 1450, output: 2439, ..Usage::default() }.micros(),
                Usage { input: 1450, cache_writes: 1450, output: 2439, ..Usage::default() }.micros()
            ),
            (1365, 1401),
            "a summary whose words the cache did not have, and the same written into it"
        );
        assert_eq!(
            [0, 4, 5].map(|input| Usage { input, ..Usage::default() }.micros()),
            [0, 0, 1],
            "to the nearest millionth"
        );
        assert_eq!(
            Usage { input: 10, cache_reads: 8, cache_writes: 8, ..Usage::default() }.micros(),
            1,
            "a count of more read and written than went in leaves nothing at the plain rate"
        );
        let long_writes = r#"{"usage": {"input_tokens": 64000, "input_tokens_details": {"cached_tokens": 60000, "cache_write_tokens": 4000, "cache_write_tokens_details": {"ttl_12h_tokens": 3000, "ttl_30m_tokens": 1000}}, "output_tokens": 0}}"#;
        assert_eq!(
            Usage::parse(long_writes),
            Usage {
                input: 64_000,
                cache_reads: 60_000,
                cache_writes: 4_000,
                cache_writes_12h: 3_000,
                output: 0,
                model: Model::Luna,
                listed: None
            }
        );
        assert_eq!(
            Usage::parse(long_writes).micros(),
            1_475,
            "60,000 read from the cache at $0.01 a million, 1,000 written into it for 30 minutes at $0.125, 3,000 for 12 hours at $0.25"
        );
        assert_eq!(
            Usage { input: 10, cache_writes: 4, cache_writes_12h: 9, ..Usage::default() }.micros(),
            2,
            "of more kept 12 hours than were written, those written"
        );
        assert_eq!(
            Usage { input: u64::MAX, output: u64::MAX, ..Usage::default() }.micros(),
            u64::MAX / RATE_UNIT,
            "a count no answer could hold costs the most there is, never what is left of it once it wraps"
        );
        for body in [r#"{"status": "in_progress", "usage": null}"#, "{}", "not json"] {
            assert_eq!(Usage::parse(body), Usage::default(), "{body}");
        }
        assert!(
            usage.is_counted()
                && Usage { output: 1, ..Usage::default() }.is_counted()
                && !Usage::default().is_counted()
                && !Usage { model: Model::Astra, ..Usage::default() }.is_counted()
        );
        assert_eq!(
            usage.to_log_line(),
            "51234 tokens in, 50000 of them read from the cache and 1000 written into it, 2100 out, 1698 millionths of a dollar by gpt-6-luna"
        );
        assert_eq!(
            Usage::parse(
                r#"{"usage": {"input_tokens": 1450, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 2439}}"#
            ),
            Usage { input: 1450, output: 2439, ..Usage::default() },
            "an answer that tells no writing into the cache had none"
        );
    }

    #[test]
    fn rates_of_answering_model() {
        let answered = |model: &str| {
            Usage::parse(&format!(
                r#"{{"model": "{model}", "usage": {{"input_tokens": 100000, "input_tokens_details": {{"cached_tokens": 50000}}, "output_tokens": 10000}}}}"#
            ))
        };
        assert_eq!(
            ["gpt-6-luna-2026-10-01", "gpt-6.1-terra", "gpt-6.2-sol", "gpt-6.2-astra", "gpt-7"]
                .map(|model| answered(model).micros()),
            [10_500, 102_500, 205_000, 820_000, 10_500],
            "50,000 in, 50,000 read from the cache and 10,000 out, at the rates of the model that answered, and a model of no known name at the cheapest"
        );
        assert_eq!(
            ["gpt-6.1-sol-2026-09-29", "gpt-6-astra"].map(|model| answered(model).micros()),
            [205_000, 820_000],
            "a former model at the rates of the one that took its place"
        );
        let long = Usage { input: 300_000, output: 1_000, model: Model::Sol, ..Usage::default() };
        assert_eq!(long.micros(), 1_215_000, "past 272,000 tokens in, the model's long rates");
    }

    const LISTED_PRICE: TokenPrice = TokenPrice { input: 98_000, cached: 2_940, output: 294_000 };

    #[test]
    fn listed_price_beats_the_name() {
        let answer = r#"{"model": "gpt-6.2-astra", "usage": {"input_tokens": 100000, "input_tokens_details": {"cached_tokens": 50000}, "output_tokens": 10000}}"#;
        let usage = Usage::parse(answer).priced(LISTED_PRICE);
        assert_eq!(usage.micros(), 4_900 + 147 + 2_940, "in, read from the cache, and out");
        assert!(usage.to_log_line().ends_with("7987 millionths of a dollar by the listed price"));
        assert!(usage.is_counted() && !Usage::default().priced(LISTED_PRICE).is_counted(), "a price counts nothing");
    }

    #[test]
    fn no_long_rates_on_a_listed_price() {
        let long = Usage { input: 1_000_000, output: 1_000, ..Usage::default() }.priced(LISTED_PRICE);
        assert_eq!(long.micros(), 98_000 + 294);
    }

    #[test]
    fn long_context_rates() {
        let micros = |input, cache_reads, cache_writes, output| {
            Usage { input, cache_reads, cache_writes, output, ..Usage::default() }.micros()
        };
        assert_eq!(micros(100_000, 0, 0, 10_000), 15_000, "a rundown of a cent and a half");
        assert_eq!(micros(272_000, 0, 0, 10_000), 32_200, "at the border still the usual rates");
        assert_eq!(
            micros(272_001, 0, 0, 10_000),
            61_900,
            "past it twice for what goes in and half again for what comes out"
        );
        assert_eq!(micros(400_000, 0, 0, 20_000), 95_000);
        assert_eq!(micros(300_000, 0, 300_000, 1_000), 75_750, "written into the cache at $0.25 a million");
        assert_eq!(micros(300_000, 290_000, 10_000, 1_000), 9_050, "read from it at $0.02");
        assert_eq!(
            Usage {
                input: 300_000,
                cache_writes: 300_000,
                cache_writes_12h: 300_000,
                output: 1_000,
                ..Usage::default()
            }
            .micros(),
            150_750,
            "and written into it for 12 hours at $0.50"
        );
    }
}
