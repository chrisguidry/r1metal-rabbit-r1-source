//! The keys to the services: their formats, their files, the verdict of a key's check, and the keeper thread's state.

use super::brave;
use super::deepinfra;
use super::fault::Fault;
use super::models;
use super::provider::{Kept, KeyKind};
use super::refusal::parse_refusal_bytes;
use super::request::parse_target;
use crate::base::handoff::{Orders, Ticket};
use crate::codec::http::{FORBIDDEN, OK, TOO_MANY_REQUESTS, Target, UNAUTHORIZED};
use crate::storage::OPENAI;
use alloc::format;
use alloc::string::String;
use core::ops::RangeInclusive;

const PREFIX: &str = "sk-";
// What DeepInfra's and Brave's keys begin with now; their older ones tell nobody's.
const DEEPINFRA_PREFIX: &str = "sk-di-";
const BRAVE_PREFIX: &str = "bsk_live_";
// What parts the company's word from its key in a scanned code; OpenAI's key goes alone.
const SEPARATOR: char = ':';
// The characters a key behind a company's word may have.
const LENGTHS: RangeInclusive<usize> = 16..=256;
/// Why a text handed over as a key is not kept.
pub const NOT_A_KEY: &str = "that is no key";
pub const SCANNED_KEY: &str = "a key read off a code";
pub const STORED_KEY: &str = "the kept key";

/// The log line of a kept key its service refused again.
pub fn to_refused_line(kind: KeyKind) -> String {
    format!("{}: the service refuses the kept key, which is kept no more", kind.to_word())
}

/// The log line of a key's check.
pub fn to_checked_line(kind: KeyKind, name: &str, status: u16, verdict: Verdict) -> String {
    format!("{}: {name} was checked: status {status}, {}", kind.to_word(), verdict.to_word())
}

/// Where a stored key came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Check,
    Flash,
    Console,
}

impl Source {
    /// The log line of a key of that kind stored.
    pub fn to_log_line(self, kind: KeyKind) -> String {
        let key = match self {
            Source::Check => "the service knows the key, which is",
            Source::Flash => "the key the flash gave is",
            Source::Console => "a key the console handed over is",
        };
        format!("{}: {key} kept in {OPENAI}/{}", kind.to_word(), kind.file())
    }
}

/// The `Authorization` value of a key.
pub fn to_bearer(key: &str) -> String {
    format!("Bearer {key}")
}

/// A key as its service's header takes it: Brave's as it is, a provider's as the bearer.
pub fn to_credential(kind: KeyKind, key: &str) -> String {
    match kind {
        KeyKind::OpenAi | KeyKind::DeepInfra => to_bearer(key),
        KeyKind::Brave => key.into(),
    }
}

/// Where a key of that kind proves itself: a list of models, or one search.
pub fn check_target(kind: KeyKind) -> Result<Target, Fault> {
    match kind {
        KeyKind::OpenAi => parse_target(models::check::ADDRESS),
        KeyKind::DeepInfra => parse_target(deepinfra::ADDRESS_CHECK),
        KeyKind::Brave => brave::check_target(),
    }
}

/// The key of that kind a file's text holds; none for a file that holds none.
pub fn parse_kept(kind: KeyKind, text: &str) -> Option<&str> {
    parse_file(text).filter(|key| kind == KeyKind::OpenAi || is_token(kind, key))
}

// The trimmed key of a file's text; none for a file that holds none.
pub(crate) fn parse_file(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|key| !key.is_empty())
}

/// The file's text of a key: trimmed, as a line of its own.
pub fn to_file_text(key: &str) -> String {
    format!("{}\n", key.trim())
}

/// The service's verdict on a checked key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Works,
    // The service knows the key and does not let it list the models, as a key without that scope: it may work for the rest.
    Known,
    // The service does not know the key: asking again comes to the same.
    Refused,
    // The service said nothing of the key this time.
    Unanswered,
}

