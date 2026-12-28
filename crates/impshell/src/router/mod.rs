mod relay;

use crate::crypto::Library;
use crate::net::{dial, names};
use crate::storage::Data;
use crate::sync::Mailbox;
use crate::sys::{self, Epoll, Wake, iface};
use crate::wifi::radio::{Asking, Hold, NetworkDown, Online};
use crate::{log, usb};
use r1_funcore::cell::link::OWN_INTERFACE;
use r1_funcore::domain::router::{Answer, DIRECTORY, Machine, Order, Report, State, Step, read_kept};
use r1_funcore::net::MTU;
use r1_funcore::net::ipv6::OFF_WRITES;
use r1_funcore::net::wireguard::config::{Config, FILE};
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

const NUDGE: u64 = 0;
const LINK: u64 = 1;
const HOST: u64 = 2;
const OWN: u64 = 3;
const DOWN: u64 = 4;
const LTE: u64 = 5;
const PEER: u64 = 6;
const TAG: &str = "router";
const HOLD_TAG: &str = "router hold";

fn clocks() -> (Duration, Duration) {
    (sys::boottime(), Duration::from_millis(sys::realtime_ms()))
}

// Writes a packet where it goes, its parts as one; one there is no room for now is dropped, as a link drops it.
fn send<const N: usize>(fd: RawFd, parts: [&[u8]; N], target: &str) {
    let parts = parts.map(|part| libc::iovec { iov_base: part.as_ptr().cast_mut().cast(), iov_len: part.len() });
    let written = sys::check_count(unsafe { libc::writev(fd, parts.as_ptr(), N as libc::c_int) });
    if let Err(e) = written
        && e.kind() != io::ErrorKind::WouldBlock
        && e.raw_os_error() != Some(libc::ENOBUFS)
    {
        log!("router: a packet for {target}: {e}");
    }
}

// Reads what a descriptor that never waits holds, a packet a call, and hands each on; a read that fails ends it, and is told unless nothing is left to read.
fn drain(fd: RawFd, source: &str, mut take: impl FnMut(&[u8])) {
    // Room for the largest packet of a link and its head.
    let mut packet = [0u8; MTU + sys::PAGE];
    loop {
        match sys::check_count(unsafe { libc::read(fd, packet.as_mut_ptr().cast(), packet.len()) }) {
            Ok(count) => take(&packet[..count]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
            Err(e) => return log!("router: reading {source}: {e}"),
        }
    }
}

fn read_config(data: &Data) -> Option<Config> {
    let text = data.text(DIRECTORY, FILE).inspect_err(|e| log!("router: reading the tunnel's config: {e}")).ok()??;
    read_kept(&text).inspect_err(|line| log!("{line}")).ok()
}

// Opens a socket toward the first of the peer's addresses the kernel has a way to.
fn connect(addresses: &[SocketAddr]) -> io::Result<UdpSocket> {
    let mut failure = io::Error::from(io::ErrorKind::NotFound);
    for address in addresses {
        match dial::open_datagrams(address) {
            Ok(socket) => return Ok(socket),
            Err(e) => failure = e,
        }
    }
    Err(failure)
}

struct Worker<'a> {
    shared: &'a Arc<Mailbox<State>>,
    data: &'a Data,
    online: &'a Online,
    epoll: Epoll,
    interface: CString,
    events: OwnedFd,
    host: OwnedFd,
    own: File,
    asking: Option<Asking>,
    hold: Option<Hold>,
    down: Option<NetworkDown>,
    lte: Option<OwnedFd>,
    peer: Option<UdpSocket>,
    relay: Option<Arc<Wake>>,
    relayed: Option<JoinHandle<()>>,
    translation: Option<Arc<Wake>>,
    ready: Vec<u64>,
}

