// DER (ITU-T X.690): an encoding taken apart value by value, each by its tag.

pub(crate) const SET: u8 = 0x31;
pub(crate) const OBJECT_ID: u8 = 0x06;
pub(crate) const UTF8_STRING: u8 = 0x0C;
pub(crate) const PRINTABLE_STRING: u8 = 0x13;
// The first context-specific tag of a constructed value, which a certificate's version stands under.
pub(crate) const CONTEXT_ZERO: u8 = 0xA0;
// A length's first byte with this bit set counts the bytes of the length behind it.
const LONG_LENGTH: u8 = 0x80;
// The most bytes of a length taken: four count past any encoding the device reads.
const LENGTH_BYTES: usize = 4;

// The first value of `bytes`: its tag, its content and what follows it; none for what is no whole value.
pub(crate) fn split(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = bytes.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (length, rest) = if first & LONG_LENGTH == 0 {
        (usize::from(first), rest)
    } else {
        let count = usize::from(first & !LONG_LENGTH);
        if count == 0 || count > LENGTH_BYTES {
            return None;
        }
        let (digits, rest) = rest.split_at_checked(count)?;
        (digits.iter().fold(0, |length, digit| length << u8::BITS | usize::from(*digit)), rest)
    };
    let (content, rest) = rest.split_at_checked(length)?;
    Some((tag, content, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEQUENCE: u8 = 0x30;

    #[test]
    fn values_split() {
        assert_eq!(split(&[0x02, 0x01, 0x05, 0xFF]), Some((0x02, &[0x05][..], &[0xFF][..])), "a short length");
        let mut long = alloc::vec![SEQUENCE, 0x81, 0x80];
        long.extend([7; 0x80]);
        assert_eq!(split(&long).map(|(tag, content, rest)| (tag, content.len(), rest.len())), Some((SEQUENCE, 128, 0)));
        assert_eq!(
            split(&[0x04, 0x82, 0x01, 0x00]).map(|(_, content, _)| content.len()),
            None,
            "a length of 256 over nothing is no value"
        );
        assert_eq!(
            [split(&[]), split(&[0x04]), split(&[0x04, 0x80]), split(&[0x04, 0x85, 0, 0, 0, 0, 1, 0])],
            [None, None, None, None],
            "no length, a length of no bytes, and one longer than any taken"
        );
    }
}
