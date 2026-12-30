//! The SIM's file, with its PIN and the APN typed for it.

use crate::base::lines::value;
use alloc::format;
use alloc::string::String;
use core::fmt;

/// The SIM's file in `cell::DIRECTORY`.
pub const FILE: &str = "sim";
const PIN_KEY: &str = "pin";
const APN_KEY: &str = "apn";
// The line of an APN emptied that the modem has not been told of yet.
const CLEARED_LINE: &str = "apn_cleared on";
// A PIN is 4 to 8 digits (3GPP TS 22.030).
pub(crate) const PIN_DIGITS: core::ops::RangeInclusive<usize> = 4..=8;
// The most characters of an APN's network identifier (3GPP TS 23.003, 9.1).
pub(crate) const MAX_APN_LENGTH: usize = 63;

/// A SIM's PIN; its `Debug` tells none of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Pin(String);

impl Pin {
    // The PIN in a text, if it is 4 to 8 digits.
    pub(crate) fn parse(text: &str) -> Option<Pin> {
        let text = text.trim();
        (PIN_DIGITS.contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit())).then(|| Pin(text.into()))
    }

    // The digits, for the command that hands them to the SIM.
    pub(crate) fn digits(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Pin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Pin")
    }
}

/// The name of the network's data access point, as its owner typed it: letters, digits, hyphens and dots alone, so that none ends the quotes of the command it goes into.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Apn(String);

impl Apn {
    // The APN in a text, if it is names of letters, digits and inner hyphens parted by dots (3GPP TS 23.003, 9.1).
    pub(crate) fn parse(text: &str) -> Option<Apn> {
        let is_name = |name: &str| {
            name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                && !name.is_empty()
                && !name.starts_with('-')
                && !name.ends_with('-')
        };
        let text = text.trim();
        (text.len() <= MAX_APN_LENGTH && text.split('.').all(is_name)).then(|| Apn(text.into()))
    }

    pub(crate) fn name(&self) -> &str {
        &self.0
    }
}

/// What the SIM's file keeps.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Sim {
    pub(super) pin: Option<Pin>,
    // The APN typed, none where the network's own is taken.
    pub(super) apn: Option<Apn>,
    // The modem may still hold an APN that was typed once and emptied since.
    pub(super) is_apn_cleared: bool,
}

impl Sim {
    /// The file's content; a line that does not read is passed over.
    pub fn parse(text: &str) -> Sim {
        Sim {
            pin: value(text, PIN_KEY).and_then(Pin::parse),
            apn: value(text, APN_KEY).and_then(Apn::parse),
            is_apn_cleared: text.lines().any(|line| line == CLEARED_LINE),
        }
    }

    pub fn to_text(&self) -> String {
        let pin = self.pin.as_ref().map(|pin| format!("{PIN_KEY} {}\n", pin.0));
        let apn = self.apn.as_ref().map(|apn| format!("{APN_KEY} {}\n", apn.0));
        let cleared = self.is_apn_cleared.then(|| format!("{CLEARED_LINE}\n"));
        [pin, apn, cleared].into_iter().flatten().collect()
    }

    /// The APN typed, none where the network's own is taken.
    pub const fn apn(&self) -> Option<&Apn> {
        self.apn.as_ref()
    }

    // Takes the APN typed, or none for the network's own; an APN emptied is still to be cleared in the modem.
    pub(super) fn set_apn(&mut self, apn: Option<Apn>) {
        self.is_apn_cleared = apn.is_none();
        self.apn = apn;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins() {
        assert!(Pin::parse("1234").is_some() && Pin::parse(" 12345678 ").is_some());
        for none in ["123", "123456789", "12a4", ""] {
            assert!(Pin::parse(none).is_none(), "{none:?}");
        }
        assert_eq!(format!("{:?}", Pin::parse("1234").unwrap()), "Pin", "no digit in the log");
    }

    #[test]
    fn apns() {
        for apn in ["internet", "web.example-net.mnc001.mcc001.gprs", " Data.2 "] {
            assert_eq!(Apn::parse(apn).as_ref().map(Apn::name), Some(apn.trim()));
        }
        let long = "a".repeat(MAX_APN_LENGTH + 1);
        let hostile = ["web\"", "web\",0", "web\\22", "web\rAT+EPOF", "web;+CFUN=0", "a b", "naïve"];
        for none in hostile.into_iter().chain(["", ".", "a..b", ".a", "a.", "-a", "a-.b", "a_b", &long]) {
            assert_eq!(Apn::parse(none), None, "{none:?}");
        }
        assert!(Apn::parse(&long[1..]).is_some());
    }

    #[test]
    fn apn_round_trip() {
        let mut sim = Sim::parse("pin 1234\napn internet\n");
        assert_eq!(sim.to_text(), "pin 1234\napn internet\n");
        sim.set_apn(None);
        assert_eq!(sim.to_text(), "pin 1234\napn_cleared on\n", "the modem is still to be told");
        assert_eq!(Sim::parse(&sim.to_text()), sim);
        assert_eq!(Sim::parse("apn a\"b\n"), Sim::default(), "a name that is none is passed over");
    }

    #[test]
    fn sim_round_trip() {
        let file = "pin 1234\n";
        let sim = Sim::parse(file);
        assert_eq!(sim.pin.as_ref().map(Pin::digits), Some("1234"));
        assert_eq!(sim.to_text(), file);
        let shown = format!("{sim:?}");
        assert!(!shown.contains("1234"), "{shown}");
        assert_eq!(Sim::parse("").to_text(), "", "nothing kept, nothing written");
        assert_eq!(
            Sim::parse("pin 12\nother 1\n"),
            Sim::default(),
            "a PIN that is none, and a line of another key, are passed over"
        );
    }
}