impl Worker<'_> {
    fn unwatch(&mut self, fd: RawFd, name: &str) {
        if let Err(e) = self.epoll.remove(fd) {
            log!("router: ending the watch of {name}: {e}");
        }
    }

    fn watch_down(&mut self) -> io::Result<()> {
        let down = self.hold.as_ref().map(|hold| hold.down().clone()).ok_or_else(|| io::Error::other("no stay"))?;
        self.epoll.add(down.fd(), DOWN)?;
        self.down = Some(down);
        Ok(())
    }

    fn open_lte(&mut self, kind: u16) -> io::Result<()> {
        let down = self.down.as_ref().ok_or_else(|| io::Error::other("no stay"))?;
        let socket = iface::open_packets_on(&CString::new(down.interface())?, kind, libc::SOCK_DGRAM)?;
        self.epoll.add(socket.as_raw_fd(), LTE)?;
        self.lte = Some(socket);
        Ok(())
    }

    fn disconnect(&mut self) {
        if let Some(peer) = self.peer.take() {
            self.unwatch(peer.as_raw_fd(), "the tunnel's socket");
        }
    }

    fn stop_relay(&mut self) {
        self.relay.take().iter().for_each(|stop| stop.raise());
    }

    fn stop_translation(&mut self) {
        self.translation.take().iter().for_each(|stop| stop.raise());
    }

    fn close(&mut self) {
        self.disconnect();
        self.stop_relay();
        self.stop_translation();
        if let Some(lte) = self.lte.take() {
            self.unwatch(lte.as_raw_fd(), "the modem's interface");
        }
        if let Some(down) = self.down.take() {
            self.unwatch(down.fd(), "the stay's end");
        }
    }

    // Starts a thread beside the forwarder under a share of the hold, so that the stay stands while it works.
    fn spawn(
        &self,
        name: &str,
        work: impl FnOnce(&Arc<Mailbox<State>>, &Hold) + Send + 'static,
    ) -> io::Result<JoinHandle<()>> {
        let hold = self.hold.as_ref().map(Hold::share).ok_or_else(|| io::Error::other("no stay"))?;
        let shared = Arc::clone(self.shared);
        thread::Builder::new().name(name.into()).spawn(move || work(&shared, &hold))
    }

    // Tells the forwarder what a finding whose thread did not start came to, as that thread would have.
    fn tell_unstarted(&self, started: io::Result<()>, answer: impl FnOnce(u64, String) -> Answer) {
        if let (Err(e), Some(down)) = (started, &self.down) {
            self.shared.hand(|state| state.add_answer(answer(down.stay(), e.to_string())));
        }
    }

    fn start_relay(&mut self) -> io::Result<()> {
        let stop = Arc::new(Wake::new()?);
        let (stopped, previous) = (Arc::clone(&stop), self.relayed.take());
        let relayed = self.spawn("relay", move |_, hold| {
            // One stopped while it waited on the resolver holds the relay's address until it ends.
            if let Some(previous) = previous {
                let _ = previous.join();
            }
            if let Err(e) = relay::run(hold, &stopped) {
                log!("names: the relay ends: {e}");
            }
        })?;
        (self.relay, self.relayed) = (Some(stop), Some(relayed));
        Ok(())
    }

    fn start_translation(&mut self) -> io::Result<()> {
        let stop = Arc::new(Wake::new()?);
        let stopped = Arc::clone(&stop);
        self.spawn("router translation", move |shared, hold| {
            let found = dial::find_translation(hold.down(), &stopped).map_err(|e| e.to_string());
            shared.hand(|state| state.add_answer(Answer::Translation(hold.down().stay(), found)));
        })?;
        self.translation = Some(stop);
        Ok(())
    }

    fn take_ready(&self, machine: &mut Machine, token: u64) {
        let (now, utc) = clocks();
        match token {
            NUDGE => {
                let wishes = self.shared.take(State::take_wishes);
                machine.take_wishes(&Library, wishes, now);
            }
            LINK => {
                iface::drain(&self.events);
                match iface::is_running(&self.interface) {
                    Ok(is_up) => machine.take_link(&Library, is_up, now),
                    Err(e) => log!("router: reading the host's link: {e}"),
                }
            }
            HOST => drain(self.host.as_raw_fd(), "the host's link", |frame| {
                machine.take_frame(&Library, frame, now, utc);
            }),
            OWN => drain(self.own.as_raw_fd(), "the device's own packets", |packet| machine.take_own(packet, now)),
            DOWN => machine.take_down(&Library, now),
            LTE => {
                let lte = self.lte.as_ref().map(AsRawFd::as_raw_fd);
                lte.into_iter()
                    .for_each(|lte| drain(lte, "the modem's interface", |packet| machine.take_lte(packet, now)));
            }
            _ => {
                let peer = self.peer.as_ref().map(AsRawFd::as_raw_fd);
                peer.into_iter().for_each(|peer| {
                    drain(peer, "the tunnel's socket", |datagram| {
                        machine.take_datagram(&Library, datagram, now, utc);
                    });
                });
            }
        }
    }

    fn wait(&mut self, machine: &mut Machine, limit: Option<Duration>, now: Duration) -> io::Result<()> {
        if self.shared.board.lock().note(machine, now) {
            self.shared.board.raise();
        }
        self.epoll.wait_into(limit, &mut self.ready)?;
        for &token in &self.ready {
            self.take_ready(machine, token);
        }
        Ok(())
    }

    // Does a step at the times it was given at, the paced clock's and the wall clock's.
    fn act(&mut self, machine: &mut Machine, step: Step, (now, utc): (Duration, Duration)) -> io::Result<()> {
        match step {
            // The radio's answer is waited for on a thread beside this one, which the device's own packets pass through.
            Step::Hold(number) => {
                let shared = Arc::clone(self.shared);
                match self.online.ask(HOLD_TAG, move || shared.hand(|state| state.add_answer(Answer::Held(number)))) {
                    Ok(asking) => self.asking = Some(asking),
                    Err(e) => {
                        machine.take_hold(&Library, number, Err(e.to_string()), now);
                    }
                }
            }
            Step::TakeHold(number) => {
                let Some(held) = self.asking.take().map(Asking::take) else { return Ok(()) };
                let stay = held.as_ref().map(|hold| (hold.down().stay(), hold.down().routed()));
                if machine.take_hold(&Library, number, stay.map_err(ToString::to_string), now) {
                    self.hold = held.ok();
                }
            }
            Step::Release => (self.asking, self.hold) = (None, None),
            Step::Watch => {
                let watched = self.watch_down();
                if let Err(e) = &watched {
                    log!("router: watching the stay's end: {e}");
                }
                machine.take_watched(&Library, watched.is_ok(), now);
            }
            Step::OpenLte(kind) => {
                let opened = self.open_lte(kind);
                if let Err(e) = &opened {
                    log!("router: opening the modem's interface: {e}");
                }
                machine.take_opened(&Library, opened.is_ok(), now);
            }
            Step::Close => self.close(),
            Step::ToHost { head, packet } => send(self.host.as_raw_fd(), [&head, &packet], "the host"),
            Step::ToOwn(packet) => send(self.own.as_raw_fd(), [&packet], "the device itself"),
            Step::ToLte(packet) => {
                self.lte.iter().for_each(|lte| send(lte.as_raw_fd(), [&packet], "the modem's interface"));
            }
            Step::ToPeer(datagram) => {
                self.peer.iter().for_each(|peer| send(peer.as_raw_fd(), [&datagram], "the tunnel's peer"));
            }
            Step::Translate(true) => {
                let started = self.start_translation();
                self.tell_unstarted(started, |stay, reason| Answer::Translation(stay, Err(reason)));
            }
            Step::Translate(false) => self.stop_translation(),
            Step::Resolve(host) => {
                let asked = host.clone();
                let started = self.spawn("router names", move |shared, hold| {
                    let found = names::resolve_all(&[&asked], hold.down()).swap_remove(0).map_err(|e| e.to_string());
                    shared.hand(|state| state.add_answer(Answer::Endpoint(hold.down().stay(), asked, found)));
                });
                self.tell_unstarted(started.map(drop), |stay, reason| Answer::Endpoint(stay, host, Err(reason)));
            }
            Step::Connect(addresses) => {
                self.disconnect();
                let connected = connect(&addresses).and_then(|peer| {
                    self.epoll.add(peer.as_raw_fd(), PEER)?;
                    self.peer = Some(peer);
                    Ok(())
                });
                machine.take_connected(&Library, connected.map_err(|e| e.to_string()), now, utc);
            }
            Step::Disconnect => self.disconnect(),
            Step::Relay(true) => {
                if let Err(e) = self.start_relay() {
                    log!("router: the thread relay: {e}");
                }
            }
            Step::Relay(false) => self.stop_relay(),
            Step::Keep(config) => {
                let kept = self.data.put(DIRECTORY, FILE, config.to_text().as_bytes());
                machine.take_kept(&Library, kept.map_err(|e| e.to_string()), now);
            }
            Step::Forget => {
                let forgotten = self.data.remove(DIRECTORY, FILE);
                if let Err(e) = &forgotten {
                    log!("router: taking the tunnel's config away: {e}");
                }
                machine.take_forgotten(&Library, forgotten.is_ok(), now);
            }
            Step::Log(line) => log!("{line}"),
            Step::Wait(limit) => self.wait(machine, limit, now)?,
        }
        Ok(())
    }
}

