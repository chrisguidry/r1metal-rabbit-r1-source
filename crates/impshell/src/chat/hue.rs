use crate::log;
use crate::net::tls::Stream;
use crate::net::{http, names, web};
use crate::storage::Data;
use crate::wifi::radio::NetworkDown;
use r1_funcore::domain::hue::{self, Call, Errand, Outcome, Request, Step};
use r1_funcore::net::tls::{Purpose, common_name};
use std::io;
use std::time::Instant;

// Asks one request over the bridge's connection: its status, its body under a fetch's limits, and whether the connection carries the next.
fn ask(stream: &mut Stream, request: &Request) -> io::Result<Outcome> {
    let start = Instant::now();
    stream.set_fetch_start(start);
    http::send(stream, request.method, &request.target, &request.headers(), &request.body)?;
    let mut answer = http::answer(stream, request.method)?;
    let body = answer.read_document(start)?;
    Ok(Outcome::Answered { status: answer.head.status, body, is_reusable: answer.is_reusable() })
}

fn failed(effect: &str, e: &io::Error) -> Outcome {
    log!("hue: {effect}: {e}");
    Outcome::Failed(e.to_string())
}

// Runs the errand of a call to the Hue bridge, over the turn's stay, and returns the model's answer.
pub(super) fn run(data: &Data, call: Call, down: &NetworkDown) -> String {
    let kept = data.text(hue::DIRECTORY, hue::FILE).inspect_err(|e| log!("hue: the bridge's file cannot be read: {e}"));
    let mut errand = Errand::new(call, kept.ok().flatten().as_deref());
    let (mut stream, mut outcome): (Option<Stream>, Option<Outcome>) = (None, None);
    loop {
        outcome = Some(match errand.next(outcome.take()) {
            Step::Find(question) => match names::browse(&question, hue::is_answer, down) {
                Ok(senders) => Outcome::Found(senders),
                Err(e) => failed("seeking bridges", &e),
            },
            Step::Reach(address, target) => {
                if let Some(old) = stream.take() {
                    old.close();
                }
                match web::connect(&target, &[address], Purpose::Hue, Instant::now(), down) {
                    Ok(reached) => {
                        let name = reached.peer_certificate().and_then(common_name).map(String::from);
                        stream = Some(reached);
                        Outcome::Reached(name)
                    }
                    Err(e) => failed(&format!("reaching {}", target.host), &e),
                }
            }
            Step::Ask(request) => match stream.as_mut().map(|stream| ask(stream, &request)) {
                Some(Ok(answered)) => answered,
                Some(Err(e)) => failed(&format!("asking {request:?}"), &e),
                None => failed("asking", &io::Error::from(io::ErrorKind::NotConnected)),
            },
            Step::Keep { text, line } => match data.put(hue::DIRECTORY, hue::FILE, text.as_bytes()) {
                Ok(()) => {
                    log!("{line}");
                    Outcome::Done
                }
                Err(e) => failed("keeping the bridge", &e),
            },
            Step::Forget(line) => match data.remove(hue::DIRECTORY, hue::FILE) {
                Ok(()) => {
                    log!("{line}");
                    Outcome::Done
                }
                Err(e) => failed("forgetting the bridge", &e),
            },
            Step::Answer(answer) => {
                if let Some(stream) = stream.take() {
                    stream.close();
                }
                return answer;
            }
        });
    }
}
