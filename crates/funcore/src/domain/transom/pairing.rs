//! The code that pairs the R1 with a transom server, as the server's page shows it for the camera.

use super::service::is_plain_word;
use crate::codec::http::{SCHEME as ORIGIN_START, Target};
use alloc::string::String;
use alloc::vec::Vec;

const SCHEME: &str = "transom-pair:";
const VERSION: &str = "1";
// The longest text read as a code: a page of transom's shows one well under it.
const MAX_BYTES: usize = 1024;

/// What a pairing code holds: the server, and the one-time code and verifier the session is asked for with.
#[derive(Clone, PartialEq, Eq)]
pub struct Pairing {
    // The server, at its root.
    pub(super) server: Target,
    pub(super) code: String,
    pub(super) verifier: String,
}

// Whoever holds the code signs in as the owner: no log is told it.
impl core::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Pairing").finish_non_exhaustive()
    }
}

/// Why a text is no pairing code this device takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flaw {
    // It does not name itself transom's at all, and may be a code of another kind.
    Other,
    TooLong,
    // A version this firmware does not know: the server is newer than the R1.
    Version,
    // The server is reached without TLS, or its address is none.
    Server,
    Malformed,
}

// A percent-encoded value as it was (RFC 3986, 2.1); none where an escape is cut short or the bytes are no text.
fn decode(value: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        if *first != b'%' {
            bytes.push(*first);
            continue;
        }
        let [high, low, tail @ ..] = rest else { return None };
        let digit = |byte: &u8| char::from(*byte).to_digit(16);
        bytes.push((digit(high)? << 4 | digit(low)?) as u8);
        rest = tail;
    }
    String::from_utf8(bytes).ok()
}

// The server an address names, where that is all it names; a target may be of `wss` as well.
pub(super) fn to_server(address: &str) -> Option<Target> {
    Target::parse(address).filter(|target| target.path == "/" && address.starts_with(ORIGIN_START))
}

impl Pairing {
    /// Reads the text of a pairing code; a field this firmware does not know is passed over.
    pub fn parse(text: &str) -> Result<Pairing, Flaw> {
        let text = text.trim();
        let rest = text.strip_prefix(SCHEME).ok_or(Flaw::Other)?;
        if text.len() > MAX_BYTES {
            return Err(Flaw::TooLong);
        }
        let (version, fields) = rest.split_once('?').ok_or(Flaw::Malformed)?;
        if version != VERSION {
            return Err(Flaw::Version);
        }
        let field = |name: &str| {
            let mut named = fields.split('&').filter_map(|field| field.split_once('=')).filter(|(key, _)| *key == name);
            // A field given twice says two things.
            let value = named.next().filter(|_| named.next().is_none());
            value.and_then(|(_, value)| decode(value)).ok_or(Flaw::Malformed)
        };
        let secret =
            |name: &str| field(name).and_then(|word| is_plain_word(&word).then_some(word).ok_or(Flaw::Malformed));
        let server = to_server(&field("server")?).ok_or(Flaw::Server)?;
        Ok(Pairing { server, code: secret("code")?, verifier: secret("verifier")? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    const CODE: &str = "transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=c0de&verifier=ver1-f_ier";

    fn server_of(address: &str) -> Result<String, Flaw> {
        Pairing::parse(&format!("transom-pair:1?server={address}&code=a&verifier=b"))
            .map(|pairing| pairing.server.to_origin())
    }

    #[test]
    fn code_read() {
        let pairing = Pairing {
            server: Target::parse("https://transom.example.com").unwrap(),
            code: "c0de".into(),
            verifier: "ver1-f_ier".into(),
        };
        assert_eq!(Pairing::parse(CODE), Ok(pairing.clone()));
        assert_eq!(Pairing::parse(&format!(" {CODE}\n")), Ok(pairing.clone()), "blanks about it are no part of it");
        assert_eq!(Pairing::parse(&format!("{CODE}&note=x&bare")), Ok(pairing), "a field to come is passed over");
    }

    #[test]
    fn refused_codes() {
        let table = [
            ("", Flaw::Other),
            ("sk-abc", Flaw::Other),
            ("https://transom.example.com", Flaw::Other),
            ("transom-pair:1", Flaw::Malformed),
            ("transom-pair:2?server=https%3A%2F%2Ftransom.example.com&code=a&verifier=b", Flaw::Version),
            ("transom-pair:1?code=a&verifier=b", Flaw::Malformed),
            ("transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=a", Flaw::Malformed),
            ("transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=&verifier=b", Flaw::Malformed),
            ("transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=a&code=c&verifier=b", Flaw::Malformed),
            ("transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=a%0Ab&verifier=b", Flaw::Malformed),
            ("transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=a%2&verifier=b", Flaw::Malformed),
            ("transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=%FF&verifier=b", Flaw::Malformed),
        ];
        for (text, flaw) in table {
            assert_eq!(Pairing::parse(text), Err(flaw), "{text}");
        }
        assert_eq!(Pairing::parse(&format!("{CODE}&x={}", "x".repeat(MAX_BYTES))), Err(Flaw::TooLong));
    }

    #[test]
    fn server_is_an_origin_under_tls() {
        assert_eq!(server_of("https://transom.example.com:8443/"), Ok("https://transom.example.com:8443".into()));
        for address in [
            "http%3A%2F%2Ftransom.example.com",
            "wss://transom.example.com",
            "transom.example.com",
            "https://transom.example.com/inbox",
            "https://sam@transom.example.com",
            "https://",
            "",
        ] {
            assert_eq!(server_of(address), Err(Flaw::Server), "{address}");
        }
    }

    #[test]
    fn debug_hides_code() {
        assert_eq!(format!("{:?}", Pairing::parse(CODE)), "Ok(Pairing { .. })");
    }
}
