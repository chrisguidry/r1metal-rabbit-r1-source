use alloc::borrow::Cow;
use alloc::string::String;

const BYTE_ORDER_MARK: &[u8] = &[0xEF, 0xBB, 0xBF];
const LATIN_9: &str = "iso-8859-15";
const WESTERN: [&str; 4] = ["iso-8859-1", "latin1", "windows-1252", "cp1252"];
const WINDOWS_1252_START: u8 = 0x80;
const WINDOWS_1252_TABLE: [u16; 32] = [
    0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D,
    0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D,
    0x017E, 0x0178,
];
const LATIN_9_TABLE: [(u8, char); 8] = [
    (0xA4, '\u{20AC}'),
    (0xA6, '\u{160}'),
    (0xA8, '\u{161}'),
    (0xB4, '\u{17D}'),
    (0xB8, '\u{17E}'),
    (0xBC, '\u{152}'),
    (0xBD, '\u{153}'),
    (0xBE, '\u{178}'),
];

// The character of a byte of Windows-1252, which browsers read what calls itself Latin-1 by too; a byte Windows gives none is the control of its number.
pub(super) fn western_char(byte: u8) -> char {
    match byte.checked_sub(WINDOWS_1252_START).and_then(|at| WINDOWS_1252_TABLE.get(usize::from(at))) {
        Some(&code) => char::from_u32(u32::from(code)).unwrap_or(char::REPLACEMENT_CHARACTER),
        None => char::from(byte),
    }
}

fn latin_9_char(byte: u8) -> char {
    LATIN_9_TABLE.iter().find(|(code, _)| *code == byte).map_or(char::from(byte), |(_, character)| *character)
}

// A document's text by what begins with its encoding's name: Latin-9, Windows-1252, or UTF-8, as which any other is read, and one a byte order mark begins whatever the name.
pub(crate) fn decode<'a>(document: &'a [u8], name: Option<&str>) -> Cow<'a, str> {
    if let Some(body) = document.strip_prefix(BYTE_ORDER_MARK) {
        return String::from_utf8_lossy(body);
    }
    let name = name.unwrap_or_default().to_ascii_lowercase();
    let to_char = if name.starts_with(LATIN_9) {
        latin_9_char
    } else if WESTERN.iter().any(|known| name.starts_with(known)) {
        western_char
    } else {
        return String::from_utf8_lossy(document);
    };
    Cow::Owned(document.iter().map(|&byte| to_char(byte)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_by_name() {
        assert_eq!(decode(b"K\xE4se \x80", Some("ISO-8859-1")), "K\u{E4}se \u{20AC}", "whatever its case");
        assert_eq!(decode(b"\xA4 \xBD \xE4", Some("iso-8859-15")), "\u{20AC} \u{153} \u{E4}", "Latin-9's own");
        for name in [None, Some("utf-8"), Some("koi8-r")] {
            assert_eq!(decode("K\u{E4}se".as_bytes(), name), "K\u{E4}se", "{name:?}");
        }
        let marked = [BYTE_ORDER_MARK, "K\u{E4}se".as_bytes()].concat();
        assert_eq!(decode(&marked, Some("windows-1252")), "K\u{E4}se", "a byte order mark before the name");
    }
}
