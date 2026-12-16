use crate::net::dial::{self, Wire};
use crate::wifi::radio::NetworkDown;
use r1_funcore::domain::hue;
use r1_funcore::net::tls::{Purpose, Roots, Versions, to_text};
use r1_funcore::signal::hosts;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::verify_server_cert_signed_by_trust_anchor;
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, HandshakeKind, RootCertStore, SignatureScheme, StreamOwned,
};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::os::fd::RawFd;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

fn public_roots() -> RootCertStore {
    let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    #[cfg(test)]
    let roots = crate::net::served::add_test_root(roots);
    roots
}

fn roots_of(certificates: &[&'static [u8]]) -> RootCertStore {
    let mut roots = RootCertStore::empty();
    for der in certificates {
        roots.add(CertificateDer::from(*der)).expect("the roots carried are certificates");
    }
    roots
}

// A server's chain held to the roots alone, its name left to the caller, for a certificate that names no host: a Hue bridge's.
#[derive(Debug)]
struct ChainOnly {
    roots: RootCertStore,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for ChainOnly {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let certificate = ParsedCertificate::try_from(end_entity)?;
        verify_server_cert_signed_by_trust_anchor(&certificate, &self.roots, intermediates, now, self.algorithms.all)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, certificate, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

fn build_config(purpose: Purpose) -> Arc<ClientConfig> {
    let versions: &[&'static rustls::SupportedProtocolVersion] = match purpose.versions() {
        Versions::Both => rustls::DEFAULT_VERSIONS,
        Versions::Tls13 => &[&rustls::version::TLS13],
    };
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let algorithms = provider.signature_verification_algorithms;
    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .expect("the library's own versions and suites agree");
    let builder = match purpose.roots() {
        Roots::Public => builder.with_root_certificates(public_roots()),
        Roots::Signal => builder.with_root_certificates(roots_of(&hosts::ROOTS)),
        Roots::Hue => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(ChainOnly { roots: roots_of(&hue::ROOTS), algorithms })),
    };
    let mut config = builder.with_no_client_auth();
    config.alpn_protocols = purpose.protocols().iter().map(|protocol| protocol.to_vec()).collect();
    Arc::new(config)
}

// One configuration a purpose for the process, so that a server met again resumes.
fn config(purpose: Purpose) -> Arc<ClientConfig> {
    static CONFIGS: [OnceLock<Arc<ClientConfig>>; Purpose::ALL.len()] = [const { OnceLock::new() }; Purpose::ALL.len()];
    Arc::clone(CONFIGS[purpose as usize].get_or_init(|| build_config(purpose)))
}

/// A client's side of TLS toward the server of `name` for `purpose`, before its first byte: what is no name of a server is refused here.
pub fn session(name: &str, purpose: Purpose) -> io::Result<ClientConnection> {
    let server = ServerName::try_from(name.to_owned()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    ClientConnection::new(config(hosts::to_purpose(name, purpose)), server).map_err(io::Error::other)
}

pub struct Stream(Box<StreamOwned<ClientConnection, Wire>>);

impl Stream {
    // Connects to the first of `addresses` that answers and greets it as `name` for `purpose`: the stream, the address reached and how long the connection took from `start`.
    pub(super) fn reach(
        addresses: &[SocketAddr],
        name: &str,
        purpose: Purpose,
        start: Instant,
        down: &NetworkDown,
    ) -> io::Result<(Stream, String, Duration)> {
        let wire = dial::connect(addresses, down)?;
        let (peer, connect_time) = (wire.peer(), start.elapsed());
        Ok((Stream::handshake(wire, name, purpose)?, peer, connect_time))
    }

    pub(super) fn handshake(mut wire: Wire, name: &str, purpose: Purpose) -> io::Result<Stream> {
        let mut session = session(name, purpose)?;
        while session.is_handshaking() {
            session.complete_io(&mut wire)?;
        }
        Ok(Stream(Box::new(StreamOwned::new(session, wire))))
    }

    /// Sets how long each wait on the peer may take.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.0.sock.timeout = timeout;
    }

    /// Holds every wait from now on to the time a document fetched over the connection is given from `start`.
    pub fn set_fetch_start(&mut self, start: Instant) {
        self.0.sock.fetch_start = Some(start);
    }

    pub(super) fn network_down(&self) -> &NetworkDown {
        &self.0.sock.down
    }

    /// Readable when the server may have written: `is_ready` then tells whether a read would wait.
    pub fn fd(&self) -> RawFd {
        self.0.sock.fd()
    }

    /// True where a read would not wait: what the server wrote, or its close, has come. Records that carry neither, as a TLS 1.3 session ticket a server sends after the greeting, are taken in on the way.
    pub fn is_ready(&mut self) -> io::Result<bool> {
        let StreamOwned { conn, sock } = self.0.as_mut();
        while conn.wants_read() && sock.is_readable()? {
            if conn.read_tls(sock)? == 0 {
                return Ok(true);
            }
            conn.process_new_packets().map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        }
        Ok(!conn.wants_read())
    }

    pub(super) fn to_log_text(&self) -> String {
        let version = self.0.conn.protocol_version().map(|version| format!("{version:?}"));
        to_text(version, self.0.conn.handshake_kind() == Some(HandshakeKind::Resumed))
    }

    /// The certificate the server showed for itself, as its purpose's roots held it.
    pub fn peer_certificate(&self) -> Option<&[u8]> {
        self.0.conn.peer_certificates()?.first().map(|certificate| certificate.as_ref())
    }

    /// Sends close_notify and ends the connection.
    pub fn close(mut self) {
        self.0.conn.send_close_notify();
        let _ = self.0.conn.complete_io(&mut self.0.sock);
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::dial::wait;
    use crate::net::served::serve;
    use crate::wifi::radio::tests::up;
    use r1_funcore::codec::http;
    use r1_funcore::net::race::TIMEOUT;
    use std::net::{Ipv4Addr, TcpListener};

    // Waits as a loop that waits on more than the stream would: until its socket is readable.
    fn await_readable(stream: &Stream) {
        let mut socket = vec![libc::pollfd { fd: stream.fd(), events: libc::POLLIN, revents: 0 }];
        assert!(
            wait(&mut socket, &up(), Some(Instant::now() + TIMEOUT)).unwrap(),
            "whoever waits on its socket is woken"
        );
    }

    #[test]
    fn pending_read_ready() {
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let (target, server) = serve("/", move |mut connection| {
            receiver.recv().unwrap();
            connection.write_all(b"more").unwrap();
            receiver.recv().unwrap();
        });
        let down = up();
        let wire = dial::connect(&[SocketAddr::from((Ipv4Addr::LOCALHOST, target.port))], &down).unwrap();
        let mut stream = Stream::handshake(wire, &target.host, Purpose::Http).unwrap();
        await_readable(&stream);
        assert!(
            !stream.is_ready().unwrap(),
            "the server's session tickets came after the greeting, and nothing more: a read would wait"
        );
        sender.send(()).unwrap();
        await_readable(&stream);
        let mut buffer = [0u8; 8];
        assert!(stream.is_ready().unwrap() && stream.read(&mut buffer).unwrap() == 4 && !stream.is_ready().unwrap());
        assert!(stream.to_log_text().starts_with("TLSv1_3, "), "{}", stream.to_log_text());
        down.raise();
        assert_eq!(
            stream.read(&mut buffer).map_err(|e| e.kind()),
            Err(io::ErrorKind::NetworkDown),
            "without the network no wait is begun"
        );
        sender.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn hue_trusts_signify_alone() {
        let (target, listener) = crate::net::served::listen("/");
        let server = std::thread::spawn(move || {
            crate::net::served::Connection::try_handshake(listener.accept().unwrap().0).map(drop).map_err(|e| e.kind())
        });
        let wire = dial::connect(&[SocketAddr::from((Ipv4Addr::LOCALHOST, target.port))], &up()).unwrap();
        assert!(
            Stream::handshake(wire, &target.host, Purpose::Hue).is_err(),
            "a server whose chain no root of Signify's holds is refused, though the other purposes trust its root"
        );
        assert!(server.join().unwrap().is_err(), "and the server is told");
    }

    #[test]
    fn one_config_per_purpose() {
        for purpose in Purpose::ALL {
            assert!(Arc::ptr_eq(&config(purpose), &config(purpose)), "{purpose:?}");
        }
        assert_eq!(
            (
                config(Purpose::Names).alpn_protocols.len(),
                config(Purpose::Http).alpn_protocols.clone(),
                config(Purpose::Signal).alpn_protocols.clone()
            ),
            (0, vec![http::ALPN.to_vec()], vec![http::ALPN.to_vec()])
        );
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let wire = dial::connect(&[listener.local_addr().unwrap()], &up()).unwrap();
        assert!(
            Stream::handshake(wire, "not a name!", Purpose::Http).is_err(),
            "what is no name of a server is refused before a byte is sent"
        );
    }
}
