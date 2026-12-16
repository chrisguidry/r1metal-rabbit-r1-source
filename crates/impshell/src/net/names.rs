use crate::log;
use crate::net::dial::{self, Wire, await_turn};
use crate::net::http;
use crate::net::tls::Stream;
use crate::sys::{self, Wake, iface, lock};
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::GET;
use r1_funcore::net::MTU;
use r1_funcore::net::dns::{
    self, Batch, BatchError, Lookup, NO_ANSWER, NoAddress, PORT, RESOLVER_NAME, State, Step, Transport, Unresolved,
    multicast, to_endpoints, to_reached_line, to_relay_line, to_watch_line,
};
use r1_funcore::net::watch::{self, BUFFER_BYTES, HEADER_BYTES};
use std::ffi::CString;
use std::io::{self, Read, Write};
use std::net::IpAddr;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex};
use std::time::Instant;

type Answers = io::Result<Vec<Result<(Vec<IpAddr>, u32), NoAddress>>>;
type Failure = (io::ErrorKind, String);

struct Resolver(Mutex<State<Failure, Arc<Wake>>>);

static RESOLVER: Resolver = Resolver::new();

fn to_failure(e: io::Error) -> Failure {
    (e.kind(), e.to_string())
}

fn log_lines(lookup: &mut Lookup<Failure>) {
    lookup.take_lines().iter().for_each(|line| log!("{line}"));
}

impl Resolver {
    const fn new() -> Resolver {
        Resolver(Mutex::new(State::new()))
    }

    // Each name's addresses in its place, those the cache does not keep asked for by `ask` in a turn of the stay `down`, one asking at a time.
    fn resolve(
        &self,
        names: &[&str],
        down: &NetworkDown,
        mut ask: impl FnMut(&[String]) -> Answers,
    ) -> Vec<Result<Vec<IpAddr>, Unresolved<Failure>>> {
        let mut lookup = lock(&self.0).begin(names, sys::boottime_seconds());
        loop {
            let mut state = lock(&self.0);
            let step = state.next_step(&mut lookup, down.stay(), sys::boottime_seconds());
            match step {
                Step::Done => break,
                Step::Await => {
                    if let Err(e) = await_turn(state, State::add_waiter, down) {
                        lookup.fail(to_failure(e));
                    }
                }
                Step::Ask(missing) => {
                    drop(state);
                    log_lines(&mut lookup);
                    let answers = ask(&missing).map_err(to_failure);
                    let now = sys::boottime_seconds();
                    let waiters = lock(&self.0).end_asking(&mut lookup, answers, down.stay(), now);
                    waiters.iter().for_each(|waiter| waiter.raise());
                }
            }
            log_lines(&mut lookup);
        }
        log_lines(&mut lookup);
        lookup.into_results()
    }
}

fn batch_error(reason: BatchError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason.message())
}

/// The next message off a stream that frames each behind its length (RFC 1035, 4.2.2): the resolver's over TLS, a host's to the relay.
pub fn read_framed(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut length = [0u8; 2];
    stream.read_exact(&mut length)?;
    let mut message = vec![0u8; dns::message_length(length)];
    stream.read_exact(&mut message)?;
    Ok(message)
}

/// The next answer the resolver wrote, as its transport carries it; `input` holds what came behind the answer before it over HTTPS, where requests that went in one piece are answered one behind the other, each a message in its answer's body.
pub fn read_answer(stream: &mut Stream, transport: Transport, input: &mut Vec<u8>) -> io::Result<Vec<u8>> {
    match transport {
        Transport::Tls => read_framed(stream),
        Transport::Https => http::answer_next(
            stream,
            input,
            GET,
            |head| dns::check_status(head.status).map_err(io::Error::other),
            |bytes| dns::check_size(bytes).map_err(io::Error::other),
        ),
    }
}

struct PacketSocket(OwnedFd);

impl PacketSocket {
    fn open() -> io::Result<PacketSocket> {
        let socket = sys::iface::open_packets(sys::iface::EVERY_PROTOCOL, libc::SOCK_DGRAM)?;
        sys::set_option(&socket, libc::SOL_SOCKET, libc::SO_RCVBUFFORCE, &BUFFER_BYTES)?;
        Ok(PacketSocket(socket))
    }

