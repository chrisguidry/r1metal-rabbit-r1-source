//! Who does each kind of work: the owner's provider where it does it, else OpenAI; and the keys the services are asked with.

/// A company whose models do the work.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Provider {
    #[default]
    OpenAi,
    DeepInfra,
}

/// A kind of work a provider may do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Job {
    Chat,
    // Everything the language model writes outside the conversation.
    Writing,
    Transcription,
    // A picture of words alone.
    Drawing,
    // A photo as pixel art.
    Redrawing,
    Speech,
    // The live translator.
    Translation,
}

impl Provider {
    pub(crate) const ALL: [Provider; 2] = [Provider::OpenAi, Provider::DeepInfra];

    // True where the provider has a model for the work.
    const fn does(self, job: Job) -> bool {
        match (self, job) {
            (Provider::OpenAi, _) => true,
            (Provider::DeepInfra, Job::Translation) => false,
            (
                Provider::DeepInfra,
                Job::Chat | Job::Writing | Job::Transcription | Job::Drawing | Job::Redrawing | Job::Speech,
            ) => true,
        }
    }

    /// The key the provider is asked with.
    pub const fn key(self) -> KeyKind {
        match self {
            Provider::OpenAi => KeyKind::OpenAi,
            Provider::DeepInfra => KeyKind::DeepInfra,
        }
    }

    // The word the settings' file keeps it by.
    pub(crate) const fn to_word(self) -> &'static str {
        self.key().to_word()
    }

    pub(crate) fn parse(word: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|provider| provider.to_word() == word)
    }
}

/// Who does `job` while `selected` is the owner's provider: that provider where it does the job, else OpenAI.
pub const fn provider_of(selected: Provider, job: Job) -> Provider {
    if selected.does(job) { selected } else { Provider::OpenAi }
}

/// A key the owner may give: one of a provider's, or the one the web is searched with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyKind {
    OpenAi,
    DeepInfra,
    Brave,
}

impl KeyKind {
    pub const ALL: [KeyKind; 3] = [KeyKind::OpenAi, KeyKind::DeepInfra, KeyKind::Brave];

    /// The key's file, in `storage::OPENAI`.
    pub const fn file(self) -> &'static str {
        match self {
            KeyKind::OpenAi => "key",
            KeyKind::DeepInfra => "deepinfra_key",
            KeyKind::Brave => "brave_key",
        }
    }

    // True for a provider's key, with which the device is of use.
    pub(crate) const fn is_ai(self) -> bool {
        matches!(self, KeyKind::OpenAi | KeyKind::DeepInfra)
    }

    /// The company's name as a screen writes it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            KeyKind::OpenAi => "OPENAI",
            KeyKind::DeepInfra => "DEEPINFRA",
            KeyKind::Brave => "BRAVE",
        }
    }

    /// The word a scanned code and the log name the company by.
    pub const fn to_word(self) -> &'static str {
        match self {
            KeyKind::OpenAi => "openai",
            KeyKind::DeepInfra => "deepinfra",
            KeyKind::Brave => "brave",
        }
    }
}

const NONE: Kept = Kept { kinds: [false; KeyKind::ALL.len()], is_partial: false };

/// The keys kept.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Kept {
    kinds: [bool; KeyKind::ALL.len()],
    is_partial: bool,
}

impl Kept {
    /// OpenAI's key, the others not looked for.
    pub const OPENAI: Kept = Kept { is_partial: true, ..NONE.with(KeyKind::OpenAi, true) };

    pub const fn has(self, kind: KeyKind) -> bool {
        self.kinds[kind as usize]
    }

    // True where nobody looked yet whether another company's key is kept.
    pub(crate) const fn is_partial(self) -> bool {
        self.is_partial
    }

    // True where that key is known not to be kept.
    pub(crate) const fn lacks(self, kind: KeyKind) -> bool {
        !self.is_partial && !self.has(kind)
    }

    // True where a key is known of another company's than OpenAI.
    pub(crate) fn has_others(self) -> bool {
        KeyKind::ALL.into_iter().any(|kind| kind != KeyKind::OpenAi && self.has(kind))
    }

    // True where a provider's key is kept, with which the first window may be left.
    pub(crate) fn has_ai(self) -> bool {
        KeyKind::ALL.into_iter().any(|kind| kind.is_ai() && self.has(kind))
    }

    /// These keys but for that kind's, which is kept or not as told.
    pub const fn with(mut self, kind: KeyKind, is_kept: bool) -> Kept {
        self.kinds[kind as usize] = is_kept;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOBS: [Job; 7] =
        [Job::Chat, Job::Writing, Job::Transcription, Job::Drawing, Job::Redrawing, Job::Speech, Job::Translation];

    #[test]
    fn jobs_of_each_provider() {
        assert_eq!(JOBS.map(|job| provider_of(Provider::OpenAi, job)), [Provider::OpenAi; 7], "OpenAI does them all");
        assert_eq!(
            JOBS.map(|job| Provider::DeepInfra.does(job)),
            [true, true, true, true, true, true, false],
            "DeepInfra has no live translator"
        );
        assert_eq!(Provider::default(), Provider::OpenAi, "a device nobody set asks OpenAI");
        for provider in Provider::ALL {
            assert_eq!(Provider::parse(provider.to_word()), Some(provider));
            assert!(provider.key().is_ai());
        }
        assert_eq!((Provider::parse("brave"), Provider::parse("")), (None, None), "a search is no provider");
    }

    #[test]
    fn translation_stays_with_openai() {
        assert_eq!(provider_of(Provider::DeepInfra, Job::Translation), Provider::OpenAi);
        assert_eq!(provider_of(Provider::DeepInfra, Job::Speech), Provider::DeepInfra);
    }

    #[test]
    fn kept_keys() {
        let none = Kept::default();
        assert!(!none.has_ai() && KeyKind::ALL.into_iter().all(|kind| !none.has(kind)));
        let brave = none.with(KeyKind::Brave, true);
        assert!(brave.has(KeyKind::Brave) && !brave.has_ai(), "a search alone does no work");
        let both = brave.with(KeyKind::DeepInfra, true);
        assert!(both.has_ai() && !both.has(KeyKind::OpenAi));
        assert_eq!(both.with(KeyKind::DeepInfra, false), brave, "one taken away leaves the others");
    }
}
