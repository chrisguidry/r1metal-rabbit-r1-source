//! A recording's words from a speech model at DeepInfra: the request, its answer and the log line.

use super::failure::Failure;
use crate::base::json::{text_at, unescape};
use crate::codec::form::Form;
use crate::codec::http::OK;
use crate::openai::transcript::{FILE_KIND, FILE_NAME, FORM_SLACK, Subject};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The request's body: a form with the model of that name and the recording, an MP4 file of AAC sound.
pub fn request_form(boundary: &str, model: &str, recording: &[u8]) -> Vec<u8> {
    let form = Form::new(boundary, recording.len() + FORM_SLACK).text("model", model);
    form.file("file", FILE_NAME, FILE_KIND, recording).end()
}

/// The words of an answer of that status, none in a recording in which nothing was said; or the failure of one that does not tell them.
pub fn parse_answer(status: u16, body: &[u8]) -> Result<String, Failure> {
    let document = core::str::from_utf8(body).ok().filter(|_| status == OK);
    let words = document.and_then(|document| text_at(document, &["text"])).map(unescape);
    words.map(|words| words.trim().into()).ok_or_else(|| Failure::from_answer(status, body))
}

/// The log line of `bytes` of a recording of `subject`, `seconds` long, written down as `words` in `ms` milliseconds.
pub fn to_log_line(words: &str, bytes: usize, subject: Subject, ms: u128, (seconds, micros): (u64, u64)) -> String {
    format!(
        "deepinfra: {bytes} bytes of {} written down as {} characters in {ms} ms, {seconds} s for {micros} millionths of a dollar",
        subject.to_name(),
        words.chars().count()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::deepinfra::choices::{Choices, Slot};
    use crate::openai::fault::Fault;
    use crate::openai::ledger::{Kind, Ledger};

    #[test]
    fn form_of_a_recording() {
        assert_eq!(
            request_form("XYZ", "example/Ear-1", &[0, 0, 0, 28, 0xFF]),
            b"--XYZ\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nexample/Ear-1\r\n--XYZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"note.m4a\"\r\nContent-Type: audio/mp4\r\n\r\n\x00\x00\x00\x1C\xFF\r\n--XYZ--\r\n"
        );
    }

    #[test]
    fn words_of_an_answer() {
        assert_eq!(parse_answer(200, br#"{"text":" Buy \"milk\".\n","segments":[]}"#), Ok("Buy \"milk\".".into()));
        assert_eq!(parse_answer(200, br#"{"text":""}"#), Ok(String::new()), "nothing was said");
    }

    #[test]
    fn failure_is_never_an_empty_recording() {
        for body in [&b""[..], b"{}", br#"{"text":null}"#, br#"{"text":"half"#, b"<html>", &[0xFF, 0xFE]] {
            assert!(
                matches!(parse_answer(200, body), Err(Failure::Lasting(Fault::Temporary(_)))),
                "{:?}: a note without words is tried again, one with none said is done",
                core::str::from_utf8(body)
            );
        }
        assert!(matches!(parse_answer(500, br#"{"detail":"inference error"}"#), Err(Failure::Passing(_))));
        assert!(matches!(parse_answer(500, br#"{"text":""}"#), Err(Failure::Passing(_))), "whatever its body holds");
    }

    #[test]
    fn seconds_at_the_listed_price() {
        let micros = Choices::default().chosen(Slot::Transcription).price.micros(780);
        let mut ledger = Ledger::default();
        Subject::Note.book(&mut ledger, (2026, 12), 780, micros);
        assert_eq!((micros, ledger.months[0].paid[Kind::Note as usize].micros), (2_597, 2_597));
        assert_eq!(
            to_log_line("Gr\u{FC}n", 9, Subject::Note, 500, (780, micros)),
            "deepinfra: 9 bytes of sound written down as 4 characters in 500 ms, 780 s for 2597 millionths of a dollar"
        );
    }
}
