//! DNS (RFC 1035): the resolver over a stream (RFC 7858) or, where a network closes that port, over HTTPS (RFC 8484), what a server is named by, a network's NAT64 as its resolver tells it (RFC 7050), a relay of another station's questions to the resolver, and a question for a service's instances on the link (Multicast DNS, RFC 6762).

mod batch;
mod cache;
mod https;
mod lookup;
mod message;
pub mod multicast;
pub mod nat64;
mod relay;
mod state;

pub use batch::{Batch, BatchError, NoAddress};
pub use https::{check_size, check_status};
pub use lookup::Lookup;
pub use message::message_length;
pub use relay::{Relay, Streams, to_relay_line};
pub use state::{State, Step};

use crate::codec::http;
use crate::net::tls::Purpose;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

// Cloudflare's resolvers, which check signatures, a family in turn.
const RESOLVERS: [IpAddr; 4] = [
    IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111)),
    IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
    IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1001)),
    IpAddr::V4(Ipv4Addr::new(1, 0, 0, 1)),
];
// A resolver's addresses stand together in `RESOLVERS`, one of each family.
const FAMILIES: usize = 2;
/// The name their certificate is for.
pub const RESOLVER_NAME: &str = "one.one.one.one";
/// The port of DNS over TLS.
pub const PORT: u16 = 853;
pub const NO_ANSWER: &str = "the resolver sent what is no answer";

/// How the resolver is asked: over a stream under TLS (RFC 7858), or over HTTPS (RFC 8484) where a network closes the stream's port.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Transport {
    #[default]
    Tls,
    Https,
}

impl Transport {
    const fn port(self) -> u16 {
        match self {
            Transport::Tls => PORT,
            Transport::Https => http::PORT,
        }
    }

    const fn other(self) -> Transport {
        match self {
            Transport::Tls => Transport::Https,
            Transport::Https => Transport::Tls,
        }
    }

    /// The transport spoken at the port a race reached: HTTPS at its own, the stream at any other.
    pub const fn at(port: u16) -> Transport {
        if port == http::PORT { Transport::Https } else { Transport::Tls }
    }

    /// What its TLS connection is for.
    pub const fn purpose(self) -> Purpose {
        match self {
            Transport::Tls => Purpose::Names,
            Transport::Https => Purpose::Http,
        }
    }

    /// The questions as they go to the resolver in one piece: each behind its length on the stream, or each a request; none where a request cannot be written.
    pub fn write(self, questions: &[Vec<u8>]) -> Option<Vec<u8>> {
        match self {
            Transport::Tls => Some(questions.iter().flat_map(|question| message::to_frame(question)).collect()),
            Transport::Https => {
                let requests: Option<Vec<Vec<u8>>> =
                    questions.iter().map(|question| https::to_request(question)).collect();
                requests.map(|requests| requests.concat())
            }
        }
    }

    const fn to_log_text(self) -> &'static str {
        match self {
            Transport::Tls => "",
            Transport::Https => " over HTTPS",
        }
    }
}

/// The resolvers at both ports in the order a race tries them: of each resolver its addresses at `first`'s port, then at the other's, so that a port a network closes costs one refusal.
pub fn to_endpoints(first: Transport) -> Vec<SocketAddr> {
    let at = |resolver: &[IpAddr], transport: Transport| -> Vec<SocketAddr> {
        resolver.iter().map(|address| SocketAddr::new(*address, transport.port())).collect()
    };
    RESOLVERS
        .chunks(FAMILIES)
        .flat_map(|resolver| [at(resolver, first), at(resolver, first.other())])
        .flatten()
        .collect()
}

/// The log line of the port's watch.
pub fn to_watch_line(line: &str) -> String {
    format!("names: {line}")
}

/// The log line of an asking of the resolver, its times in milliseconds.
pub fn to_reached_line(
    transport: Transport,
    address: &str,
    connect_ms: u128,
    tls: &str,
    tls_ms: u128,
    names: usize,
    answer_ms: u128,
) -> String {
    format!(
        "names: {RESOLVER_NAME} reached at {address}{} in {connect_ms} ms, {tls} after {tls_ms} ms, the answers for {names} names after {answer_ms} ms",
        transport.to_log_text()
    )
}

/// Why a name has no addresses: it is no name a server can have, the resolver's answers give it none, or the asking could not be made (`E`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Unresolved<E> {
    Invalid,
    NoAddress(NoAddress),
    Failed(E),
}

