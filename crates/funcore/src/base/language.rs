//! The languages the owner may have something written in: the Pokédex's entries, a section of the daily news.

/// A language something is written in at the owner's choice: of those the Pokédex's games are written in, the European Union's.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Language {
    #[default]
    English,
    German,
    French,
    Spanish,
    Italian,
}

impl Language {
    pub(crate) const ALL: [Language; 5] =
        [Language::English, Language::German, Language::French, Language::Spanish, Language::Italian];

    // Its ISO 639-1 code, by which PokéAPI, the kept files and the robot name it.
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::German => "de",
            Language::French => "fr",
            Language::Spanish => "es",
            Language::Italian => "it",
        }
    }

    pub(crate) fn parse(word: &str) -> Option<Language> {
        Language::ALL.into_iter().find(|language| language.code() == word)
    }

    // Its name as a model is told it.
    pub(crate) const fn english_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::German => "German",
            Language::French => "French",
            Language::Spanish => "Spanish",
            Language::Italian => "Italian",
        }
    }

    // The language a click steps to: the next, and behind the last the first.
    pub(crate) fn next(self) -> Language {
        Language::ALL[(self as usize + 1) % Language::ALL.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_by_code() {
        assert_eq!(Language::ALL.map(Language::code), ["en", "de", "fr", "es", "it"]);
        assert!(Language::ALL.into_iter().all(|language| Language::parse(language.code()) == Some(language)));
        assert_eq!(
            (Language::parse("nl"), Language::parse("DE"), Language::default()),
            (None, None, Language::English)
        );
    }

    #[test]
    fn language_names() {
        assert_eq!(
            Language::ALL.map(Language::english_name),
            ["English", "German", "French", "Spanish", "Italian"],
            "each as a model is told it"
        );
    }

    #[test]
    fn language_steps() {
        assert!(Language::ALL.iter().enumerate().all(|(at, language)| *language as usize == at), "each by its place");
        assert_eq!(
            Language::ALL.map(Language::next),
            [Language::German, Language::French, Language::Spanish, Language::Italian, Language::English],
            "a step goes on to the next, and round to the first"
        );
    }
}