fn work(shared: &Arc<Mailbox<State>>, data: &Data, online: &Online) -> io::Result<()> {
    let own_name = CString::new(OWN_INTERFACE)?;
    let own = iface::open_tun(&own_name)?;
    iface::write_ipv6(&own_name, TAG, &OFF_WRITES);
    let interface = CString::new(usb::host_interface()?)?;
    // The host's link carries IPv4 alone, and the kernel sends nothing of its own over it.
    iface::write_ipv6(&interface, TAG, &OFF_WRITES);
    let hardware = iface::hardware_address(&interface)?;
    iface::up(&interface)?;
    let host = iface::open_packets_on(&interface, iface::EVERY_PROTOCOL, libc::SOCK_RAW)?;
    let events = iface::route_events(libc::RTMGRP_LINK)?;
    let mut epoll = Epoll::new()?;
    epoll.add(shared.nudge_fd(), NUDGE)?;
    epoll.add(events.as_raw_fd(), LINK)?;
    epoll.add(host.as_raw_fd(), HOST)?;
    epoll.add(own.as_raw_fd(), OWN)?;
    let kept = data.wait_decided().then(|| read_config(data)).flatten();
    let mut machine = Machine::new(hardware, kept);
    machine.take_link(&Library, iface::is_running(&interface)?, clocks().0);
    let mut worker = Worker {
        shared,
        data,
        online,
        epoll,
        interface,
        events,
        host,
        own,
        asking: None,
        hold: None,
        down: None,
        lte: None,
        peer: None,
        relay: None,
        relayed: None,
        translation: None,
        ready: Vec::new(),
    };
    loop {
        let (now, utc) = clocks();
        let step = machine.next(&Library, now, utc);
        worker.act(&mut machine, step, (now, utc))?;
    }
}

