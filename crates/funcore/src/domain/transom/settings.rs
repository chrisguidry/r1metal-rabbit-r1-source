//! transom's own settings, in a file of its own.

use crate::base::text::parse_trimmed;
use alloc::string::{String, ToString};

/// How often the alarm fetches while the device sleeps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Interval(u8);

impl Interval {
    /// Every interval there is to choose from, never first.
    pub(crate) const ALL: [Interval; 5] = [Interval(0), Interval(5), Interval(10), Interval(15), Interval(60)];

    /// Its minutes, none where the alarm fetches nothing.
    pub(crate) const fn minutes(self) -> Option<u8> {
        if self.0 == 0 { None } else { Some(self.0) }
    }

    // A text that names none of them is the interval of a new device.
    pub(super) fn parse(text: &str) -> Interval {
        let minutes: Option<u8> = parse_trimmed(text);
        Interval::ALL.into_iter().find(|interval| Some(interval.0) == minutes).unwrap_or_default()
    }

    pub(super) fn to_text(self) -> String {
        self.0.to_string()
    }
}

impl Default for Interval {
    fn default() -> Interval {
        Interval(15)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_reads_back() {
        assert_eq!(Interval::ALL.map(|interval| Interval::parse(&interval.to_text())), Interval::ALL);
        assert_eq!(Interval::ALL.map(Interval::minutes), [None, Some(5), Some(10), Some(15), Some(60)]);
        for text in ["", "7", "-5", "often"] {
            assert_eq!(Interval::parse(text).minutes(), Some(15), "{text:?}");
        }
    }
}
