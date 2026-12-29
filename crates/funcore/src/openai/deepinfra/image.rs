//! A picture of an image model at DeepInfra, drawn of words or a photo redrawn: the request, its answer and what it costs.

use super::failure::Failure;
use super::{ADDRESS_DRAWINGS, ADDRESS_REDRAWINGS};
use crate::base::code::unbase64;
use crate::base::json::{escape, text_at};
use crate::codec::form::Form;
use crate::codec::http::OK;
use crate::codec::jpeg::Jpeg;
use crate::openai::fault::Fault;
use crate::openai::image::{FORM_SLACK, PROMPT, Subject};
use crate::openai::ledger::{Entry, Kind};
use crate::openai::models::image::SIDE;
use crate::openai::money::dollars;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const ENCODING: &str = "b64_json";

/// Where a picture is asked for.
pub const fn address(subject: Subject) -> &'static str {
    match subject {
        Subject::Photo => ADDRESS_REDRAWINGS,
        Subject::Drawing => ADDRESS_DRAWINGS,
    }
}

/// What the ledger books a picture as.
pub const fn entry(subject: Subject) -> Entry {
    match subject {
        Subject::Photo => Entry::one(Kind::Picture),
        Subject::Drawing => Entry::one(Kind::Drawing),
    }
}

/// The body of the request that has the model of that name draw a picture of `prompt`.
pub fn drawing_body(model: &str, prompt: &str) -> String {
    format!(
        "{{\"model\":\"{}\",\"prompt\":\"{}\",\"size\":\"{SIDE}x{SIDE}\",\"n\":1,\"response_format\":\"{ENCODING}\"}}",
        escape(model),
        escape(prompt)
    )
}

/// The body of the request that has the model of that name redraw a JPEG photo: a form.
pub fn redrawing_form(boundary: &str, model: &str, photo: &[u8]) -> Vec<u8> {
    let size = format!("{SIDE}x{SIDE}");
    let parts = [("model", model), ("prompt", PROMPT), ("size", &size), ("response_format", ENCODING)];
    let form = Form::new(boundary, photo.len() + PROMPT.len() + FORM_SLACK);
    let form = parts.into_iter().fold(form, |form, (name, value)| form.text(name, value));
    form.file("image", "photo.jpg", "image/jpeg", photo).end()
}

/// Why an answer holds no picture to keep.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Error {
    // The service made none, which costs nothing.
    Failed(Failure),
    // It made one, at its price, that the gallery cannot show.
    Unshown(String),
}

/// The JPEG picture of an answer of that status, of whatever size the model draws.
pub fn parse_answer(status: u16, body: &[u8]) -> Result<Vec<u8>, Error> {
    let document = core::str::from_utf8(body).ok().filter(|_| status == OK);
    let picture = document.and_then(|document| text_at(document, &["data", ENCODING])).and_then(unbase64);
    let picture = picture.filter(|file| !file.is_empty()).ok_or_else(|| Error::Failed(to_failure(status, body)))?;
    match Jpeg::read(&picture) {
        Ok(_) => Ok(picture),
        Err(error) => Err(Error::Unshown(format!("a picture the gallery cannot show: {error}"))),
    }
}

// An answer that is good and holds no picture would come again as it is. A refusal is never final: a key, a balance or a model the owner sees to must not cost a photo its turn.
fn to_failure(status: u16, body: &[u8]) -> Failure {
    match Failure::from_answer(status, body) {
        Failure::Lasting(_) if status == OK => {
            Failure::Lasting(Fault::Refused(format!("status {status}, no picture in the answer")))
        }
        Failure::Lasting(Fault::Refused(reason)) => Failure::Lasting(Fault::Temporary(reason)),
        Failure::Gone(Fault::Refused(reason)) => Failure::Gone(Fault::Temporary(reason)),
        failure => failure,
    }
}

