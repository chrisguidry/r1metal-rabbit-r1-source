use super::super::Account;
use crate::wifi::radio::NetworkDown;
use crate::{log, sys};
use r1_funcore::codec::http::{POST, Target};
use r1_funcore::openai::deepinfra::names::{
    PATIENCE, SLOT, body, entry, is_faithful, meant, parse_answer, to_log_line,
};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::JSON;
use r1_funcore::openai::transcript::Subject;
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

/// The transcript with those of the known names put right that were misheard; as it is where none may be meant, where the model says anything else, and where it takes longer than a transcript waits.
pub(super) fn put_right(
    account: &Account,
    (target, down): (&Target, &NetworkDown),
    (subject, names): (Subject, &[&str]),
    transcript: String,
) -> String {
    put_right_within(PATIENCE, account, (target, down), (subject, names), transcript)
}

fn put_right_within(
    patience: Duration,
    account: &Account,
    (target, down): (&Target, &NetworkDown),
    (subject, names): (Subject, &[&str]),
    transcript: String,
) -> String {
    let start = Instant::now();
    let meant: Vec<String> = meant(&transcript, names).into_iter().map(String::from).collect();
    if meant.is_empty() {
        return transcript;
    }
    let (count, (sender, receiver)) = (meant.len(), sync_channel(1));
    let (account, target, down, words) = (account.clone(), target.clone(), down.clone(), transcript.clone());
    // On a thread of its own, which books the answer though it comes too late.
    let asked = sys::spawn_background("names", move || {
        let names: Vec<&str> = meant.iter().map(String::as_str).collect();
        // Nobody may wait any more.
        let _ = sender.send(ask(&account, (&target, &down), (subject, &names), &words));
    });
    let answer = match asked {
        Ok(()) => receiver
            .recv_timeout(patience.saturating_sub(start.elapsed()))
            .unwrap_or_else(|_| Err(Fault::Temporary("no answer in time".into()))),
        Err(e) => Err(e.into()),
    };
    match answer {
        Ok(answer) => {
            log!("{}", to_log_line(count, answer != transcript, start.elapsed().as_millis()));
            answer
        }
        Err(fault) => {
            log!("deepinfra: names that may have been misheard stand as they were heard: {fault}");
            transcript
        }
    }
}

fn ask(
    account: &Account,
    (target, down): (&Target, &NetworkDown),
    (subject, names): (Subject, &[&str]),
    transcript: &str,
) -> Result<String, Fault> {
    let (key, chosen) = (account.paying_to(KeyKind::DeepInfra)?, account.chosen(SLOT));
    let (status, answer) =
        key.ask((target, down), POST, Some(JSON), body(&chosen, names, transcript).as_bytes(), |_| {})?;
    let (text, cost) = parse_answer(&chosen, status, &answer);
    if let Some(cost) = cost {
        account.add(|ledger, year, month| cost.book(ledger, year, month, entry(subject)));
    }
    let text = text.ok_or_else(|| Fault::Temporary(format!("status {status}, no transcript in the answer")))?;
    if is_faithful(transcript, &text, names) {
        Ok(text)
    } else {
        Err(Fault::Refused("the model changed more than names".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::failure::tests::{account, answer, ledger};
    use super::*;
    use crate::net::served::{listen, serve_answers};
    use crate::wifi::radio::tests::up;
    use r1_funcore::openai::account::Terms;

    const PATH: &str = "/v1/responses";
    const TOLD: (Subject, &[&str]) = (Subject::Message, &["Siobhan", "Anna"]);

    fn said(text: &str) -> Vec<u8> {
        let body = format!(
            r#"{{"status":"completed","output":[{{"type":"message","content":[{{"type":"output_text","text":"Shivan: no word: name\n===\n{text}"}}]}}],"usage":{{"input_tokens":1000,"output_tokens":100}}}}"#
        );
        answer("200 OK", body.as_bytes())
    }

    fn put_right_by(account: &Account, answer: Vec<u8>) -> String {
        let (target, requests) = serve_answers(PATH, vec![answer]);
        let words = put_right(account, (&target, &up()), TOLD, "Tell Shivan to come.".into());
        assert_eq!(requests.recv().unwrap().len(), 1);
        words
    }

    #[test]
    fn misheard_name_put_right_and_booked() {
        let (account, root) = account("names");
        assert_eq!(put_right_by(&account, said("Tell Siobhan to come.")), "Tell Siobhan to come.");
        let expected = ledger(|ledger, year, month| ledger.add(year, month, entry(Subject::Message), 127));
        assert_eq!(account.ledger().unwrap(), expected, "beside the message, which it counts none of");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn transcript_stands_by_any_other_answer() {
        let (account, root) = account("names_refused");
        for reply in [
            said("Siobhan is told."),
            said("Tell Siobhan to go."),
            answer("500 Internal Server Error", b"{}"),
            answer("200 OK", b"{"),
        ] {
            assert_eq!(put_right_by(&account, reply), "Tell Shivan to come.");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nothing_asked_without_a_name_to_put_right() {
        let (account, root) = account("names_unasked");
        let (target, listener) = listen(PATH);
        listener.set_nonblocking(true).unwrap();
        let words = |names: &[&str], transcript: &str| {
            put_right(&account, (&target, &up()), (Subject::Message, names), transcript.into())
        };
        assert_eq!(words(&[], "Tell Shivan to come."), "Tell Shivan to come.");
        assert_eq!(words(TOLD.1, "What is the weather?"), "What is the weather?");
        assert!(listener.accept().is_err(), "nobody called");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nothing_waited_for_past_the_patience_or_the_limit() {
        let (account, root) = account("names_late");
        let (target, _listener) = listen(PATH);
        let (start, patience) = (Instant::now(), Duration::from_millis(50));
        let words = put_right_within(patience, &account, (&target, &up()), TOLD, "Tell Shivan to come.".into());
        assert_eq!(words, "Tell Shivan to come.");
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        account.set_terms(Terms { limit: Some(0), ..Terms::default() });
        let (target, _) = listen(PATH);
        assert_eq!(put_right(&account, (&target, &up()), TOLD, "Tell Shivan to come.".into()), "Tell Shivan to come.");
        std::fs::remove_dir_all(root).unwrap();
    }
}