impl Verdict {
    // Its word in the log's line of a check.
    const fn to_word(self) -> &'static str {
        match self {
            Verdict::Works => "Works",
            Verdict::Known => "Known",
            Verdict::Refused => "Refused",
            Verdict::Unanswered => "Unanswered",
        }
    }

    /// True if a scanned key is stored: the service knows it.
    pub const fn should_store(self) -> bool {
        matches!(self, Verdict::Works | Verdict::Known)
    }

    /// True if the stored key is removed: the service does not know it.
    pub const fn should_remove(self) -> bool {
        matches!(self, Verdict::Refused)
    }

    /// The window's result of a check; `is_stored` is whether the key was stored.
    pub const fn to_check_result(self, is_stored: bool) -> CheckResult {
        match self {
            Verdict::Works | Verdict::Known if is_stored => CheckResult::Stored,
            Verdict::Works | Verdict::Known => CheckResult::NotStored,
            Verdict::Refused => CheckResult::Refused,
            Verdict::Unanswered => CheckResult::Unanswered,
        }
    }
}

/// The verdict of an answer of that status and body to the check of a key of that kind.
pub fn parse_verdict(kind: KeyKind, status: u16, body: &[u8]) -> Verdict {
    match (kind, status, parse_refusal_bytes(body)) {
        (_, OK, _) => Verdict::Works,
        (KeyKind::Brave, status, Some(refusal)) if brave::is_of_unknown_token(status, &refusal) => Verdict::Refused,
        // A search too many comes from a token Brave knows.
        (KeyKind::Brave, TOO_MANY_REQUESTS, _) => Verdict::Known,
        (KeyKind::Brave, ..) => Verdict::Unanswered,
        // DeepInfra gives no code where a key proves itself, and has no 401 for a key it knows.
        (KeyKind::DeepInfra, UNAUTHORIZED, Some(_)) => Verdict::Refused,
        (_, status, Some(refusal)) if refusal.is_of_unknown_key(Some(status)) => Verdict::Refused,
        (_, UNAUTHORIZED | FORBIDDEN, Some(_)) => Verdict::Known,
        _ => Verdict::Unanswered,
    }
}

fn is_unknown_in(kind: KeyKind, status: u16, body: &[u8]) -> bool {
    parse_verdict(kind, status, body) == Verdict::Refused
}

/// True if an answer of that status says the service does not know the stored key of that kind; `body` none where it could not be read, `is_stored` false for a key under check.
pub fn is_stored_unknown(kind: KeyKind, is_stored: bool, status: u16, body: Option<&[u8]>) -> bool {
    is_stored && body.is_some_and(|body| is_unknown_in(kind, status, body))
}

/// The outcome of a key's check.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CheckResult {
    // The service knows the key, which replaced any stored before.
    Stored,
    // The service does not know the key.
    Refused,
    // The device is in no network.
    Offline,
    // The service said nothing of the key this time.
    Unanswered,
    // The service knows the key, which could not be stored.
    NotStored,
}

/// The report of the keys' keeper.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Report {
    /// The keys stored, once that is known anew.
    pub kept: Option<Kept>,
    /// The outcome of the last check, by its number.
    pub check: Option<(u32, CheckResult)>,
    /// The outcome of storing a key from the console, with the reason it failed.
    pub store: Option<Result<(), String>>,
    /// The stored key its service refused again, which is removed.
    pub refused: Option<KeyKind>,
    /// True if the flash's key is stored: the flash's choice is taken whole, and its stamp may be stored.
    pub is_flashed: bool,
}

impl Report {
    /// The report at the keeper's start; `kept` none where the partition cannot tell, which counts as no key so that the window asks for one.
    pub fn with_start(kept: Option<Kept>, is_flashed: bool) -> Report {
        Report { kept: Some(kept.unwrap_or_default()), is_flashed, ..Report::default() }
    }

    /// The report of a look for every key; nothing where the partition cannot tell.
    pub fn from_look(kept: Option<Kept>) -> Report {
        Report { kept, ..Report::default() }
    }

    // True where nothing came to pass with a key.
    pub(crate) const fn is_look(&self) -> bool {
        self.check.is_none() && self.store.is_none() && self.refused.is_none()
    }

    /// The report of a check, after which `kept` is stored: only a check that stored a key brings news of that.
    pub fn from_check(number: u32, result: CheckResult, kept: Option<Kept>) -> Report {
        Report {
            kept: kept.filter(|_| result == CheckResult::Stored),
            check: Some((number, result)),
            ..Report::default()
        }
    }

    /// The report of storing a key from the console, after which `kept` is stored.
    pub fn from_handover(result: Result<(), String>, kept: Option<Kept>) -> Report {
        Report { kept: kept.filter(|_| result.is_ok()), store: Some(result), ..Report::default() }
    }