/// The main loop's handle of the router's thread, which lends a host on the cable the modem's connection.
pub struct Router {
    shared: Arc<Mailbox<State>>,
}

impl Router {
    /// Starts the thread, which keeps the tunnel's config on `data` and holds the network through `online`.
    pub fn start(data: Data, online: Online) -> io::Result<Router> {
        let shared = Arc::new(Mailbox::new(State::default())?);
        let worker = Arc::clone(&shared);
        thread::Builder::new().name(TAG.into()).spawn(move || {
            if let Err(e) = work(&worker, &data, &online) {
                log!("router: the thread ends: {e}");
            }
            worker.board.lock().end_thread();
            worker.board.raise();
        })?;
        Ok(Router { shared })
    }

    /// Readable when the router's report has news, or the radio is to be told anew whether stays are routed.
    pub fn fd(&self) -> RawFd {
        self.shared.board.fd()
    }

    /// Sets whether a host on the cable is lent the modem's connection, and whether its packets go through the tunnel alone; the thread follows.
    pub fn want(&self, is_wanted: bool, uses_tunnel: bool) {
        self.shared.tell(|state| state.want(is_wanted, uses_tunnel));
    }

    /// Tells the thread whether the radio is asked to route every stay, from when on the stay it asks for comes routed.
    pub fn set_route_asked(&self, is_asked: bool) {
        self.shared.tell(|state| state.set_route_asked(is_asked));
    }