    fn finish(self) -> Option<String> {
        let (mut watch, mut packet) = (watch::Watch::new(PORT), [0u8; HEADER_BYTES]);
        loop {
            let result = unsafe { libc::recv(self.0.as_raw_fd(), packet.as_mut_ptr().cast(), packet.len(), 0) };
            let Ok(length) = sys::check_count(result) else { break };
            watch.take_packet(&packet[..length]);
        }
        watch.to_log_line()
    }
}

// The watch is taken only where its line has a reader.
fn query_with_watch(resolver: &Resolver, names: &[String], down: &NetworkDown) -> Answers {
    if sys::klog::is_silent() {
        return query(resolver, names, down);
    }
    let socket = PacketSocket::open().inspect_err(|e| log!("names: no watch on the resolver's port: {e}")).ok();
    let answers = query(resolver, names, down);
    if let Some(line) = socket.and_then(PacketSocket::finish) {
        log!("{}", to_watch_line(&line));
    }
    answers
}

// One race over the resolvers at both ports, the port that answered last in the stay's network first: the connection, and the transport of the port reached.
fn race_resolver(resolver: &Resolver, down: &NetworkDown) -> io::Result<(Wire, Transport)> {
    let first = lock(&resolver.0).first(down.access_point());
    let wire = dial::connect(&to_endpoints(first), down)?;
    let transport = Transport::at(wire.port()?);
    Ok((wire, transport))
}

/// A connection to the firmware's resolver for the relay of a host's lookups, which keeps it while the resolver does, raced as the device's own askings are, with the transport of the port it reached, which is the network's from then on; its making is told in the log.
pub fn reach_for_relay(down: &NetworkDown) -> io::Result<(Stream, Transport)> {
    let start = Instant::now();
    let (wire, transport) = race_resolver(&RESOLVER, down)?;
    let (peer, connect_time) = (wire.peer(), start.elapsed());
    let stream = Stream::handshake(wire, RESOLVER_NAME, transport.purpose())?;
    lock(&RESOLVER.0).note_answered(down.access_point(), transport);
    let (tls, tls_ms) = (stream.to_log_text(), start.elapsed().as_millis());
    log!("{}", to_relay_line(transport, &peer, connect_time.as_millis(), &tls, tls_ms));
    Ok((stream, transport))
}

// Asks the resolver reached over `wire` the questions of `batch` as the transport of its port has it; the log tells the asking's times from `start`.
fn ask(wire: Wire, transport: Transport, questions: &[Vec<u8>], mut batch: Batch, start: Instant) -> Answers {
    let (peer, connect_time) = (wire.peer(), start.elapsed());
    let mut stream = Stream::handshake(wire, RESOLVER_NAME, transport.purpose())?;
    let tls_time = start.elapsed();
    // All questions go out in one piece, so that they travel together.
    stream.write_all(&transport.write(questions).ok_or_else(http::bad_header_error)?)?;
    stream.flush()?;
    let mut input = Vec::new();
    while !batch.is_answered() {
        let message = read_answer(&mut stream, transport, &mut input)?;
        batch.take_message(&message).ok_or_else(|| sys::invalid(NO_ANSWER))?;
    }
    let (tls, results) = (stream.to_log_text(), batch.results());
    let (connect_ms, tls_ms, total_ms) = (connect_time.as_millis(), tls_time.as_millis(), start.elapsed().as_millis());
    log!("{}", to_reached_line(transport, &peer, connect_ms, &tls, tls_ms, results.len(), total_ms));
    stream.close();
    Ok(results)
}

// One race over the resolvers at both ports, the port that answered last in the stay's network first; the port reached tells the transport, and the one that answered is the network's from then on.
fn query(resolver: &Resolver, names: &[String], down: &NetworkDown) -> Answers {
    let (questions, batch) = Batch::new(names).map_err(batch_error)?;
    let start = Instant::now();
    let (wire, transport) = race_resolver(resolver, down)?;
    let answers = ask(wire, transport, &questions, batch, start)?;
    lock(&resolver.0).note_answered(down.access_point(), transport);
    Ok(answers)
}

