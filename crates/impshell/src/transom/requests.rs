use crate::log;
use crate::net::http::{self, Answer};
use crate::net::tls::Stream;
use crate::net::web;
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::{OK, Target};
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

// Reads an answer whole, as far as its request lets it; one that is too large tells by its head alone that the server did what was asked, which is not asked again for that.
pub(super) fn finish(answer: &mut Answer<'_>, request: &Request) -> io::Result<Response> {
    let response = match read_within(answer, request) {
        Ok(body) => Response::new(&answer.head, &body),
        Err(e) if e.kind() == io::ErrorKind::FileTooLarge && request.is_done_by(&answer.head) => {
            log!("transom: {e}: what was asked is done all the same");
            Response::unread(&answer.head)
        }
        Err(e) => return Err(e),
    };
    response.to_log_line().iter().for_each(|line| log!("{line}"));
    Ok(response)
}

fn read_within(answer: &mut Answer<'_>, request: &Request) -> io::Result<Vec<u8>> {
    let too_large = |why| io::Error::new(io::ErrorKind::FileTooLarge, why);
    answer.read_checked(|bytes| request.check_size(bytes).map_err(too_large))
}

/// The connection kept from one request to the next, with the server it reaches: another's never sees a session's token.
pub(super) type Kept = Option<(Target, Stream)>;

/// What came of asking for a picture's file.
pub(super) enum Fetched {
    File(Vec<u8>),
    TooLarge,
    Refused,
}

/// Asks for a picture's file, over the connection kept where it reaches the same server.
pub(super) fn ask_picture(request: &Request, kept: &mut Kept, down: &NetworkDown) -> io::Result<Fetched> {
    let start = Instant::now();
    let mut stream = match kept.take() {
        Some((target, mut stream)) if target.is_same_server(&request.target) => {
            stream.set_fetch_start(start);
            stream
        }
        other => {
            other.into_iter().for_each(|(_, stream)| stream.close());
            web::reach_in_time(&request.target, start, down)?
        }
    };
    let mut answer = send(&mut stream, request)?;
    let is_there = answer.head.status == OK;
    let (fetched, is_reusable) = match read_within(&mut answer, request) {
        Ok(file) if is_there => (Fetched::File(file), answer.is_reusable()),
        Ok(_) => (Fetched::Refused, answer.is_reusable()),
        Err(e) if e.kind() == io::ErrorKind::FileTooLarge => {
            (if is_there { Fetched::TooLarge } else { Fetched::Refused }, false)
        }
        Err(e) => return Err(e),
    };
    if is_reusable {
        *kept = Some((request.target.clone(), stream));
    } else {
        stream.close();
    }
    Ok(fetched)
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