    /// Hands the thread an order: a config to keep, or the kept one to forget.
    pub fn ask(&self, order: Order) {
        self.shared.board.tell(|state| state.order(order));
        self.shared.nudge();
    }

    /// Takes the thread's report.
    pub fn latest(&self) -> Report {
        self.shared.board.take(State::take_report)
    }

    /// True while a host's link has every stay made over the modem and routed.
    pub fn is_routing(&self) -> bool {
        self.shared.board.lock().is_routing()
    }

    /// True while no host is served and no order waits.
    pub fn is_off(&self) -> bool {
        self.shared.board.lock().is_off()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::radio::tests::without_networks;
    use r1_funcore::domain::router::{Asker, Standing};
    use std::net::Ipv4Addr;

    #[test]
    fn no_adapter_nothing_routed() {
        let radio = without_networks();
        let router = Router::start(Data::unusable(), radio.online()).unwrap();
        let mut epoll = Epoll::with_fd(router.fd());
        router.want(true, false);
        let mut standing = None;
        while standing != Some(Standing::Absent) {
            assert_eq!(epoll.wait(Some(Duration::from_secs(10))).unwrap(), vec![7], "the thread tells how it stands");
            standing = router.latest().standing.or(standing);
        }
        let key = "ERERERERERERERERERERERERERERERERERERERERERE=";
        let text =
            format!("private {key}\naddress 10.2.0.2\ndns 10.2.0.1\npeer {key}\nendpoint vpn.example.org:51820\n");
        router.ask(Order::Keep(read_kept(&text).unwrap(), Asker::Console));
        assert_eq!(epoll.wait(Some(Duration::from_secs(10))).unwrap(), vec![7], "a config handed over is answered");
        assert!(matches!(router.latest().store[..], [(Asker::Console, Err(_))]));
        assert!(
            !router.is_routing() && router.is_off(),
            "here without the gadget's network function, or the leave to make an interface, no stay is ever routed"
        );
    }

    #[test]
    fn peer_first_reachable_address() {
        let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let peer = connect(&[address]).unwrap();
        send(peer.as_raw_fd(), [b"wo", b"rd"], "the peer");
        let mut word = [0u8; 8];
        let count = listener.recv(&mut word).unwrap();
        assert_eq!(&word[..count], b"word", "a datagram for the peer reaches it, its two parts as one");
        let mut count = 0;
        drain(peer.as_raw_fd(), "the peer", |_| count += 1);
        assert_eq!(count, 0, "a socket that holds nothing gives nothing, and does not wait");
        listener.send_to(b"answer", peer.local_addr().unwrap()).unwrap();
        let mut answers = Vec::new();
        while answers.is_empty() {
            drain(peer.as_raw_fd(), "the peer", |datagram| answers.push(datagram.to_vec()));
        }
        assert_eq!(answers, [b"answer".to_vec()], "what the peer sends is read whole, a datagram a call");
        assert_eq!(connect(&[]).map(drop).map_err(|e| e.kind()), Err(io::ErrorKind::NotFound));
    }
}