/// Asks the link of the stay's interface `question` in Multicast DNS's group and gathers for `multicast::WAIT` the senders of what `is_answer` takes for an answer, in the order they came; the end of the stay ends it.
pub fn browse(question: &[u8], is_answer: fn(&[u8]) -> bool, down: &NetworkDown) -> io::Result<Vec<IpAddr>> {
    let interface = CString::new(down.interface())?;
    let socket = iface::open_group(&interface, multicast::GROUP, multicast::PORT)?;
    socket.send_to(question, (multicast::GROUP, multicast::PORT))?;
    let (deadline, mut senders, mut datagram) = (Instant::now() + multicast::WAIT, Vec::new(), [0u8; MTU]);
    while dial::wait(&mut vec![sys::readable(socket.as_raw_fd())], down, Some(deadline))? {
        loop {
            match socket.recv_from(&mut datagram) {
                Ok((count, sender)) if is_answer(&datagram[..count]) => senders.push(sender.ip()),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(senders)
}

/// The addresses of each name in its place, in the order to try them: an address needs no query, a name is asked for once however it is written, an answer is cached as long as it allows, and the rest go over one connection; the end of the stay `down` ends the query, and a wait for another's.
pub fn resolve_all(names: &[&str], down: &NetworkDown) -> Vec<io::Result<Vec<IpAddr>>> {
    let results = RESOLVER.resolve(names, down, |names| query_with_watch(&RESOLVER, names, down));
    let to_error = |reason: Unresolved<Failure>| match reason {
        Unresolved::Invalid => batch_error(BatchError::InvalidName),
        Unresolved::NoAddress(reason @ NoAddress::Unanswered) => sys::invalid(reason.message()),
        Unresolved::NoAddress(reason) => io::Error::new(io::ErrorKind::NotFound, reason.message()),
        Unresolved::Failed((kind, text)) => io::Error::new(kind, text),
    };
    results.into_iter().map(|result| result.map_err(to_error)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::served::{head, serve};
    use crate::net::web;
    use crate::wifi::radio::tests::up;
    use r1_funcore::net::tls::Purpose;
    use std::sync::mpsc;
    use std::thread;

    fn address(octet: u8) -> IpAddr {
        IpAddr::from([192, 0, 2, octet])
    }

    // An HTTP answer whose body is the DNS answer to the question of that number: IPv4 addresses to keep for 60 s.
    fn https_answer(number: u16, addresses: &[[u8; 4]]) -> Vec<u8> {
        let mut message =
            [&number.to_be_bytes()[..], &[0x81, 0x80, 0, 0, 0, addresses.len() as u8, 0, 0, 0, 0]].concat();
        for address in addresses {
            message.extend([0, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
            message.extend(address);
        }
        [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", message.len()).as_bytes(), &message].concat()
    }

    #[test]
    fn answers_as_transport_carries() {
        let names = [String::from("a.example")];
        let (questions, mut batch) = Batch::new(&names).unwrap();
        let (target, server) = serve("/", |mut connection| {
            let requests: Vec<String> = (0..2).map(|_| head(&mut connection).unwrap().0).collect();
            connection.write_all(&[https_answer(0, &[[192, 0, 2, 1]]), https_answer(1, &[])].concat()).unwrap();
            let _ = connection.read(&mut [0u8]);
            requests
        });
        let mut stream = web::reach(&target, Purpose::Http, &up()).unwrap();
        stream.write_all(&Transport::Https.write(&questions).unwrap()).unwrap();
        stream.flush().unwrap();
        let mut input = Vec::new();
        while !batch.is_answered() {
            batch.take_message(&read_answer(&mut stream, Transport::Https, &mut input).unwrap()).unwrap();
        }
        assert_eq!(
            (batch.results(), input.len()),
            (vec![Ok((vec![address(1)], 60))], 0),
            "two answers that came in one piece are read one behind the other, and nothing is left behind them"
        );
        stream.close();
        let requests = server.join().unwrap();
        assert!(
            requests.iter().all(|request| request.starts_with("GET /dns-query?dns=")
                && request.contains("\r\nHost: one.one.one.one\r\n")),
            "both questions went before the first answer came: {requests:?}"
        );
        let (target, server) = serve("/", |mut connection| {
            head(&mut connection);
            connection.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n").unwrap();
            let _ = connection.read(&mut [0u8]);
        });
        let mut stream = web::reach(&target, Purpose::Http, &up()).unwrap();
        stream.write_all(&Transport::Https.write(&questions).unwrap()).unwrap();
        assert_eq!(
            read_answer(&mut stream, Transport::Https, &mut Vec::new()).map_err(|e| e.to_string()),
            Err(String::from("the resolver answered 503 over HTTPS")),
            "an answer that failed carries no message"
        );
        stream.close();
        server.join().unwrap();
        let (target, server) = serve("/", |mut connection| {
            connection.write_all(&[0, 3, 7, 8, 9, 0, 1, 4]).unwrap();
            let _ = connection.read(&mut [0u8]);
        });
        let mut stream = web::reach(&target, Purpose::Http, &up()).unwrap();
        let mut read = || read_answer(&mut stream, Transport::Tls, &mut Vec::new()).unwrap();
        assert_eq!([read(), read()], [vec![7, 8, 9], vec![4]], "over the stream each behind its length");
        stream.close();
        server.join().unwrap();
    }

    #[test]
    fn literals_need_no_query() {
        let down = up();
        assert_eq!(resolve_all(&["192.0.2.9"], &down).swap_remove(0).unwrap(), [address(9)]);
        let results = resolve_all(&["192.0.2.9", "a..b", "2001:db8::1", "192.0.2.9"], &down);
        assert_eq!(
            results.iter().map(|result| result.as_ref().map(Vec::len).map_err(io::Error::kind)).collect::<Vec<_>>(),
            [Ok(1), Err(io::ErrorKind::InvalidInput), Ok(1), Ok(1)],
            "what is no name is not asked for, several at once are told each in its place, and where none needs asking nobody is asked"
        );
        assert!(resolve_all(&[], &down).is_empty());
    }

    #[test]
    fn answers_cached_across_queries() {
        let (resolver, down) = (Resolver::new(), up());
        let names = ["a.example", "b.example", "c.example"];
        let first_query = |query: &[String]| -> Answers {
            assert_eq!(query, ["a.example", "b.example", "c.example"], "all that is wanted in one asking");
            Ok(vec![Ok((vec![address(1)], 60)), Err(NoAddress::Absent), Ok((vec![address(3)], 0))])
        };
        assert_eq!(
            resolver.resolve(&names, &down, first_query),
            [Ok(vec![address(1)]), Err(Unresolved::NoAddress(NoAddress::Absent)), Ok(vec![address(3)])],
            "each name is told in its place, also the one that has no address"
        );
        let second_query = |query: &[String]| -> Answers {
            assert_eq!(query, ["b.example", "c.example"], "what an answer lets nobody keep is asked for anew");
            Ok(vec![Ok((vec![address(2)], 60)), Ok((vec![address(4)], 60))])
        };
        assert_eq!(
            resolver.resolve(&names, &down, second_query),
            [Ok(vec![address(1)]), Ok(vec![address(2)]), Ok(vec![address(4)])]
        );
        let no_query = |_: &[String]| -> Answers { panic!("asked for what is kept") };
        assert_eq!(
            resolver.resolve(&["A.Example.", "b.example"], &down, no_query),
            [Ok(vec![address(1)]), Ok(vec![address(2)])]
        );
        let empty_answer = |_: &[String]| -> Answers { Ok(Vec::new()) };
        assert_eq!(
            resolver.resolve(&["d.example"], &down, empty_answer),
            [Err(Unresolved::NoAddress(NoAddress::Unanswered))],
            "a name the resolver left out has no answer"
        );
    }

    #[test]
    fn one_query_at_a_time() {
        let (resolver, down) = (Arc::new(Resolver::new()), up());
        let (start_sender, start_receiver) = mpsc::channel::<()>();
        let (resume_sender, resume_receiver) = mpsc::channel::<()>();
        let first = thread::spawn({
            let (resolver, down) = (Arc::clone(&resolver), down.clone());
            move || {
                resolver.resolve(&["a.example"], &down, |_| {
                    start_sender.send(()).unwrap();
                    resume_receiver.recv().unwrap();
                    Ok(vec![Ok((vec![address(1)], 60))])
                })
            }
        });
        start_receiver.recv().unwrap();
        let second = thread::spawn({
            let (resolver, down) = (Arc::clone(&resolver), down.clone());
            move || resolver.resolve(&["a.example"], &down, |_| panic!("asked beside the asking that is under way"))
        });
        let ended = up();
        let gone = thread::spawn({
            let (resolver, ended) = (Arc::clone(&resolver), ended.clone());
            move || resolver.resolve(&["a.example"], &ended, |_| panic!("asked in a stay that ended"))
        });
        ended.raise();
        assert_eq!(
            gone.join().unwrap(),
            [Err(Unresolved::Failed((io::ErrorKind::NetworkDown, String::from("the network is gone"))))],
            "a waiter whose stay ended waits no more"
        );
        resume_sender.send(()).unwrap();
        assert_eq!(first.join().unwrap(), [Ok(vec![address(1)])]);
        assert_eq!(
            second.join().unwrap(),
            [Ok(vec![address(1)])],
            "the second asker for a name has it from the first, over no connection of its own"
        );
    }
}
