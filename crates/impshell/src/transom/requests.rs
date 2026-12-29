use crate::log;
use crate::net::http::{self, Answer};
use crate::net::tls::Stream;
use crate::net::web;
use crate::wifi::radio::NetworkDown;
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

/// Asks the requests one behind the other, over one connection where the server keeps it, up to the first whose answer says that the others come to nothing; a server that is slow is given up in the time of one fetch.
pub(super) fn ask_all(requests: &[Request], down: &NetworkDown) -> io::Result<Vec<Response>> {
    let (start, mut kept, mut responses) = (Instant::now(), None, Vec::new());
    for request in requests {
        let mut stream = match kept.take() {
            Some(stream) => stream,
            None => reach(request, down)?,
        };
        stream.set_fetch_start(start);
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
