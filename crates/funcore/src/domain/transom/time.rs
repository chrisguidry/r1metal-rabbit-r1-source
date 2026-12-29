//! The times transom's server writes (RFC 3339).

use crate::base::time::stamp::parse_iso_day;
use crate::base::time::{MILLIS_PER_SECOND, MINUTES_PER_HOUR, SECONDS_PER_DAY, SECONDS_PER_HOUR, SECONDS_PER_MINUTE};

const HOURS_PER_DAY: u64 = SECONDS_PER_DAY / SECONDS_PER_HOUR;
const DATE_LENGTH: usize = 10;
const FRACTION_DIGITS: usize = 3;

fn digits(text: &str) -> Option<u64> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())).then(|| text.parse().ok()).flatten()
}

// Two parts of two digits with a colon between them.
fn pair(text: &str) -> Option<(u64, u64)> {
    let (first, second) = text.split_once(':').filter(|(first, second)| first.len() == 2 && second.len() == 2)?;
    Some((digits(first)?, digits(second)?))
}

// The seconds an offset from UTC adds and takes away.
fn offset(text: &str) -> Option<(u64, u64)> {
    if text.eq_ignore_ascii_case("z") {
        return Some((0, 0));
    }
    let (hours, minutes) =
        pair(text.get(1..)?).filter(|(hours, minutes)| *hours < HOURS_PER_DAY && *minutes < MINUTES_PER_HOUR)?;
    let seconds = hours * SECONDS_PER_HOUR + minutes * SECONDS_PER_MINUTE;
    match text.as_bytes()[0] {
        b'+' => Some((0, seconds)),
        b'-' => Some((seconds, 0)),
        _ => None,
    }
}

// A time as milliseconds since 1970, its finer digits left out; none for what is no time from then on.
pub(super) fn parse_ms(text: &str) -> Option<u64> {
    let day = parse_iso_day(text.get(..DATE_LENGTH)?)?.to_seconds();
    let rest = text[DATE_LENGTH..].strip_prefix(['T', 't', ' '])?;
    let clock =
        rest.get(..5).and_then(pair).filter(|(hour, minute)| *hour < HOURS_PER_DAY && *minute < MINUTES_PER_HOUR);
    let (hour, minute) = clock?;
    let rest = rest[5..].strip_prefix(':')?;
    // A leap second is the last second of its minute.
    let second =
        rest.get(..2).and_then(digits).filter(|second| *second <= SECONDS_PER_MINUTE)?.min(SECONDS_PER_MINUTE - 1);
    let rest = &rest[2..];
    let (ms, rest) = match rest.strip_prefix('.') {
        Some(fraction) => {
            let end = fraction.find(|letter: char| !letter.is_ascii_digit())?;
            let kept = &fraction[..end.min(FRACTION_DIGITS)];
            (digits(kept)? * 10u64.pow((FRACTION_DIGITS - kept.len()) as u32), &fraction[end..])
        }
        None => (0, rest),
    };
    let (added, taken) = offset(rest)?;
    let seconds = (day + hour * SECONDS_PER_HOUR + minute * SECONDS_PER_MINUTE + second + added).checked_sub(taken)?;
    Some(seconds * MILLIS_PER_SECOND + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read() {
        let table = [
            ("1970-01-01T00:00:00Z", 0),
            ("2026-10-16T14:02:00Z", 1_792_159_320_000),
            ("2026-10-16T14:02:00.5Z", 1_792_159_320_500),
            ("2026-10-16T14:02:00.123456789Z", 1_792_159_320_123),
            ("2026-10-16t14:02:00z", 1_792_159_320_000),
            ("2026-10-16T16:02:00+02:00", 1_792_159_320_000),
            ("2026-10-16T09:32:00-04:30", 1_792_159_320_000),
            ("2026-10-16T14:01:60Z", 1_792_159_319_000),
        ];
        for (text, ms) in table {
            assert_eq!(parse_ms(text), Some(ms), "{text}");
        }
    }

    #[test]
    fn no_times() {
        for text in [
            "",
            "soon",
            "2026-10-16",
            "2026-10-16T14:02",
            "2026-10-16T14:02:00",
            "2026-10-16T14:02:00.Z",
            "2026-10-16T14:02:00.5",
            "2026-02-30T14:02:00Z",
            "2026-10-16T24:02:00Z",
            "2026-10-16T14:60:00Z",
            "2026-10-16T14:02:61Z",
            "2026-10-16T14:02:00+2:00",
            "2026-10-16T14:02:00\u{E9}",
            "2026-10-1\u{E9}T14:02:00Z",
            "1970-01-01T00:00:00+01:00",
            "1969-12-31T23:59:59Z",
        ] {
            assert_eq!(parse_ms(text), None, "{text:?}");
        }
    }
}