/// The log text of a picture's cost.
pub fn to_cost_text(micros: u64) -> String {
    format!("{} at the listed price", dollars(micros))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::code::base64;
    use crate::openai::deepinfra::choices::{Choices, Slot};
    use crate::openai::ledger::Ledger;

    const JPEG: &[u8] = include_bytes!("../../../assets/jpeg/colours_420.jpg");
    const PROGRESSIVE: &[u8] = include_bytes!("../../../assets/jpeg/progressive.jpg");

    fn answer(picture: &[u8]) -> Vec<u8> {
        format!("{{\"created\":1,\"data\":[{{\"b64_json\":\"{}\",\"url\":null}}]}}", base64(picture)).into_bytes()
    }

    #[test]
    fn drawing_request() {
        assert_eq!(
            drawing_body("example/Brush-1", "A \"knot\",\nstep by step."),
            "{\"model\":\"example/Brush-1\",\"prompt\":\"A \\\"knot\\\",\\nstep by step.\",\"size\":\"1024x1024\",\"n\":1,\"response_format\":\"b64_json\"}"
        );
        assert!(address(Subject::Drawing).ends_with("/images/generations"));
    }

    #[test]
    fn form_of_a_redrawing() {
        let form = redrawing_form("XYZ", "example/Brush-1", &[0xFF, 0xD8, 1, 0xFF, 0xD9]);
        let text = String::from_utf8_lossy(&form);
        for part in [
            "name=\"model\"\r\n\r\nexample/Brush-1\r\n",
            "name=\"prompt\"\r\n\r\nTurn this photograph into",
            "name=\"size\"\r\n\r\n1024x1024\r\n",
            "name=\"response_format\"\r\n\r\nb64_json\r\n",
        ] {
            assert!(text.contains(part), "{part:?}");
        }
        assert!(form.ends_with(
            b"name=\"image\"; filename=\"photo.jpg\"\r\nContent-Type: image/jpeg\r\n\r\n\xFF\xD8\x01\xFF\xD9\r\n--XYZ--\r\n"
        ));
        assert!(address(Subject::Photo).ends_with("/images/edits"));
    }

    #[test]
    fn jpeg_of_any_size_taken() {
        let picture = Jpeg::read(JPEG).unwrap();
        assert_ne!(picture.upright_size(), (SIDE, SIDE));
        assert_eq!(parse_answer(200, &answer(JPEG)), Ok(JPEG.to_vec()));
    }

    #[test]
    fn png_answer_refused() {
        for picture in [b"\x89PNG\r\n\x1a\n", PROGRESSIVE] {
            assert!(
                matches!(parse_answer(200, &answer(picture)), Err(Error::Unshown(reason)) if reason.starts_with("a picture the gallery cannot show")),
            );
        }
    }

    #[test]
    fn refusal_keeps_the_photo_waiting() {
        let failure = |status, body: &[u8]| match parse_answer(status, body) {
            Err(Error::Failed(failure)) => failure,
            other => panic!("{other:?}"),
        };
        assert!(matches!(failure(500, br#"{"detail":"inference error"}"#), Failure::Passing(Fault::Temporary(_))));
        for status in [400, 401, 402, 422, 429] {
            let refusal = br#"{"error":{"code":"x","message":"No."}}"#;
            assert!(matches!(failure(status, refusal), Failure::Lasting(Fault::Temporary(_))), "{status}");
        }
        let gone = br#"{"error":{"code":"model_not_found","message":"No."}}"#;
        assert!(
            matches!(failure(404, gone), Failure::Gone(Fault::Temporary(_))),
            "nor does a model that is gone end it"
        );
        for body in [&b"{\"data\":[]}"[..], &answer(b"")] {
            assert!(
                matches!(failure(200, body), Failure::Lasting(Fault::Refused(_))),
                "asked again it would be the same"
            );
        }
    }

    #[test]
    fn picture_at_its_flat_price() {
        let micros = Choices::default().chosen(Slot::Picture).price.micros(1);
        let mut ledger = Ledger::default();
        for subject in [Subject::Photo, Subject::Drawing] {
            ledger.add(2026, 12, entry(subject), micros);
        }
        let paid = |kind: Kind| ledger.months[0].paid[kind as usize];
        assert_eq!(
            [paid(Kind::Picture), paid(Kind::Drawing)].map(|paid| (paid.count, paid.micros)),
            [(1, 15_000), (1, 15_000)]
        );
        assert_eq!(to_cost_text(micros), "$0.02 at the listed price");
    }
}
