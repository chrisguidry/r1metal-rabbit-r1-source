// What a conversation shows in place of what the R1 does not show, and which of them stands for a file of a kind.

/// A conversation's stand-in for what the R1 does not show.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placeholder {
    Photo,
    Video,
    VoiceNote,
    File,
    Sticker,
    Contact,
    Poll,
    Unsupported,
}

pub(super) fn placeholder_of(kind: &str, is_voice: bool) -> Placeholder {
    if is_voice {
        Placeholder::VoiceNote
    } else if kind.starts_with("image/") {
        Placeholder::Photo
    } else if kind.starts_with("video/") {
        Placeholder::Video
    } else if kind.starts_with("audio/") {
        Placeholder::VoiceNote
    } else {
        Placeholder::File
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_by_kind() {
        assert_eq!(placeholder_of("audio/mp4", false), Placeholder::VoiceNote);
        assert_eq!(placeholder_of("image/png", true), Placeholder::VoiceNote, "the flag first");
    }
}
