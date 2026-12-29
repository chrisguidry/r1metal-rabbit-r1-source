//! A service's word on a key: what it answers to the request the device's keeper checks one with, a list of models or for Brave one search, its connection and answer bounded in time and length, its name resolved by the host in the host's own time.

use super::company;
use r1_funcore::codec::http::{self, Framing, Head, READ_BYTES, Target};
use r1_funcore::net::race::TIMEOUT;
use r1_funcore::openai::key::{self, Verdict};
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::{JSON, headers_under};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;

// The most of the answer that is read: its head and a refusal lie well within; past it the list of the models is cut, which tells as much.
const ANSWER_BYTES: usize = 65536;

// What is no HTTP in the answer.
fn no_http<T>(_: T) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "its answer is no HTTP")
}

// A connection to the first of the server's addresses that takes one in time, which reads and writes in time or fails.
fn reached(target: &Target) -> io::Result<TcpStream> {
    let mut failed = io::Error::new(io::ErrorKind::NotFound, "its name has no address");
    for address in (target.host.as_str(), target.port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, TIMEOUT) {
            Ok(tcp) => {
                tcp.set_read_timeout(Some(TIMEOUT))?;
                tcp.set_write_timeout(Some(TIMEOUT))?;
                return Ok(tcp);
            }
            Err(e) => failed = e,
        }
    }
    Err(failed)
}

// The status and the body of the service's answer to the check of a key.
fn answer(service: KeyKind, key: &str) -> io::Result<(u16, Vec<u8>)> {
    let target = key::check_target(service).map_err(|fault| io::Error::other(fault.to_string()))?;
    let server =
        ServerName::try_from(target.host.clone()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let session = ClientConnection::new(Arc::new(config), server).map_err(io::Error::other)?;
    let mut tls = StreamOwned::new(session, reached(&target)?);
    // The request the device's keeper sends, and a close, which ends the answer.
    let credential = key::to_credential(service, key);
    let mut headers = headers_under(service, &credential, JSON, None, false);
    headers.push(("Connection", http::CLOSE));
    let request = http::write_request(http::GET, &target, &headers, &[])
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, http::BAD_HEADER))?;
    tls.write_all(&request)?;
    tls.flush()?;
    // The answer is read to the close the request asked for, or as far as it is taken.
    let (mut received, mut piece) = (Vec::new(), vec![0u8; READ_BYTES]);
    while received.len() < ANSWER_BYTES {
        match tls.read(&mut piece[..READ_BYTES.min(ANSWER_BYTES - received.len())]) {
            Ok(0) => break,
            Ok(read) => received.extend_from_slice(&piece[..read]),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
    }
    let Some(head) = Head::take(&mut received).map_err(no_http)? else {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "it closed before it answered"));
    };
    let (mut framing, _) = Framing::from_head(&head, http::GET).map_err(no_http)?;
    let mut body = Vec::new();
    framing.take(&mut received, &mut body).map_err(no_http)?;
    Ok((head.status, body))
}

// What a text that cannot be the service's key is told as.
const fn no_key(service: KeyKind) -> &'static str {
    match service {
        KeyKind::OpenAi => {
            "that is no OpenAI key: one begins with sk- and holds letters, digits, - and _ alone; another company's goes with --service"
        }
        KeyKind::DeepInfra => "that is no DeepInfra key: one holds 16 to 256 letters, digits, - and _ alone",
        KeyKind::Brave => "that is no Brave key: one holds 16 to 256 letters, digits, - and _ alone",
    }
}

// What is wrong with a key as given, as `r1` tells it; none for one its service takes.
pub(super) fn refused(given: &str, service: KeyKind) -> Option<String> {
    let name = company(service);
    if key::is_of_another(service, given.trim()) {
        return Some(format!("that looks like another company's key, not {name}'s; --service names whose it is"));
    }
    let scan = key::to_scan(service, given.trim());
    // The R1 has to read the same key from it.
    let Some((_, key)) = key::parse_scan(&scan).filter(|(kind, _)| *kind == service) else {
        return Some(no_key(service).into());
    };
    let (status, verdict) = match answer(service, key) {
        Ok((status, body)) => (status, key::parse_verdict(service, status, &body)),
        Err(e) => return Some(format!("{name} could not be asked: {e}")),
    };
    let told = match verdict {
        Verdict::Works => None,
        Verdict::Known if service == KeyKind::Brave => {
            Some(format!("Brave knows the key, which may not search now (status {status})"))
        }
        Verdict::Known => Some(format!("{name} knows the key, which may not list the models (status {status})")),
        Verdict::Refused => Some(format!("{name} does not know the key (status {status})")),
        Verdict::Unanswered => Some(format!("{name} said nothing of the key (status {status})")),
    };
    // A key the verdict keeps is taken, what is told of it only a note.
    if verdict.should_store() {
        told.iter().for_each(|told| eprintln!("{told}"));
        return None;
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_key_refused() {
        for given in ["", "pk-live-abc", "sk-two words", "sk-"] {
            let why = refused(given, KeyKind::OpenAi);
            assert!(why.is_some_and(|why| why.starts_with("that is no OpenAI key")), "{given:?}");
        }
        for service in [KeyKind::DeepInfra, KeyKind::Brave] {
            for given in ["", "short", "Fake0Key1Fake2Key3 two", "deepinfra:Fake0Key1Fake2Key3"] {
                assert_eq!(refused(given, service).as_deref(), Some(no_key(service)), "{given:?}");
            }
        }
        for (service, name, given) in [
            (KeyKind::OpenAi, "OpenAI", "sk-di-Fake0Key1Fake2Key3"),
            (KeyKind::DeepInfra, "DeepInfra", " sk-proj-Fake0Key1Fake2Key3\n"),
            (KeyKind::Brave, "Brave", "sk-proj-Fake0Key1Fake2Key3"),
        ] {
            let why = format!("that looks like another company's key, not {name}'s; --service names whose it is");
            assert_eq!(refused(given, service), Some(why), "and nobody is asked");
        }
        let other = refused("brave:Fake0Key1Fake2Key3", KeyKind::OpenAi);
        assert_eq!(other.as_deref(), Some(no_key(KeyKind::OpenAi)), "nor is one company's taken for another's");
    }
}
