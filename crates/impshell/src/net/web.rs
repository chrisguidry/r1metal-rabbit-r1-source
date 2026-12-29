use crate::log;
use crate::net::dial;
use crate::net::http::{Answer, ask};
use crate::net::names;
use crate::net::tls::Stream;
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::{GET, Head, Target};
use r1_funcore::net::fetch::{Fetched, ResponseKind};
use r1_funcore::net::tls::Purpose;
use r1_funcore::net::to_web_line;
use r1_funcore::signal::hosts::{NO_URL, Request};
use std::error::Error;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Instant;

/// Resolves the target's host, connects to the first address that answers and does the TLS handshake of `purpose`; `down` ends it.
pub fn reach(target: &Target, purpose: Purpose, down: &NetworkDown) -> io::Result<Stream> {
    let start = Instant::now();
    let addresses = names::resolve_all(&[&target.host], down).swap_remove(0)?;
    connect(target, &addresses, purpose, start, down)
}

/// Connects to the first of the target's `addresses` that answers, in the order to try them, and does the TLS handshake of `purpose`; the log tells its times from `start`.
pub fn connect(
    target: &Target,
    addresses: &[IpAddr],
    purpose: Purpose,
    start: Instant,
    down: &NetworkDown,
) -> io::Result<Stream> {
    let addresses: Vec<SocketAddr> = addresses.iter().map(|address| SocketAddr::new(*address, target.port)).collect();
    let name_time = start.elapsed();
    let (stream, peer, connect_time) = Stream::reach(&addresses, &target.host, purpose, start, down)?;
    let (tls, tls_ms) = (stream.to_log_text(), start.elapsed().as_millis());
    log!("{}", to_web_line(&target.host, name_time.as_millis(), &peer, connect_time.as_millis(), &tls, tls_ms));
    Ok(stream)
}

/// Reaches the target's host as `reach` does, for a document whose time began at `start`: the handshake, and every wait after it, end with that time.
pub fn reach_in_time(target: &Target, start: Instant, down: &NetworkDown) -> io::Result<Stream> {
    let addresses = names::resolve_all(&[&target.host], down).swap_remove(0)?;
    let addresses: Vec<SocketAddr> = addresses.iter().map(|address| SocketAddr::new(*address, target.port)).collect();
    let mut wire = dial::connect(&addresses, down)?;
    wire.fetch_start = Some(start);
    Stream::handshake(wire, &target.host, Purpose::Http)
}

/// Asks one request on a connection of its own, has `read` take its answer, and closes the connection whatever came of it.
pub fn ask_once<T>(
    mut stream: Stream,
    (method, target): (&str, &Target),
    (headers, body): (&[(&str, &str)], &[u8]),
    read: impl FnOnce(&mut Answer<'_>) -> io::Result<T>,
) -> io::Result<T> {
    let result = ask(&mut stream, method, target, headers, body).and_then(|mut answer| read(&mut answer));
    stream.close();
    result
}

/// Asks one request of Signal's services on a connection of its own, under Signal's roots; the answer's body is taken as far as the request lets it.
pub fn ask_request(request: &Request<'_>, down: &NetworkDown) -> io::Result<(Head, Vec<u8>)> {
    let target = Target::parse(&request.url).ok_or_else(|| io::Error::other(NO_URL))?;
    let stream = reach(&target, Purpose::Signal, down)?;
    let headers: Vec<(&str, &str)> =
        request.headers.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
    ask_once(stream, (request.method, &target), (&headers, &request.body), |answer| {
        let body = answer.read_checked(|bytes| request.check_size(bytes).map_err(io::Error::other))?;
        Ok((answer.head.clone(), body))
    })
}

/// Asks for the document at `target` on a connection of its own: the address its head sends the asker on to, as `check` reads it, or the document, read under the limits of a fetch from `start` on.
pub fn fetch<E: Into<Box<dyn Error + Send + Sync>>>(
    mut stream: Stream,
    target: &Target,
    headers: &[(&str, &str)],
    start: Instant,
    check: impl FnOnce(&Head) -> Result<ResponseKind, E>,
) -> io::Result<Fetched> {
    stream.set_fetch_start(start);
    ask_once(stream, (GET, target), (headers, &[]), |answer| match check(&answer.head).map_err(io::Error::other)? {
        ResponseKind::Redirect(next) => Ok(Fetched::Redirect(next)),
        ResponseKind::Document(charset) => answer.read_document(start).map(|bytes| Fetched::Document(bytes, charset)),
    })
}

/// Reaches the target's host and asks for the document there as `fetch` does, the document's time counted from before its host is named.
pub fn fetch_at<E: Into<Box<dyn Error + Send + Sync>>>(
    target: &Target,
    headers: &[(&str, &str)],
    check: impl FnOnce(&Head) -> Result<ResponseKind, E>,
    down: &NetworkDown,
) -> io::Result<Fetched> {
    let start = Instant::now();
    let stream = reach(target, Purpose::Http, down)?;
    fetch(stream, target, headers, start, check)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::served::{head, serve};
    use crate::wifi::radio::tests::up;
    use r1_funcore::net::fetch::{Fault, to_wait};
    use std::io::Read;
    use std::time::Duration;

    #[test]
    fn fetch_ends_with_its_time() {
        let (target, server) = serve("/", |mut connection| {
            head(&mut connection);
            let _ = connection.read(&mut [0u8]);
        });
        // The whole of a document's time: the longest wait of a fetch just begun.
        let given = to_wait(Duration::MAX, Some(Duration::ZERO)).unwrap();
        let begun = Instant::now().checked_sub(given).expect("a clock that has run longer than a document is given");
        let stream = reach(&target, Purpose::Http, &up()).unwrap();
        let fetched = fetch(stream, &target, &[], begun, |_| Ok::<_, Fault>(ResponseKind::Document(None)));
        assert_eq!(
            fetched.map_err(|e| e.to_string()),
            Err(Fault::TooSlow.to_string()),
            "a server that sends no head is waited for no longer than the document's time"
        );
        server.join().unwrap();
    }

    #[test]
    fn request_without_address() {
        let request = Request::new("GET", "nonsense".into(), Vec::new(), Vec::new().into());
        let result = ask_request(&request, &up());
        assert_eq!(result.err().map(|e| e.to_string()), Some(String::from(NO_URL)), "it fails before the network");
    }
}
