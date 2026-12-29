//! Which addresses are the internet's own, for a page whose address a stranger wrote: what the device reaches beside it, its own network among them, opens for no such page.

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Why nothing is fetched from a name that has an address of no public server.
pub const NOT_PUBLIC: &str = "its name leads to an address that is no public server's";
// The blocks of IPv4 addresses no public server has, each with the bits that are fixed (IANA's registry of special addresses): this network, private, shared by carriers (RFC 6598), loopback, link-local, private, the protocols' own, documentation, the relays of 6to4, private, benchmarks, documentation twice, multicast, and the rest to the broadcast address.
const CLOSED: [(Ipv4Addr, u32); 15] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];
// The addresses of IPv6 a network translates to IPv4 (RFC 6052), which hold that address in their last four bytes: a phone's network gives every IPv4 server one.
const TRANSLATED: [u16; 6] = [0x64, 0xff9b, 0, 0, 0, 0];

fn is_public_v4(address: Ipv4Addr) -> bool {
    !CLOSED.iter().any(|(block, bits)| (address.to_bits() ^ block.to_bits()) >> (u32::BITS - bits) == 0)
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    if let Some(address) = address.to_ipv4_mapped() {
        return is_public_v4(address);
    }
    let parts = address.segments();
    if parts.starts_with(&TRANSLATED) {
        let [.., a, b, c, d] = address.octets();
        return is_public_v4(Ipv4Addr::new(a, b, c, d));
    }
    // The internet's own are 2000::/3 alone (RFC 4291), less the protocols' own and Teredo (2001::/23), documentation, and 6to4, which holds an IPv4 address the check would not see.
    let is_special =
        matches!(parts, [0x2001, 0..=0x1ff, ..] | [0x2001, 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]);
    parts[0] & 0xe000 == 0x2000 && !is_special
}

/// True where every one of the addresses is of a public server, and there is one: a name that has any other is refused whole.
pub fn are_public(addresses: &[IpAddr]) -> bool {
    !addresses.is_empty()
        && addresses.iter().all(|address| match address {
            IpAddr::V4(address) => is_public_v4(*address),
            IpAddr::V6(address) => is_public_v6(*address),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn is_public(address: &str) -> bool {
        are_public(&[address.parse().unwrap()])
    }

    #[test]
    fn addresses_of_no_public_server() {
        let closed = [
            "0.0.0.0",
            "10.0.0.1",
            "10.255.255.255",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.8.8.8",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.7",
            "203.0.113.9",
            "224.0.0.251",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "fec0::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::fb",
            "::ffff:192.168.1.1",
            "::ffff:127.0.0.1",
            "::7f00:1",
            "64:ff9b::a00:1",
            "64:ff9b::7f00:1",
            "64:ff9b:1::a00:1",
            "100::1",
            "2001::1",
            "2001:db8::1",
            "2002:c0a8:101::1",
            "3fff::1",
        ];
        let open: Vec<&str> = closed.into_iter().filter(|address| is_public(address)).collect();
        assert!(open.is_empty(), "taken for public: {open:?}");
    }

    #[test]
    fn addresses_of_public_servers() {
        let public = [
            "1.1.1.1",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
            "2606:4700::1111",
            "2001:4860:4860::8888",
            "2a00:1450::1",
            "::ffff:1.1.1.1",
            "64:ff9b::101:101",
        ];
        let closed: Vec<&str> = public.into_iter().filter(|address| !is_public(address)).collect();
        assert!(closed.is_empty(), "refused: {closed:?}");
    }

    #[test]
    fn one_private_address_refuses_a_name() {
        let addresses = |all: &[&str]| all.iter().map(|address| address.parse().unwrap()).collect::<Vec<IpAddr>>();
        assert!(are_public(&addresses(&["1.1.1.1", "2606:4700::1111"])));
        assert!(!are_public(&addresses(&["1.1.1.1", "192.168.1.1"])), "the connection might go to either");
        assert!(!are_public(&[]), "a name without an address is none of a public server");
    }
}
