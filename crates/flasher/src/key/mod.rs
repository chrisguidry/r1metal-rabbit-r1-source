//! A key to one of the services on this computer: asked for, pasted or typed without being shown, checked with its service before it goes anywhere, then given to a flash, handed to a running R1, or shown as the QR code the R1's key window scans.

mod check;
mod terminal;

use crate::link::Choice;
use crate::link::console::{self, Console};
use crate::prompt::{self, Attempt};
use crate::{Result, remote};
use nusb::DeviceInfo;
use r1_funcore::domain::console::answer::KEY_STORED;
use r1_funcore::domain::console::command::Command;
use r1_funcore::domain::console::wire::ReplyLine;
use r1_funcore::openai::key::to_scan;
use r1_funcore::openai::provider::KeyKind;

// The question asked before a flash, which takes OpenAI's key alone.
const FOR_FLASH: &str = "OpenAI key for the R1, pasted or typed, not shown (Enter flashes without one): ";

// The company a key is from, as a sentence names it.
pub(crate) const fn company(service: KeyKind) -> &'static str {
    match service {
        KeyKind::OpenAi => "OpenAI",
        KeyKind::DeepInfra => "DeepInfra",
        KeyKind::Brave => "Brave",
    }
}

/// The service a word names, as `r1 key --service` takes it.
pub fn service(word: &str) -> std::result::Result<KeyKind, String> {
    let words = KeyKind::ALL.map(KeyKind::to_word).join(", ");
    KeyKind::ALL.into_iter().find(|kind| kind.to_word() == word).ok_or_else(|| format!("it is one of {words}"))
}

// The question `r1 key` asks.
fn question(service: KeyKind) -> String {
    format!("{} key, pasted or typed, not shown: ", company(service))
}

// A key asked for until one that its service takes is given, or none is: an empty line, or the input's end. Where the input is no terminal its first line alone is taken, and one that does not work is an error.
fn asked(question: &str, service: KeyKind) -> Result<Option<String>> {
    prompt::ask(question, |given| {
        let Some(given) = given.filter(|given| !given.trim().is_empty()) else {
            return Ok(Attempt::Taken(None));
        };
        if let Some(why) = check::refused(&given, service) {
            return Ok(Attempt::Refused(why.into()));
        }
        let key = given.trim().to_string();
        eprintln!("{} takes the key, {} characters", company(service), key.chars().count());
        Ok(Attempt::Taken(Some(key)))
    })
}

// True if the R1 runs r1metal and says in time that it keeps a key.
pub(crate) fn kept_on(device: &DeviceInfo) -> bool {
    if !console::is_r1metal(device) {
        return false;
    }
    let mut kept = false;
    let asked = Console::ask_at_once(device, &Command::Key(None), |line| kept |= line == ReplyLine::Data(KEY_STORED));
    asked.is_ok() && kept
}

// The key a flash gives the R1, asked for; none where none is given.
pub(crate) fn for_flash() -> Result<Option<String>> {
    asked(FOR_FLASH, KeyKind::OpenAi)
}

/// `r1 key`: a key asked for and checked, then handed to the chosen R1, which keeps it in place of any before; with `qr` shown as a code instead, for the R1's key window to scan.
pub fn set(choice: &Choice, service: KeyKind, qr: bool) -> Result<()> {
    let key = asked(&question(service), service)?.ok_or("no key given")?;
    let scan = to_scan(service, &key);
    if qr {
        let (code, side) = terminal::code(&scan).ok_or("the key is too long for a QR code")?;
        terminal::room_for(side)?;
        print!("{code}");
        eprintln!(
            "on the R1: AI KEY, SCAN QR CODE, and its camera to the code; past the first key that is SETTINGS, AI, SET API KEY"
        );
        return Ok(());
    }
    remote::running_console(choice)?.run(&Command::Key(Some(scan)), remote::show)?;
    eprintln!("the R1 keeps the key");
    if service == KeyKind::DeepInfra {
        eprintln!(
            "DeepInfra does the work at once where this is the R1's first AI key; beside another it is chosen on the R1: SETTINGS, AI, AI SERVICE"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_command_shows_code() {
        let parsed = crate::tests::parsed(r1_funcore::openai::key::SCAN_COMMAND);
        assert!(matches!(parsed, Some((_, crate::Task::Key { service: KeyKind::OpenAi, qr: true }))));
    }

    #[test]
    fn question_names_the_service() {
        assert_eq!(
            KeyKind::ALL.map(question),
            ["OpenAI", "DeepInfra", "Brave"].map(|name| format!("{name} key, pasted or typed, not shown: "))
        );
        for kind in KeyKind::ALL {
            assert_eq!(service(kind.to_word()), Ok(kind));
        }
        assert_eq!(service("example"), Err("it is one of openai, deepinfra, brave".into()));
    }
}