fn canonical(name: &str) -> String {
    name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase()
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Host {
    Address(IpAddr),
    Name(String),
    Invalid,
}

impl Host {
    fn parse(name: &str) -> Host {
        if let Ok(address) = name.parse::<IpAddr>() {
            return Host::Address(address);
        }
        let name = canonical(name);
        if message::question(0, &name, message::TYPE_A).is_none() { Host::Invalid } else { Host::Name(name) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolver_families() {
        assert_eq!(RESOLVERS.map(|resolver| resolver.is_ipv6()), [true, false, true, false]);
    }

    #[test]
    fn log_lines() {
        assert_eq!(to_watch_line("53 answered 2 of 3"), "names: 53 answered 2 of 3");
        assert_eq!(
            to_reached_line(Transport::Tls, "1.1.1.1:853", 20, "TLS 1.3", 61, 2, 80),
            "names: one.one.one.one reached at 1.1.1.1:853 in 20 ms, TLS 1.3 after 61 ms, the answers for 2 names after 80 ms"
        );
        assert_eq!(
            to_reached_line(Transport::Https, "1.1.1.1", 20, "TLS 1.3", 61, 2, 80),
            "names: one.one.one.one reached at 1.1.1.1 over HTTPS in 20 ms, TLS 1.3 after 61 ms, the answers for 2 names after 80 ms",
            "the stream's line stays as it was, and the other way is told"
        );
    }

    #[test]
    fn transports() {
        assert_eq!(Transport::default(), Transport::Tls, "the stream first");
        assert_eq!(
            [Transport::at(853), Transport::at(443)].map(|transport| (transport, transport.purpose())),
            [(Transport::Tls, Purpose::Names), (Transport::Https, Purpose::Http)],
            "the port reached tells what is spoken there and what its TLS offers"
        );
        let port_and_family = |first: Transport| -> Vec<(u16, bool)> {
            to_endpoints(first).iter().map(|endpoint| (endpoint.port(), endpoint.is_ipv6())).collect()
        };
        assert_eq!(
            port_and_family(Transport::Tls),
            [
                (853, true),
                (853, false),
                (443, true),
                (443, false),
                (853, true),
                (853, false),
                (443, true),
                (443, false)
            ],
            "a resolver's two addresses at the stream's port, then the same at the other, then the next resolver"
        );
        assert_eq!(
            port_and_family(Transport::Https)[..4],
            [(443, true), (443, false), (853, true), (853, false)],
            "where HTTPS answered last, it goes first"
        );
        let endpoints = to_endpoints(Transport::Tls);
        assert_eq!(
            (endpoints[0].ip(), endpoints[2].ip(), endpoints[1].ip(), endpoints[5].ip()),
            (RESOLVERS[0], RESOLVERS[0], RESOLVERS[1], RESOLVERS[3]),
            "one resolver at both ports before the next, so that a closed port is found at the first"
        );
    }

    #[test]
    fn questions_written() {
        let questions = [alloc::vec![1u8, 2, 3], alloc::vec![4u8]];
        assert_eq!(
            Transport::Tls.write(&questions),
            Some(alloc::vec![0, 3, 1, 2, 3, 0, 1, 4]),
            "each behind its length, in one piece"
        );
        let requests = String::from_utf8(Transport::Https.write(&questions).unwrap()).unwrap();
        assert_eq!(
            requests.matches("GET /dns-query?dns=").count(),
            2,
            "each a request, one behind the other in one piece: {requests}"
        );
        assert!(requests.starts_with("GET /dns-query?dns=AQID HTTP/1.1\r\n") && requests.ends_with("\r\n\r\n"));
        assert_eq!(Transport::Https.write(&[]), Some(Vec::new()));
    }

    #[test]
    fn host_parse() {
        assert_eq!(canonical("One.One.One.ONE."), "one.one.one.one");
        assert_eq!(Host::parse("192.0.2.9"), Host::Address(IpAddr::from([192, 0, 2, 9])));
        assert_eq!(Host::parse("2001:db8::1"), Host::Address("2001:db8::1".parse().unwrap()));
        assert_eq!(Host::parse("One.One.One.ONE."), Host::Name("one.one.one.one".into()));
        assert_eq!((Host::parse("a..b"), Host::parse("")), (Host::Invalid, Host::Invalid));
    }
}
