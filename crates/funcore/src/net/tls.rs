//! TLS as the device speaks it: what a connection is for, what each purpose offers and trusts, the name a certificate is for, and how a connection is told in the log.

use crate::base::der::{self, CONTEXT_ZERO, OBJECT_ID, PRINTABLE_STRING, SET, UTF8_STRING};
use crate::codec::http;
use alloc::format;
use alloc::string::String;

const HTTP: [&[u8]; 1] = [http::ALPN];
// The common name's attribute (X.520, 2.5.4.3).
const COMMON_NAME: [u8; 3] = [0x55, 0x04, 0x03];
// What a certificate's to-be-signed part holds before its subject: the serial number, the signature's algorithm, the issuer and the validity (RFC 5280, 4.1).
const BEFORE_SUBJECT: usize = 4;

/// What a TLS connection is for; each has one configuration for the process, so a server met again resumes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    Names,
    Http,
    Signal,
    // A call's relay or calling server reached over a stream.
    Relay,
    // A Hue bridge on the network, which no public authority vouches for.
    Hue,
}

/// The root certificates a purpose trusts: Mozilla's, Signal's two alone (`signal::hosts::ROOTS`), or Signify's two for a Hue bridge (`domain::hue::ROOTS`), whose certificate names the bridge, not a host, so that the chain alone is checked there and the name is the caller's (`common_name`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Roots {
    Public,
    Signal,
    Hue,
}

/// The versions of TLS a purpose speaks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Versions {
    // 1.3, and 1.2 where a server speaks no later one.
    Both,
    Tls13,
}

impl Purpose {
    pub const ALL: [Purpose; 5] = [Purpose::Names, Purpose::Http, Purpose::Signal, Purpose::Relay, Purpose::Hue];

    /// The protocols offered by ALPN: none to the resolver or a call's relay, HTTP/1.1 to every other server.
    pub const fn protocols(self) -> &'static [&'static [u8]] {
        match self {
            Purpose::Names | Purpose::Relay => &[],
            Purpose::Http | Purpose::Signal | Purpose::Hue => &HTTP,
        }
    }

    pub const fn roots(self) -> Roots {
        match self {
            Purpose::Names | Purpose::Http | Purpose::Relay => Roots::Public,
            Purpose::Signal => Roots::Signal,
            Purpose::Hue => Roots::Hue,
        }
    }

    pub const fn versions(self) -> Versions {
        match self {
            Purpose::Names | Purpose::Http | Purpose::Relay | Purpose::Hue => Versions::Both,
            Purpose::Signal => Versions::Tls13,
        }
    }
}

/// The common name of a certificate's subject; none where its encoding holds none.
pub fn common_name(certificate: &[u8]) -> Option<&str> {
    let (_, certificate, _) = der::split(certificate)?;
    let (_, mut fields, _) = der::split(certificate)?;
    if fields.first() == Some(&CONTEXT_ZERO) {
        fields = der::split(fields)?.2;
    }
    for _ in 0..BEFORE_SUBJECT {
        fields = der::split(fields)?.2;
    }
    let (_, mut names, _) = der::split(fields)?;
    while !names.is_empty() {
        let (tag, mut set, rest) = der::split(names)?;
        names = rest;
        while tag == SET && !set.is_empty() {
            let (_, attribute, rest) = der::split(set)?;
            set = rest;
            let (kind, id, value) = der::split(attribute)?;
            let (string, text, _) = der::split(value)?;
            if kind == OBJECT_ID && id == COMMON_NAME && matches!(string, UTF8_STRING | PRINTABLE_STRING) {
                return core::str::from_utf8(text).ok();
            }
        }
    }
    None
}

/// The log text of a TLS connection: the library's name of its version, and how the server took it.
pub fn to_text(version: Option<String>, is_resumed: bool) -> String {
    let handshake = if is_resumed { "known to the server from before" } else { "greeted in full" };
    format!("{}, {handshake}", version.as_deref().unwrap_or("TLS"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purpose_terms() {
        let terms = Purpose::ALL.map(|purpose| (purpose.protocols(), purpose.roots(), purpose.versions()));
        assert_eq!(
            terms,
            [
                (&[][..], Roots::Public, Versions::Both),
                (&[&b"http/1.1"[..]][..], Roots::Public, Versions::Both),
                (&[&b"http/1.1"[..]][..], Roots::Signal, Versions::Tls13),
                (&[][..], Roots::Public, Versions::Both),
                (&[&b"http/1.1"[..]][..], Roots::Hue, Versions::Both)
            ],
            "the resolver and a call's relay offer no protocol; Signal's hosts are trusted under its roots alone, over TLS 1.3, and a Hue bridge under Signify's"
        );
        assert!(Purpose::ALL.iter().enumerate().all(|(at, purpose)| *purpose as usize == at), "each by its place");
        assert_eq!(
            [to_text(Some("TLSv1_3".into()), true), to_text(None, false)],
            ["TLSv1_3, known to the server from before", "TLS, greeted in full"]
        );
    }

    #[test]
    fn certificate_names() {
        let bridge = include_bytes!("../../assets/hue/root-bridge.cer");
        assert_eq!(
            common_name(bridge),
            Some("root-bridge"),
            "past the version, the serial number, the algorithm, the issuer and the validity, the subject's common name"
        );
        let others: [&[u8]; 2] = [
            include_bytes!("../../assets/signal/root-rsa.cer"),
            include_bytes!("../../assets/signal/root-ed25519.cer"),
        ];
        assert!(others.iter().all(|root| common_name(root).is_some()), "of other roots too");
        assert_eq!(
            (common_name(&bridge[..bridge.len() / 2]), common_name(&[])),
            (None, None),
            "half a certificate, and none"
        );
    }
}
