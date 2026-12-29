use super::super::{Account, boundary};
use super::names;
use crate::log;
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::form;
use r1_funcore::codec::http::{POST, Target};
use r1_funcore::openai::deepinfra::choices::Slot;
use r1_funcore::openai::deepinfra::failure::Chances;
use r1_funcore::openai::deepinfra::names::known;
use r1_funcore::openai::deepinfra::transcript::{parse_answer, request_form, to_log_line};
use r1_funcore::openai::deepinfra::{ADDRESS_RESPONSES, ADDRESS_TRANSCRIPTIONS};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::parse_target;
use r1_funcore::openai::transcript::Subject;
use std::time::Instant;

/// Has a recording of `seconds` written down by the owner's model, once more where the service fails by itself, and books it as its subject's by its seconds; the names the prompt or the keywords hold are then put right where they were misheard, where the owner has it so. `on_words` gets the words, which come all at once.
pub fn transcribe(
    account: &Account,
    down: &NetworkDown,
    sound: (&[u8], u64),
    told: (Subject, &str, &[String]),
    on_words: Option<&mut dyn FnMut(&str)>,
) -> Result<String, Fault> {
    let targets = [parse_target(ADDRESS_TRANSCRIPTIONS)?, parse_target(ADDRESS_RESPONSES)?];
    let words = write_down(account, (&targets, down), sound, told)?;
    if let Some(on_words) = on_words {
        on_words(&words);
    }
    Ok(words)
}

fn write_down(
    account: &Account,
    ([speech, text], down): (&[Target; 2], &NetworkDown),
    sound: (&[u8], u64),
    (subject, prompt, keywords): (Subject, &str, &[String]),
) -> Result<String, Fault> {
    let words = transcribe_at(account, (speech, down), sound, subject)?;
    if !account.puts_names_right() {
        return Ok(words);
    }
    Ok(names::put_right(account, (text, down), (subject, &known(subject, prompt, keywords)), words))
}

