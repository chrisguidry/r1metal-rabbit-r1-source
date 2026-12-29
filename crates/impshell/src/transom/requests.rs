use super::pictures;
use crate::log;
use crate::net::http::{self, Answer};
use crate::net::tls::Stream;
use crate::net::web;
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::OK;
use r1_funcore::domain::transom::pictures::Outcome;
use r1_funcore::domain::transom::service::{Request, Response};
use r1_funcore::net::tls::Purpose;
use std::io;
use std::time::Instant;

pub(super) fn reach(request: &Request, down: &NetworkDown) -> io::Result<Stream> {
    web::reach(&request.target, Purpose::Http, down)
}

// Sends a request and reads the head of its answer.
pub(super) fn send<'a>(stream: &'a mut Stream, request: &Request) -> io::Result<Answer<'a>> {
    http::send(stream, request.method, &request.target, &request.headers(), &request.body)?;
    http::answer(stream, request.method)
}

// Reads an answer whole, as far as its request lets it.
pub(super) fn finish(answer: &mut Answer<'_>, request: &Request) -> io::Result<Response> {
    let body = answer.read_checked(|bytes| request.check_size(bytes).map_err(io::Error::other))?;
    let response = Response::new(&answer.head, &body);
    response.to_log_line().iter().for_each(|line| log!("{line}"));
    Ok(response)
}

/// Asks for a picture, over the connection kept from the one before where there is one, and draws it.
pub(super) fn ask_picture(request: &Request, kept: &mut Option<Stream>, down: &NetworkDown) -> io::Result<Outcome> {
    let start = Instant::now();
    let mut stream = match kept.take() {
        Some(mut stream) => {
            stream.set_fetch_start(start);
            stream
        }
        None => web::reach_in_time(&request.target, start, down)?,
    };
    let mut answer = send(&mut stream, request)?;
    let is_there = answer.head.status == OK;
    let check = |bytes| request.check_size(bytes).map_err(|_| io::Error::from(io::ErrorKind::FileTooLarge));
    let (outcome, is_reusable) = match answer.read_checked(check) {
        Ok(file) if is_there => (Outcome::Read(pictures::draw(&file)), answer.is_reusable()),
        Ok(_) => (Outcome::Refused, answer.is_reusable()),
        Err(e) if e.kind() == io::ErrorKind::FileTooLarge => (Outcome::Read(None), false),
        Err(e) => return Err(e),
    };
    if is_reusable {
        *kept = Some(stream);
    } else {
        stream.close();
    }
    Ok(outcome)
}

/// Asks the requests one behind the other, over one connection where the server keeps it, up to the first whose answer says that the others come to nothing. All of it, the connecting too, is given the time of one fetch from `start` on.
pub(super) fn ask_all(requests: &[Request], start: Instant, down: &NetworkDown) -> io::Result<Vec<Response>> {
    let (mut kept, mut responses) = (None, Vec::new());
    for request in requests {
        let mut stream = match kept.take() {
            Some(stream) => stream,
            None => web::reach_in_time(&request.target, start, down)?,
        };
        let mut answer = send(&mut stream, request)?;
        let response = finish(&mut answer, request)?;
        let (is_reusable, goes_on) = (answer.is_reusable(), response.goes_on());
        responses.push(response);
        if is_reusable && goes_on {
            kept = Some(stream);
        } else {
            stream.close();
        }
        if !goes_on {
            break;
        }
    }
    if let Some(stream) = kept {
        stream.close();
    }
    Ok(responses)
}
