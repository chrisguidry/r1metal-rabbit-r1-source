//! Numbers read out of bytes, bytes compared and searched, a C string's bytes, and a hardware address made of a hash.

const GROUP_ADDRESS: u8 = 0x01;
const LOCAL_ADDRESS: u8 = 0x02;

pub(crate) fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub(crate) fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub(crate) fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub(crate) fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub(crate) fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub(crate) fn ne32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(*bytes.get(at..)?.first_chunk()?))
}

pub(crate) fn ne64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_ne_bytes(*bytes.get(at..)?.first_chunk()?))
}

// Takes the same time wherever the bytes differ: it compares secrets.
pub(crate) fn same(one: &[u8], other: &[u8]) -> bool {
    one.len() == other.len() && one.iter().zip(other).fold(0, |differing, (a, b)| differing | (a ^ b)) == 0
}

pub(crate) fn contains(bytes: &[u8], part: &[u8]) -> bool {
    bytes.windows(part.len()).any(|at| at == part)
}

// The hardware address a hash gives: one station's and no maker's, by the two lowest bits of its first byte (IEEE 802).
pub(crate) fn to_local_address(hash: &[u8; 32]) -> [u8; 6] {
    let mut address = *hash.first_chunk().expect("a hash of thirty-two bytes");
    address[0] = address[0] & !GROUP_ADDRESS | LOCAL_ADDRESS;
    address
}

/// The bytes of a C string in a field of its own: up to its first zero.
pub fn until_zero(field: &[u8]) -> &[u8] {
    &field[..field.iter().position(|&byte| byte == 0).unwrap_or(field.len())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn until_zero_stops_at_zero() {
        let names = (until_zero(b"On\0\0junk"), until_zero(b"whole"), until_zero(b"\0"));
        assert_eq!(names, (&b"On"[..], &b"whole"[..], &b""[..]));
    }

    #[test]
    fn reads_numbers_within_bounds() {
        let bytes = [1, 2, 3, 4, 5, 6, 7, 8, 9];
        assert_eq!((le16(&bytes, 1), be16(&bytes, 1)), (Some(0x0302), Some(0x0203)));
        assert_eq!((le32(&bytes, 5), be32(&bytes, 5)), (Some(0x0908_0706), Some(0x0607_0809)));
        assert_eq!(
            (ne32(&bytes, 0), ne64(&bytes, 1)),
            (Some(u32::from_ne_bytes([1, 2, 3, 4])), Some(u64::from_ne_bytes([2, 3, 4, 5, 6, 7, 8, 9])))
        );
        assert_eq!((be64(&bytes, 1), be64(&bytes, 2)), (Some(0x0203_0405_0607_0809), None));
        assert_eq!((le16(&bytes, 8), be16(&bytes, 9)), (None, None));
        assert_eq!(
            (le32(&bytes, 6), be32(&bytes, usize::MAX), ne32(&bytes, 6), ne64(&bytes, 2)),
            (None, None, None, None)
        );
    }

    #[test]
    fn contains_part_anywhere() {
        assert!(contains(b"a part", b"part") && contains(b"part", b"part") && !contains(b"par", b"part"));
    }

    #[test]
    fn local_address_bits() {
        let first = |byte: u8| to_local_address(&[byte; 32]);
        assert_eq!(first(0xFF), [0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], "no group's");
        assert_eq!(first(0x00), [0x02, 0, 0, 0, 0, 0], "set locally, the rest as the hash has it");
    }

    #[test]
    fn same_compares_length_and_bytes() {
        assert!(same(&[1, 2, 3], &[1, 2, 3]) && !same(&[1, 2, 3], &[1, 2, 4]) && !same(&[1, 2], &[1, 2, 3]));
    }
}