    /// The report of a stored key's new check, before which `kept` was stored: one its service refused is kept no more, and the others stay.
    pub fn from_recheck(kind: KeyKind, is_refused: bool, kept: Kept) -> Report {
        Report {
            kept: is_refused.then(|| kept.with(kind, false)),
            refused: is_refused.then_some(kind),
            ..Report::default()
        }
    }

    fn merge(self, newer: Report) -> Report {
        Report {
            kept: newer.kept.or(self.kept),
            check: newer.check.or(self.check),
            store: newer.store.or(self.store),
            refused: newer.refused.or(self.refused),
            is_flashed: newer.is_flashed || self.is_flashed,
        }
    }
}

/// An order to the keys' keeper, done in order; a key goes as `parse_scan` reads it.
pub enum Order {
    Begin(Option<String>),
    Check(u32, String),
    Keep(String),
    Recheck(KeyKind),
    // Looks which other keys are kept than OpenAI's.
    Look,
}

/// The state the keys' keeper and the main loop share.
#[derive(Default)]
pub struct State {
    pub report: Report,
    pub orders: Orders<Order>,
    check: Ticket,
}

impl State {
    /// Queues the check of a scanned key, once for every check the window waits for; true if one was queued.
    pub fn ask_check(&mut self, request: Option<(u32, &str)>) -> bool {
        let Some((number, key)) = request.filter(|(number, _)| self.check.want(Some(*number))) else {
            return false;
        };
        self.orders.add(Order::Check(number, key.into()));
        true
    }

    /// Merges an order's report into the waiting one.
    pub fn add_report(&mut self, report: Report) {
        self.report = core::mem::take(&mut self.report).merge(report);
    }

    /// Takes the report; a check that ended may be asked for again.
    pub fn take_report(&mut self) -> Report {
        let report = core::mem::take(&mut self.report);
        report.check.iter().for_each(|(number, _)| self.check.answer(*number));
        report
    }
}

// Whose key a text begins as; every other company's that begins with `sk-` counts as OpenAI's.
fn begins_as(key: &str) -> Option<KeyKind> {
    let prefixes = [(DEEPINFRA_PREFIX, KeyKind::DeepInfra), (BRAVE_PREFIX, KeyKind::Brave), (PREFIX, KeyKind::OpenAi)];
    prefixes.into_iter().find(|(prefix, _)| key.starts_with(prefix)).map(|(_, kind)| kind)
}

/// The key a scanned or typed text holds and whose it is: a company's word, a colon and its key, or a key alone whose beginning tells the company.
pub fn parse_scan(text: &str) -> Option<(KeyKind, &str)> {
    let text = text.trim();
    let named = [KeyKind::DeepInfra, KeyKind::Brave].into_iter().find_map(|kind| {
        let key = text.strip_prefix(kind.to_word())?.strip_prefix(SEPARATOR)?;
        Some((kind, key))
    });
    match named.or_else(|| Some((begins_as(text)?, text)))? {
        (KeyKind::OpenAi, key) => parse_key(key).map(|key| (KeyKind::OpenAi, key)),
        (kind, key) => is_token(kind, key).then_some((kind, key)),
    }
}

/// The text `parse_scan` reads as that key.
pub fn to_scan(kind: KeyKind, key: &str) -> String {
    match kind {
        KeyKind::OpenAi => key.into(),
        KeyKind::DeepInfra | KeyKind::Brave => format!("{}{SEPARATOR}{key}", kind.to_word()),
    }
}

const fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// True for a key that begins as another company's do, given as one of that kind: it is never sent there.
pub fn is_of_another(kind: KeyKind, key: &str) -> bool {
    begins_as(key).is_some_and(|whose| whose != kind)
}

// True for what may be a key of DeepInfra's or Brave's.
fn is_token(kind: KeyKind, key: &str) -> bool {
    !is_of_another(kind, key) && LENGTHS.contains(&key.len()) && key.bytes().all(is_key_byte)
}

/// True for a scanned text that holds another company's key than OpenAI's.
pub fn is_of_others(text: &str) -> bool {
    parse_scan(text).is_some_and(|(kind, _)| kind != KeyKind::OpenAi)
}

