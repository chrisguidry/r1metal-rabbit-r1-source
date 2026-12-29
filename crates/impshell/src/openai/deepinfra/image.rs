use super::super::Account;
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::{POST, Target};
use r1_funcore::openai::deepinfra::choices::Slot;
use r1_funcore::openai::deepinfra::failure::Chances;
use r1_funcore::openai::deepinfra::image::{Error, address, entry, parse_answer, to_cost_text};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::image::Subject;
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::{Step, parse_target};

/// Asks the owner's model for a picture of `subject`, by the body of that `kind` that `to_body` makes for its name, telling `on_step` how far the request has got, and books it at its flat price; returns the JPEG picture and its cost for the log.
pub fn ask(
    account: &Account,
    down: &NetworkDown,
    subject: Subject,
    body: (&str, impl Fn(&str) -> Vec<u8>),
    on_step: impl FnMut(Step),
) -> Result<(Vec<u8>, String), Fault> {
    ask_at(account, (&parse_target(address(subject))?, down), subject, body, on_step)
}

fn ask_at(
    account: &Account,
    (target, down): (&Target, &NetworkDown),
    subject: Subject,
    (kind, to_body): (&str, impl Fn(&str) -> Vec<u8>),
    mut on_step: impl FnMut(Step),
) -> Result<(Vec<u8>, String), Fault> {
    let mut chances = Chances::new(Slot::Picture);
    loop {
        let (key, chosen) = (account.paying_to(KeyKind::DeepInfra)?, account.chosen(Slot::Picture));
        let (status, answer) = key.ask((target, down), POST, Some(kind), &to_body(&chosen.name), &mut on_step)?;
        let picture = match parse_answer(status, &answer) {
            Ok(picture) => Ok(picture),
            Err(Error::Unshown(reason)) => Err(Fault::Refused(reason)),
            Err(Error::Failed(failure)) => {
                account.go_on((Slot::Picture, &chosen), &mut chances, failure)?;
                continue;
            }
        };
        // What was drawn was paid for, whether it can be shown or not.
        let micros = chosen.price.micros(1);
        account.add(|ledger, year, month| {
            ledger.add(year, month, entry(subject), micros);
            true
        });
        return Ok((picture?, to_cost_text(micros)));
    }
}

#[cfg(test)]
mod tests {
    use super::super::failure::tests::{account, answer, choose, inference_error, ledger, no_model};
    use super::*;
    use crate::net::served::{Request as Served, serve_answers};
    use crate::wifi::radio::tests::up;
    use r1_funcore::base::code::base64;
    use r1_funcore::openai::request::JSON;
    use std::sync::mpsc::Receiver;

    type Drawn = Result<(Vec<u8>, String), Fault>;

    const JPEG: &[u8] = include_bytes!("../../../../funcore/assets/jpeg/colours_420.jpg");

    fn picture(file: &[u8]) -> Vec<u8> {
        answer("200 OK", format!("{{\"data\":[{{\"b64_json\":\"{}\"}}]}}", base64(file)).as_bytes())
    }

    // Asks for a picture by the name of the model alone.
    fn draw(account: &Account, subject: Subject, answers: Vec<Vec<u8>>) -> (Drawn, Receiver<Vec<Served>>) {
        let (target, requests) = serve_answers("/v1/images", answers);
        let to_body = |model: &str| model.as_bytes().to_vec();
        (ask_at(account, (&target, &up()), subject, (JSON, to_body), |_| {}), requests)
    }

    fn models_asked(requests: &Receiver<Vec<Served>>) -> Vec<String> {
        requests.recv().unwrap().into_iter().map(|(_, _, body)| String::from_utf8(body).unwrap()).collect()
    }

    #[test]
    fn picture_booked_at_its_price() {
        let (account, root) = account("image");
        let standard = account.chosen(Slot::Picture).name;
        for subject in [Subject::Photo, Subject::Drawing] {
            choose(&account, Slot::Picture, "example/Brush-1");
            let (drawn, requests) = draw(&account, subject, vec![inference_error(), no_model(), picture(JPEG)]);
            assert_eq!(drawn, Ok((JPEG.to_vec(), "$0.02 at the listed price".into())), "past two failures");
            assert_eq!(
                models_asked(&requests),
                ["example/Brush-1", "example/Brush-1", standard.as_str()],
                "the same once more, and the default in the place of one that is gone"
            );
            assert_eq!(account.take_withdrawn(), Some((Slot::Picture, "example/Brush-1".into())));
        }
        let (unshown, _) = draw(&account, Subject::Photo, vec![picture(b"\x89PNG\r\n\x1a\n")]);
        assert!(matches!(unshown, Err(Fault::Refused(_))));
        let expected = ledger(|ledger, year, month| {
            for subject in [Subject::Photo, Subject::Drawing, Subject::Photo] {
                ledger.add(year, month, entry(subject), 15_000);
            }
        });
        assert_eq!(account.ledger().unwrap(), expected, "one that cannot be shown was drawn all the same");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_picture_costs_nothing() {
        let (account, root) = account("image_failed");
        let (result, _) = draw(&account, Subject::Photo, vec![inference_error(), inference_error()]);
        assert!(matches!(result, Err(Fault::Temporary(_))));
        let blocked = answer("400 Bad Request", br#"{"error":{"code":"x","message":"No."}}"#);
        assert!(matches!(draw(&account, Subject::Drawing, vec![blocked]).0, Err(Fault::Temporary(_))));
        let standard = account.chosen(Slot::Picture).name;
        let (result, requests) = draw(&account, Subject::Photo, vec![no_model()]);
        assert!(matches!(&result, Err(Fault::Temporary(reason)) if reason.contains("404")), "{result:?}: it waits");
        assert_eq!(models_asked(&requests), [standard.as_str()], "nothing stands in for the default");
        assert_eq!(account.take_withdrawn(), None);
        choose(&account, Slot::Picture, "example/Brush-1");
        let (result, requests) = draw(&account, Subject::Photo, vec![no_model(), no_model()]);
        assert!(matches!(result, Err(Fault::Temporary(_))), "both are gone, and the photo waits");
        assert_eq!(models_asked(&requests), ["example/Brush-1", standard.as_str()]);
        assert_eq!(account.ledger().unwrap(), ledger(|_, _, _| {}));
        std::fs::remove_dir_all(root).unwrap();
    }
}
