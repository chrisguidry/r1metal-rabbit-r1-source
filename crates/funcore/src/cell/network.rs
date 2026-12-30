//! The mobile network as the modem tells of it: how the device stands with it, how strong it is heard, and its name.

use alloc::string::String;

// The most bars a signal shows.
pub(crate) const MAX_BARS: u8 = BARS.len() as u8;
// The level each bar shows from, in dBm of RSRP, as Android draws LTE's by default.
const BARS: [i16; 4] = [-128, -118, -108, -98];
// How far past a bar's level the signal comes before the bars follow it, so that one that wavers there changes nothing.
const MARGIN: i16 = 2;

/// How strong the network is heard, in dBm of RSRP and in bars.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Signal {
    pub(crate) dbm: i16,
    pub(crate) bars: u8,
}

fn to_bars(dbm: i16) -> u8 {
    BARS.iter().filter(|from| dbm >= **from).count() as u8
}

impl Signal {
    /// The signal at a level, its bars as they were while the level is within the margin of them.
    pub fn new(dbm: i16, earlier: Option<Signal>) -> Signal {
        let kept = earlier.map(|signal| signal.bars.clamp(to_bars(dbm - MARGIN), to_bars(dbm + MARGIN)));
        Signal { dbm, bars: kept.unwrap_or_else(|| to_bars(dbm)) }
    }
}

/// Why the last try for a data connection failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    // No network took the device in.
    NotFound,
    // The network refused the device.
    Refused,
    // The device was let in and got no data connection.
    NoConnection,
}

/// How the device stands with the network.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Standing {
    #[default]
    Off,
    Searching,
    // In the network, with no data connection asked for.
    Registered,
    Connecting,
    Connected,
    Failed(Failure),
}

/// What the screens show of the network; its signal and its name only while the radio is on, and the name only where the network or its SIM told one.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Network {
    pub standing: Standing,
    pub signal: Option<Signal>,
    pub name: Option<String>,
    // The owner's own try is under way, not a stay's join alone.
    pub is_trying: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_by_level() {
        let levels = [(-141, 0), (-129, 0), (-128, 1), (-118, 2), (-116, 2), (-108, 3), (-98, 4), (-44, MAX_BARS)];
        for (dbm, bars) in levels {
            assert_eq!(Signal::new(dbm, None), Signal { dbm, bars });
        }
    }

    #[test]
    fn bars_hold_at_their_edge() {
        let bars = |levels: &[i16]| {
            levels.iter().fold(None, |earlier, dbm| Some(Signal::new(*dbm, earlier))).map(|signal| signal.bars)
        };
        assert_eq!(bars(&[-117, -119]), Some(2), "a level that wavers at an edge moves no bar");
        assert_eq!(bars(&[-119, -117]), Some(1));
        assert_eq!(bars(&[-117, -121]), Some(1), "one past it does");
        assert_eq!(bars(&[-119, -116]), Some(2));
        assert_eq!(bars(&[-120, -90]), Some(4), "and one far past it moves every bar at once");
    }
}