fn transcribe_at(
    account: &Account,
    (target, down): (&Target, &NetworkDown),
    (recording, seconds): (&[u8], u64),
    subject: Subject,
) -> Result<String, Fault> {
    let (boundary, start, mut chances) = (boundary()?, Instant::now(), Chances::new(Slot::Transcription));
    let kind = form::content_type(&boundary);
    let (words, chosen) = loop {
        let (key, chosen) = (account.paying_to(KeyKind::DeepInfra)?, account.chosen(Slot::Transcription));
        let form = request_form(&boundary, &chosen.name, recording);
        let (status, answer) = key.ask((target, down), POST, Some(&kind), &form, |_| {})?;
        match parse_answer(status, &answer) {
            Ok(words) => break (words, chosen),
            Err(failure) => account.go_on((Slot::Transcription, &chosen), &mut chances, failure)?,
        }
    };
    // What was written down was paid for, whatever becomes of it here.
    let micros = chosen.price.micros(seconds);
    account.add(|ledger, year, month| {
        subject.book(ledger, (year, month), seconds, micros);
        true
    });
    log!("{}", to_log_line(&words, recording.len(), subject, start.elapsed().as_millis(), (seconds, micros)));
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::super::failure::tests::{account, answer, choose, inference_error, ledger, no_model};
    use super::*;
    use crate::net::served::serve_answers;
    use crate::wifi::radio::tests::up;
    use r1_funcore::openai::account::Terms;
    use r1_funcore::openai::provider::Provider;
    use std::time::Duration;

    const PATH: &str = "/v1/audio/transcriptions";

    fn write(account: &Account, target: &Target) -> Result<String, Fault> {
        transcribe_at(account, (target, &up()), (b"sound", 600), Subject::Note)
    }

    #[test]
    fn whole_text_at_once() {
        let (account, root) = account("transcript");
        let (target, requests) = serve_answers(PATH, vec![answer("200 OK", br#"{"text":" Buy milk. "}"#)]);
        assert_eq!(write(&account, &target), Ok("Buy milk.".into()));
        let requests = requests.recv().unwrap();
        assert!(
            requests[0].1.contains("\r\nAuthorization: Bearer Fake0Fake0Fake0Fake0Fake0Fake0Fa\r\n")
                && String::from_utf8_lossy(&requests[0].2).contains("Qwen/Qwen3-ASR-0.6B")
        );
        let expected = ledger(|ledger, year, month| Subject::Note.book(ledger, (year, month), 600, 1_998));
        assert_eq!(account.ledger().unwrap(), expected, "ten minutes at the listed price");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_put_right_where_the_owner_has_it_so() {
        let (account, root) = account("transcript_names");
        for puts_names_right in [false, true] {
            account.set_terms(Terms { provider: Provider::DeepInfra, puts_names_right, ..Terms::default() });
            let (speech, _requests) = serve_answers(PATH, vec![answer("200 OK", br#"{"text":"Ask Shivan."}"#)]);
            let (text, asked) = serve_answers("/v1/responses", vec![inference_error()]);
            let told = (Subject::Message, "", &[String::from("Siobhan")][..]);
            let words = write_down(&account, (&[speech, text], &up()), (b"sound", 2), told);
            assert_eq!(words.as_deref(), Ok("Ask Shivan."), "a failure leaves them as they were heard");
            let has_asked = asked.recv_timeout(Duration::from_millis(300)).is_ok();
            assert_eq!(has_asked, puts_names_right, "a message waits for nothing the owner did not ask for");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inference_error_asked_once_more() {
        let (account, root) = account("transcript_again");
        let good = answer("200 OK", br#"{"text":"Buy milk."}"#);
        let (target, requests) = serve_answers(PATH, vec![inference_error(), good.clone()]);
        assert_eq!(write(&account, &target), Ok("Buy milk.".into()));
        assert_eq!(requests.recv().unwrap().len(), 2);
        let (target, requests) = serve_answers(PATH, vec![inference_error(), inference_error(), good.clone()]);
        assert!(matches!(write(&account, &target), Err(Fault::Temporary(_))), "the second stands");
        assert!(requests.try_recv().is_err(), "and nothing more is asked");
        choose(&account, Slot::Transcription, "example/Ear-1");
        let (target, requests) = serve_answers(PATH, vec![no_model(), inference_error(), good]);
        assert_eq!(write(&account, &target), Ok("Buy milk.".into()), "a model that is gone has a chance of its own");
        let standard = account.chosen(Slot::Transcription).name;
        let requests = requests.recv().unwrap();
        let names = |at: usize, name: &str| String::from_utf8_lossy(&requests[at].2).contains(name);
        assert!(names(0, "example/Ear-1") && names(1, &standard) && names(2, &standard));
        assert!(account.take_withdrawn().is_some());
        let expected = ledger(|ledger, year, month| {
            (0..2).for_each(|_| Subject::Note.book(ledger, (year, month), 600, 1_998));
        });
        assert_eq!(account.ledger().unwrap(), expected, "what failed cost nothing");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_that_is_gone_asked_once() {
        let (account, root) = account("transcript_gone");
        for _ in 0..2 {
            let (target, requests) = serve_answers(PATH, vec![no_model()]);
            let words = write(&account, &target);
            assert!(
                matches!(&words, Err(Fault::Refused(reason)) if reason.contains("404")),
                "{words:?}: it stays to do"
            );
            assert_eq!((requests.recv().unwrap().len(), account.take_withdrawn()), (1, None));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_transcription_has_no_words() {
        let (account, root) = account("transcript_failed");
        for (status, body) in [
            ("200 OK", &b"{}"[..]),
            ("200 OK", br#"{"text":"half"#),
            ("400 Bad Request", br#"{"detail":"no sound"}"#),
            ("401 Unauthorized", br#"{"detail":"User is not authorized to access this resource"}"#),
            ("402 Payment Required", br#"{"detail":"No balance"}"#),
            ("429 Too Many Requests", br#"{"text":""}"#),
        ] {
            let (target, _requests) = serve_answers(PATH, vec![answer(status, body)]);
            assert!(write(&account, &target).is_err(), "{status}: the note stays to be written");
        }
        let cut = b"HTTP/1.1 200 OK\r\nContent-Length: 90\r\nConnection: close\r\n\r\n{\"text\":\"\"}".to_vec();
        let (target, _requests) = serve_answers(PATH, vec![cut]);
        assert!(
            matches!(write(&account, &target), Err(Fault::Temporary(_))),
            "nor is an answer cut short an empty one"
        );
        assert_eq!(account.ledger().unwrap(), ledger(|_, _, _| {}));
        account.set_terms(Terms { limit: Some(0), ..Terms::default() });
        assert_eq!(write(&account, &target), Err(Fault::Limit), "at the month's limit nothing is asked");
        std::fs::remove_dir_all(root).unwrap();
    }
}
