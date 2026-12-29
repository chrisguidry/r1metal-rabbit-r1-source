use super::{Account, boundary};
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::form;
use r1_funcore::codec::http::POST;
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::image::{self, Subject};
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::{JSON, Step, parse_target};

// Asks the image model for a picture of `subject` in the stay `down`, telling `on_step` how far the request has got, and books what the service counted; returns the JPEG picture and its cost for the log. Refused where asking again would come to the same at the same price.
fn ask(
    account: &Account,
    down: &NetworkDown,
    subject: Subject,
    (kind, body): (&str, &[u8]),
    on_step: impl FnMut(Step),
) -> Result<(Vec<u8>, String), Fault> {
    let (key, target) = (account.paying_to(KeyKind::OpenAi)?, parse_target(subject.address())?);
    let (status, answer) = key.ask((&target, down), POST, Some(kind), body, on_step)?;
    match image::parse_answer(&answer) {
        Ok(image) => {
            // What was drawn was paid for, whatever becomes of it here.
            account.add(|ledger, year, month| subject.book(ledger, (year, month), image.usage, true));
            Ok((image.picture, image.usage.to_log_line()))
        }
        Err(error) => Err(error.to_fault(status, &book_failed(account, subject, &answer))),
    }
}

fn book_failed(account: &Account, subject: Subject, answer: &[u8]) -> String {
    let usage = image::paid_usage(answer);
    account.add(|ledger, year, month| subject.book(ledger, (year, month), usage, false));
    usage.to_paid_text()
}

/// Has the image model redraw a JPEG photo in the stay `down`, telling `on_step` how far the request has got; returns the picture and its cost for the log.
pub fn redraw(
    account: &Account,
    down: &NetworkDown,
    photo: &[u8],
    on_step: impl FnMut(Step),
) -> Result<(Vec<u8>, String), Fault> {
    let boundary = boundary()?;
    let form = (form::content_type(&boundary), image::request_form(&boundary, photo));
    ask(account, down, Subject::Photo, (&form.0, &form.1), on_step)
}

/// Has the image model draw a picture of `prompt` in the stay `down`; returns the picture and its cost for the log.
pub fn draw(account: &Account, down: &NetworkDown, prompt: &str) -> Result<(Vec<u8>, String), Fault> {
    ask(account, down, Subject::Drawing, (JSON, image::drawing_request(prompt).as_bytes()), |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_picture_booked_as_counted() {
        let account = crate::openai::tests::unusable();
        for subject in [Subject::Photo, Subject::Drawing] {
            assert_eq!(
                book_failed(&account, subject, b"{}"),
                "$0.00 paid",
                "an answer that counts nothing cost nothing"
            );
        }
        let down = crate::wifi::radio::tests::up();
        assert!(matches!(redraw(&account, &down, b"photo", |_| {}), Err(Fault::Temporary(_))), "nothing without a key");
        assert!(matches!(draw(&account, &down, "A knot."), Err(Fault::Temporary(_))), "nor a picture of words");
    }
}
