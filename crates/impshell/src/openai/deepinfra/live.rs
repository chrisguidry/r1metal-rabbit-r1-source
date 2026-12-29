// DeepInfra and Brave themselves, asked through the app's own code: run by hand, with DEEPINFRA_API_KEY, BRAVE_API_KEY and the path of a recording in R1_RECORDING, for a few cents.

use super::super::{Account, image, transcript, write};
use super::failure::tests::account;
use crate::wifi::radio::tests::{hold, up};
use r1_funcore::domain::{scribe, web};
use r1_funcore::openai::background::{Text, Work};
use r1_funcore::openai::ledger::SummaryKind;
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::transcript::Subject;
use std::path::PathBuf;

const WORDS: &str = "Remember to order the oak boards on Thursday, call Anna about the hinges, and measure the door again: it is 82 centimetres, not 80.";

fn variable(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn live_account(test: &str) -> (Account, PathBuf) {
    let (account, root) = account(test);
    for (kind, name) in [(KeyKind::DeepInfra, "DEEPINFRA_API_KEY"), (KeyKind::Brave, "BRAVE_API_KEY")] {
        account.write_key(kind, &variable(name)).unwrap();
    }
    (account, root)
}

// Tells what the ledger holds, and takes the keys away.
fn end(account: &Account, root: PathBuf) {
    println!("booked: {}", account.ledger().unwrap().to_text().trim());
    std::fs::remove_dir_all(root).unwrap();
}

fn show(text: &Text) {
    println!("{} {}\n{}", text.writer, text.usage.to_log_line(), text.text);
}

#[test]
#[ignore = "asks DeepInfra"]
fn live_summary() {
    let (account, root) = live_account("live_summary");
    let mut stay = Some(hold(&account.0.online));
    let kind = SummaryKind::Note;
    let text = write::write_text(&account, &mut stay, Work::Summary(kind), WORDS, |thinking, words| {
        scribe::to_request(kind, thinking, words)
    });
    end(&account, root);
    let text = text.unwrap();
    show(&text);
    assert!(text.text.contains("Anna") && text.text.contains("82"));
}

#[test]
#[ignore = "asks DeepInfra and Brave"]
fn live_text_with_a_search() {
    let (account, root) = live_account("live_search");
    let mut stay = Some(hold(&account.0.online));
    let input = "Request: the newest stable release of the Rust compiler and what is new in it\nNo page shows.\n";
    let text = write::write_text(&account, &mut stay, Work::Page, input, |thinking, input| {
        web::to_request(thinking, input, None)
    });
    end(&account, root);
    let text = text.unwrap();
    show(&text);
    assert!(text.text.starts_with("# ") && text.text.contains("LINKS"));
}

#[test]
#[ignore = "asks DeepInfra"]
fn live_transcript() {
    let recording = std::fs::read(variable("R1_RECORDING")).unwrap();
    let (account, root) = live_account("live_transcript");
    let words = transcript::transcribe(&account, &up(), (&recording, 5), (Subject::Note, "", &[]), None);
    end(&account, root);
    let words = words.unwrap();
    println!("{words}");
    assert!(!words.is_empty());
}

#[test]
#[ignore = "asks DeepInfra"]
fn live_drawing_and_redrawing() {
    let (account, root) = live_account("live_pictures");
    let drawn = image::draw(&account, &up(), "A wooden boat on a calm lake at dusk.");
    let redrawn =
        drawn.as_ref().map(|(picture, _)| image::redraw(&account, &up(), picture, |step| println!("{step:?}")));
    end(&account, root);
    let (drawing, cost) = drawn.as_ref().unwrap();
    println!("drawn: {} bytes, {cost}", drawing.len());
    let (pixels, cost) = redrawn.unwrap().unwrap();
    println!("redrawn: {} bytes, {cost}", pixels.len());
}