/// The trimmed key of a text, if it looks like one of OpenAI's: the prefix, but not DeepInfra's, then letters, digits, hyphens and underscores alone.
pub(crate) fn parse_key(text: &str) -> Option<&str> {
    let key = Some(text.trim()).filter(|key| !is_of_another(KeyKind::OpenAi, key))?;
    let rest = key.strip_prefix(PREFIX)?;
    (!rest.is_empty() && rest.bytes().all(is_key_byte)).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_format() {
        assert_eq!(parse_key(" sk-proj-Ab3_-x9\n"), Some("sk-proj-Ab3_-x9"), "the blanks about it go");
        assert_eq!(parse_key("sk-Zx81"), Some("sk-Zx81"));
        for invalid in
            ["", "sk-", "pk-live-abc", "sk-ab cd", "sk-ab\ncd", "sk-abc+", "https://example.org/sk-a", "sk-\u{E4}"]
        {
            assert_eq!(parse_key(invalid), None, "{invalid:?}");
        }
    }

    #[test]
    fn verdicts() {
        let refusal = |code: &str| {
            alloc::format!(
                "{{\"error\": {{\"message\": \"x\", \"type\": \"invalid_request_error\", \"code\": {code}}}}}"
            )
        };
        let (unknown_key, scope, no_code) =
            (refusal("\"invalid_api_key\""), refusal("\"missing_scope\""), refusal("null"));
        assert_eq!(parse_verdict(KeyKind::OpenAi, 200, b"{\"data\": []}"), Verdict::Works);
        assert_eq!(
            parse_verdict(KeyKind::OpenAi, 401, unknown_key.as_bytes()),
            Verdict::Refused,
            "a key mistyped, deleted or revoked"
        );
        let no_permission =
            br#"{"error":"You have insufficient permissions for this operation. Missing scopes: api.model.read."}"#;
        assert_eq!(
            [
                parse_verdict(KeyKind::OpenAi, 401, scope.as_bytes()),
                parse_verdict(KeyKind::OpenAi, 401, no_code.as_bytes()),
                parse_verdict(KeyKind::OpenAi, 403, unknown_key.as_bytes()),
                parse_verdict(KeyKind::OpenAi, 403, no_permission)
            ],
            [Verdict::Known; 4],
            "a key without the scope to list the models, and a 403, as one without the permission to gets, come from a key the service knows"
        );
        assert_eq!(
            [
                parse_verdict(KeyKind::OpenAi, 401, b""),
                parse_verdict(KeyKind::OpenAi, 401, b"<html>401</html>"),
                parse_verdict(KeyKind::OpenAi, 429, scope.as_bytes()),
                parse_verdict(KeyKind::OpenAi, 500, b"")
            ],
            [Verdict::Unanswered; 4],
            "a refusal that is none of the service's, and any other status, tell nothing of the key"
        );
        assert!(crate::openai::models::check::ADDRESS.starts_with("https://api.openai.com/"));
        assert!(
            is_unknown_in(KeyKind::OpenAi, 401, unknown_key.as_bytes())
                && !is_unknown_in(KeyKind::OpenAi, 401, scope.as_bytes())
                && !is_unknown_in(KeyKind::OpenAi, 200, b"")
        );
    }

    #[test]
    fn log_lines() {
        assert_eq!(
            [Source::Check, Source::Flash, Source::Console].map(|source| source.to_log_line(KeyKind::OpenAi)),
            [
                "openai: the service knows the key, which is kept in .r1metal/openai/key",
                "openai: the key the flash gave is kept in .r1metal/openai/key",
                "openai: a key the console handed over is kept in .r1metal/openai/key",
            ]
        );
        assert_eq!(
            to_checked_line(KeyKind::OpenAi, STORED_KEY, 401, Verdict::Refused),
            "openai: the kept key was checked: status 401, Refused"
        );
        assert_eq!(
            [Verdict::Works, Verdict::Known, Verdict::Refused, Verdict::Unanswered].map(Verdict::to_word),
            ["Works", "Known", "Refused", "Unanswered"],
            "the words the log has had for each verdict"
        );
        let unknown = br#"{"error":{"message":"x","code":"invalid_api_key"}}"#;
        assert!(is_stored_unknown(KeyKind::OpenAi, true, 401, Some(unknown)));
        assert!(
            !is_stored_unknown(KeyKind::OpenAi, false, 401, Some(unknown))
                && !is_stored_unknown(KeyKind::OpenAi, true, 401, None)
        );
    }

    #[test]
    fn file_text_and_bearer() {
        assert_eq!(
            (to_file_text(" sk-a1 \n"), parse_file("sk-a1\n"), parse_file(" \n"), parse_file("")),
            ("sk-a1\n".into(), Some("sk-a1"), None, None)
        );
        assert_eq!(to_bearer("sk-a1"), "Bearer sk-a1");
    }

    #[test]
    fn verdict_actions() {
        assert_eq!(
            [Verdict::Works, Verdict::Known, Verdict::Refused, Verdict::Unanswered].map(Verdict::should_store),
            [true, true, false, false]
        );
        assert_eq!(
            [Verdict::Works, Verdict::Known, Verdict::Refused, Verdict::Unanswered].map(Verdict::should_remove),
            [false, false, true, false],
            "only a key the service does not know is taken away"
        );
        assert_eq!(
            [
                Verdict::Works.to_check_result(true),
                Verdict::Known.to_check_result(false),
                Verdict::Refused.to_check_result(false)
            ],
            [CheckResult::Stored, CheckResult::NotStored, CheckResult::Refused]
        );
        assert_eq!(Verdict::Unanswered.to_check_result(false), CheckResult::Unanswered);
    }

    // The keys kept of an owner who gave OpenAI's alone.
    fn openai_kept() -> Kept {
        Kept::default().with(KeyKind::OpenAi, true)
    }

    #[test]
    fn reports() {
        let kept = Some(openai_kept());
        assert_eq!(
            Report::from_handover(Ok(()), kept),
            Report { kept, store: Some(Ok(())), ..Report::default() },
            "a key the console handed over and kept is a key kept"
        );
        assert_eq!(
            Report::from_handover(Err("full".into()), kept),
            Report { store: Some(Err("full".into())), ..Report::default() },
            "one that could not be kept leaves the word on keys as it was"
        );
        assert_eq!(
            Report::from_recheck(KeyKind::OpenAi, false, openai_kept()),
            Report::default(),
            "a key the service did not refuse again stays"
        );
        assert_eq!(
            [Report::from_check(3, CheckResult::Stored, kept), Report::from_check(4, CheckResult::NotStored, kept)],
            [
                Report { kept, check: Some((3, CheckResult::Stored)), ..Report::default() },
                Report { check: Some((4, CheckResult::NotStored)), ..Report::default() }
            ],
            "a key a check kept is a key kept, and one it could not keep leaves the word on keys as it was"
        );
        assert_eq!(
            [
                Report::with_start(kept, true),
                Report::with_start(Some(Kept::default()), false),
                Report::with_start(None, false)
            ],
            [
                Report { kept, is_flashed: true, ..Report::default() },
                Report { kept: Some(Kept::default()), ..Report::default() },
                Report { kept: Some(Kept::default()), ..Report::default() }
            ],
            "as it begins, the keys kept, a partition that cannot tell counting as none, and whether the flash's was"
        );
    }

    #[test]
    fn refused_key_leaves_others() {
        let all = KeyKind::ALL.into_iter().fold(Kept::default(), |kept, kind| kept.with(kind, true));
        for refused in KeyKind::ALL {
            let report = Report::from_recheck(refused, true, all);
            assert_eq!(report.refused, Some(refused));
            for kind in KeyKind::ALL {
                assert_eq!(
                    report.kept.map(|kept| kept.has(kind)),
                    Some(kind != refused),
                    "{refused:?} refused, {kind:?}"
                );
            }
        }
    }

    #[test]
    fn check_asked_once() {
        use crate::base::handoff::Step;
        let mut state = State::default();
        assert!(!state.ask_check(None), "no check waited for, none queued");
        assert!(
            state.ask_check(Some((4, "sk-a"))) && !state.ask_check(Some((4, "sk-a"))),
            "the check the window waits for is queued once"
        );
        assert!(
            matches!(state.orders.next_step(), Some(Step::Serve(Order::Check(4, key))) if key == "sk-a")
                && state.orders.next_step().is_none(),
            "by its number, with its key"
        );
        state.add_report(Report::from_check(4, CheckResult::Unanswered, None));
        assert!(!state.ask_check(Some((4, "sk-a"))), "nor again while its report waits to be taken");
        assert_eq!(state.take_report().check, Some((4, CheckResult::Unanswered)));
        assert!(state.ask_check(Some((4, "sk-a"))), "its report taken, the same check may be asked for again");
    }

    #[test]
    fn merged_reports() {
        let earlier = Report {
            kept: Some(Kept::default()),
            check: Some((1, CheckResult::Refused)),
            store: None,
            refused: Some(KeyKind::OpenAi),
            is_flashed: true,
        };
        let kept = Some(openai_kept());
        let later = Report { kept, check: None, store: Some(Ok(())), refused: None, is_flashed: false };
        assert_eq!(
            earlier.merge(later),
            Report {
                kept,
                check: Some((1, CheckResult::Refused)),
                store: Some(Ok(())),
                refused: Some(KeyKind::OpenAi),
                is_flashed: true
            },
            "a refusal and a flash's key kept that were not taken yet are kept too"
        );
    }

    const DEEPINFRA_KEY: &str = "Fake0Fake0Fake0Fake0Fake0Fake0Fa";
    // As DeepInfra issues them now.
    const DEEPINFRA_MARKED_KEY: &str = "sk-di-Fake0Fake0Fake0Fake0Fake0Fake0Fa";
    const BRAVE_KEY: &str = "Fake_1Fake-1Fake_1Fake-1";
    // As Brave issues them now.
    const BRAVE_MARKED_KEY: &str = "bsk_live_Fake_1Fake-1Fake_1Fake-1";

    #[test]
    fn codes_of_three_companies() {
        let keys = [
            (KeyKind::OpenAi, "sk-proj-Fake0Key_-9"),
            (KeyKind::DeepInfra, DEEPINFRA_KEY),
            (KeyKind::DeepInfra, DEEPINFRA_MARKED_KEY),
            (KeyKind::Brave, BRAVE_KEY),
            (KeyKind::Brave, BRAVE_MARKED_KEY),
        ];
        for (kind, key) in keys {
            assert_eq!(parse_scan(&format!(" {}\n", to_scan(kind, key))), Some((kind, key)), "the code of its key");
            assert_eq!(parse_kept(kind, &to_file_text(key)), Some(key), "and the file it is kept in");
        }
        assert_eq!(to_scan(KeyKind::OpenAi, "sk-a"), "sk-a", "OpenAI's goes as it always has");
        assert_eq!(parse_scan(&format!("deepinfra:{DEEPINFRA_KEY}")), Some((KeyKind::DeepInfra, DEEPINFRA_KEY)));
        assert_eq!(parse_scan(&format!("brave:{BRAVE_KEY}")), Some((KeyKind::Brave, BRAVE_KEY)));
    }

    #[test]
    fn code_of_a_key_alone() {
        for (kind, key) in [
            (KeyKind::OpenAi, "sk-proj-Fake0Key_-9"),
            (KeyKind::DeepInfra, DEEPINFRA_MARKED_KEY),
            (KeyKind::Brave, BRAVE_MARKED_KEY),
        ] {
            assert_eq!(parse_scan(&format!(" {key}\n")), Some((kind, key)), "its beginning tells whose it is");
        }
        for text in [
            DEEPINFRA_KEY,
            BRAVE_KEY,
            "sk-di-short",
            "bsk_live_short",
            "bsk_admin_Fake_1Fake-1Fake_1",
            "sk-di-Fake0 Fake0Fake0",
        ] {
            assert_eq!(parse_scan(text), None, "{text:?} is nobody's");
        }
    }

    #[test]
    fn prefixed_code_of_nonsense() {
        let long = "a".repeat(257);
        for key in ["", "short", "Fake0Fake0Fake0 Fake0", "Fake0Fake0Fake0+Fake0", "Fake0Fake0Fake0\u{E4}Fake0", &long]
        {
            for word in ["deepinfra", "brave"] {
                assert_eq!(parse_scan(&format!("{word}:{key}")), None, "{word}:{key:?}");
            }
        }
        assert_eq!(parse_scan(DEEPINFRA_KEY), None, "a key that names no company is nobody's");
        assert_eq!(parse_scan(&format!("anthropic:{DEEPINFRA_KEY}")), None);
        assert_eq!(parse_scan("openai:sk-proj-Fake0Key_-9"), None);
        assert_eq!((parse_kept(KeyKind::Brave, "x y"), parse_kept(KeyKind::DeepInfra, "\n")), (None, None));
    }

    #[test]
    fn key_of_another_company() {
        for kind in [KeyKind::DeepInfra, KeyKind::Brave] {
            for key in ["sk-proj-Fake0Key1Fake2Key3", "sk-ant-Fake0Key1Fake2Key3"] {
                assert_eq!(parse_scan(&to_scan(kind, key)), None, "{key} is not {}'s", kind.to_word());
                assert_eq!(parse_kept(kind, key), None, "nor is it asked with where a file holds it");
                assert!(is_of_another(kind, key));
            }
        }
        assert!(!is_of_another(KeyKind::OpenAi, "sk-proj-Fake0Key_-9"));
        assert!(!is_of_another(KeyKind::DeepInfra, DEEPINFRA_KEY));
        assert!(!is_of_another(KeyKind::DeepInfra, DEEPINFRA_MARKED_KEY));
        for kind in [KeyKind::OpenAi, KeyKind::Brave] {
            assert!(is_of_another(kind, DEEPINFRA_MARKED_KEY));
        }
        assert_eq!(parse_scan(&to_scan(KeyKind::Brave, DEEPINFRA_MARKED_KEY)), None, "Brave is not asked");
        assert_eq!(parse_scan(&to_scan(KeyKind::DeepInfra, BRAVE_MARKED_KEY)), None, "nor DeepInfra");
        assert!(
            is_of_another(KeyKind::DeepInfra, BRAVE_MARKED_KEY) && !is_of_another(KeyKind::Brave, BRAVE_MARKED_KEY)
        );
    }

    #[test]
    fn brave_token_refused() {
        let refusal =
            |code: &str| format!("{{\"type\":\"ErrorResponse\",\"error\":{{\"code\":\"{code}\",\"status\":422}}}}");
        let (unknown, other) = (refusal("SUBSCRIPTION_TOKEN_INVALID"), refusal("VALIDATION"));
        let verdict = |status, body: &str| parse_verdict(KeyKind::Brave, status, body.as_bytes());
        assert_eq!(verdict(422, &unknown), Verdict::Refused);
        assert_eq!(verdict(429, &refusal("RATE_LIMITED")), Verdict::Known, "a search too soon after another");
        assert_eq!(verdict(200, "{}"), Verdict::Works);
        assert_eq!([verdict(422, &other), verdict(500, ""), verdict(401, "")], [Verdict::Unanswered; 3]);
        assert_eq!(
            parse_verdict(KeyKind::OpenAi, 422, unknown.as_bytes()),
            Verdict::Unanswered,
            "Brave's word on a token is no provider's on a key"
        );
        assert!(is_stored_unknown(KeyKind::Brave, true, 422, Some(unknown.as_bytes())));
    }

    #[test]
    fn deepinfra_key_refused() {
        let unknown = br#"{"error":{"message":"x","code":"invalid_api_key"}}"#;
        assert_eq!(parse_verdict(KeyKind::DeepInfra, 401, unknown), Verdict::Refused);
        let uncoded = br#"{"detail":"User is not authorized to access this resource"}"#;
        assert_eq!(
            parse_verdict(KeyKind::DeepInfra, 401, uncoded),
            Verdict::Refused,
            "as the address of the check says it, so that a mistyped key is not kept"
        );
        assert_eq!(parse_verdict(KeyKind::DeepInfra, 401, b"<html>401</html>"), Verdict::Unanswered);
        assert_eq!(parse_verdict(KeyKind::DeepInfra, 200, b"{}"), Verdict::Works);
    }

    #[test]
    fn each_key_proves_itself_at_its_service() {
        let hosts = KeyKind::ALL.map(|kind| check_target(kind).unwrap().host);
        assert_eq!(hosts, ["api.openai.com", "api.deepinfra.com", "api.search.brave.com"]);
        assert_eq!(to_credential(KeyKind::DeepInfra, "abc"), "Bearer abc");
        assert_eq!(
            Source::Console.to_log_line(KeyKind::DeepInfra),
            "deepinfra: a key the console handed over is kept in .r1metal/openai/deepinfra_key"
        );
        assert_eq!(to_refused_line(KeyKind::OpenAi), "openai: the service refuses the kept key, which is kept no more");
    }
}
