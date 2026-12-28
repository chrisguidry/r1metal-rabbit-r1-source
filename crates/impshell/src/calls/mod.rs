mod far;
mod pictures;
mod stream;

use crate::crypto::Library;
use crate::log;
use crate::net::{dial, web};
use crate::sound::{self, Capture, Played, SoundStream};
use crate::storage::logs;
use crate::sync::Mailbox;
use crate::sys::{self, Epoll, Wake, iface};
use crate::wifi::radio::{Asking, Hold, Online};
use r1_funcore::base::handoff::Latch;
use r1_funcore::base::pixel::PixelFormat;
use r1_funcore::domain::calls::state::{Answer, Report, State};
use r1_funcore::domain::calls::{Machine, Order, Step};
use r1_funcore::domain::camera::CallPicture;
use r1_funcore::domain::signal::state::CallReport;
use r1_funcore::gfx::Picture;
use r1_funcore::hw::GOVERNED;
use r1_funcore::hw::sound::call::{Microphone, Packet, Sound, Speaker};
use r1_funcore::hw::sound::card;
use r1_funcore::logs::snapshot::{CALL_END, CALL_START};
use r1_funcore::net::MTU;
use r1_funcore::net::ice::Socket;
use r1_funcore::signal::hosts::Request;
use std::io;
use std::mem;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use stream::Stream;

const NUDGE: u64 = 0;
const DOWN: u64 = 1;
const SOUND: u64 = 2;
const ADDRESSES: u64 = 3;
// The token before those the call's sockets are watched by, each socket the next.
const SOCKETS: u64 = 4;
const TAG: &str = "calls";
const FETCH_TAG: &str = "call requests";
const HOLD_TAG: &str = "call hold";

// Tells the board as an error ends the calls' thread that no call stands and no picture goes, and wakes the main loop and the pictures' threads for it.
struct Exit<'a>(&'a Mailbox<State>);

impl Drop for Exit<'_> {
    fn drop(&mut self) {
        let board = &self.0.board;
        board.lock().end_thread();
        board.raise();
        board.notify();
    }
}

// The paced clock's time, and the wall clock's in milliseconds.
fn clocks() -> (Duration, u64) {
    (sys::boottime(), sys::realtime_ms())
}

enum Wire {
    Datagrams(UdpSocket),
    Stream(Stream),
}

// A socket of the call's agent, by the agent's name for it and the token it is watched by.
struct Open {
    socket: Socket,
    token: u64,
    wire: Wire,
    // The error of the last datagram told as not sent.
    fault: Latch<Option<i32>>,
}

impl Open {
    fn fd(&self) -> RawFd {
        match &self.wire {
            Wire::Datagrams(udp) => udp.as_raw_fd(),
            Wire::Stream(stream) => stream.fd(),
        }
    }
}

// A call's sound while it is talked in: what passes between the card's two threads and this one, under a lock that lends its holder a waiter's priority, as this thread runs under the drawing one and the card's threads above it; the packets taken from it, whose buffers go back; and the microphone and the speaker, which stop as it is let go of.
struct Live {
    sound: Arc<sys::PiMutex<Sound>>,
    packets: Vec<Packet>,
    _capture: SoundStream,
    _playback: SoundStream,
}

struct Worker<'a> {
    shared: &'a Arc<Mailbox<State>>,
    online: &'a Online,
    epoll: Epoll,
    asking: Option<Asking>,
    hold: Option<Hold>,
    // The kernel's news of the device's IPv6 addresses, watched while the hold stands.
    events: Option<OwnedFd>,
    opens: Vec<Open>,
    tokens: u64,
    // Raised by the microphone's thread where a packet of its sound waits.
    recorded: Arc<Wake>,
    live: Option<Live>,
    ready: Vec<u64>,
    // What a stream gave at its last readiness, kept for the next.
    bytes: Vec<u8>,
}

impl Worker<'_> {
    // Starts the microphone and the speaker on a sound of the call's own: each thread works on its side outside the lock and reads its clock beside the card's delay, so that neither waits on the other's work and its lateness moves no stamp; what is recorded wakes this thread a packet at a time.
    fn start_sound(&mut self) -> io::Result<()> {
        let sound = Arc::new(sys::PiMutex::new(Sound::default())?);
        let (taken, recorded, mut microphone) = (Arc::clone(&sound), Arc::clone(&self.recorded), Microphone::default());
        let capture = sound::capture(card::RATE, move |capture| match capture {
            Capture::Samples(block, delay) => {
                let now = clocks().0;
                microphone.take(&mut taken.lock());
                microphone.record(block, now, delay);
                if microphone.give(&mut taken.lock()) {
                    recorded.raise();
                }
            }
            Capture::Gap(samples) => microphone.lose(samples),
            Capture::Start(_) => sound::prioritize(TAG, "the microphone's"),
            Capture::End => {}
        })?;
        let (played, heard) = (Arc::clone(&sound), Arc::clone(&sound));
        let mut speaker = Speaker::default();
        let playback = sound::play_heard(
            move |block, delay| {
                let now = clocks().0;
                speaker.exchange(&mut played.lock(), now, delay);
                speaker.play(now, delay, block);
                true
            },
            move |played| match played {
                Played::Start => sound::prioritize(TAG, "the speaker's"),
                Played::Block(block) => heard.lock().hear(block),
                Played::Underrun => heard.lock().note_underrun(),
            },
        )?;
        self.live = Some(Live { sound, packets: Vec::new(), _capture: capture, _playback: playback });
        Ok(())
    }

    // Stops the call's sound, and logs what came of it and what the pictures cost as they stop with it.
    fn stop_sound(&mut self) {
        let lines = self.live.take().map(|live| live.sound.lock().to_lines()).unwrap_or_default();
        let figures = self.shared.board.lock().take_figures();
        lines.iter().chain(&figures.to_lines()).for_each(|line| log!("{line}"));
    }

    // Hands the machine a copy of the packets of the microphone's sound that wait, made outside the lock, and gives theirs back, so that the microphone's thread codes into their buffers and takes no memory.
    fn take_sound(&mut self, machine: &mut Machine) {
        self.recorded.clear();
        let packets = self.live.as_mut().map(|live| {
            live.sound.lock().take_packets(&mut live.packets);
            let copies = live.packets.clone();
            live.sound.lock().give_back(&mut live.packets);
            copies
        });
        machine.take_sound(&Library, packets.unwrap_or_default(), clocks().0);
    }

    // Lets go of the hold, and of an asking for one not yet taken.
    fn release(&mut self) {
        self.asking = None;
        if let Some(hold) = self.hold.take()
            && let Err(e) = self.epoll.remove(hold.down().fd())
        {
            log!("calls: ending the watch of the stay's end: {e}");
        }
        if let Some(events) = self.events.take()
            && let Err(e) = self.epoll.remove(events.as_raw_fd())
        {
            log!("calls: ending the watch of the stay's addresses: {e}");
        }
    }

    // Asks for the network on a thread beside this one, which tells the board once the radio has answered, so that this thread waits on no answer of the radio's; true where it is asked.
    fn ask_hold(&mut self, number: u32) -> bool {
        self.release();
        let shared = Arc::clone(self.shared);
        let asked = self.online.ask(HOLD_TAG, move || shared.hand(|state| state.add_answer(Answer::Held(number))));
        self.asking = asked.inspect_err(|e| log!("calls: the thread of the hold: {e}")).ok();
        self.asking.is_some()
    }

    // Takes the hold the asking came to; none where it came to none.
    fn take_asked(&mut self) -> Option<Hold> {
        let held = self.asking.take().map(Asking::take)?;
        held.inspect_err(|fault| log!("calls: no stay in a network: {fault}")).ok()
    }

    // Keeps the hold for the call and watches for its stay's end and for a change of its IPv6 addresses.
    fn keep(&mut self, hold: Hold) {
        if let Err(e) = self.epoll.add(hold.down().fd(), DOWN) {
            log!("calls: watching the stay's end: {e}");
        }
        self.hold = Some(hold);
        let watched = iface::route_events(libc::RTMGRP_IPV6_IFADDR)
            .and_then(|events| self.epoll.add(events.as_raw_fd(), ADDRESSES).map(|()| events));
        self.events = watched.inspect_err(|e| log!("calls: watching the stay's addresses: {e}")).ok();
    }

    // Asks the calling server a request on a thread beside this one under a share of the hold, so that the stay stands while it is asked and this thread waits on no answer; what came of it is told on the board.
    fn fetch(&self, number: u32, request: Request<'static>) {
        let Some(hold) = self.hold.as_ref().map(Hold::share) else {
            log!("calls: no stay for a request of the calling server");
            return self.shared.hand(|state| state.add_answer(Answer::Fetched(number, None)));
        };
        let shared = Arc::clone(self.shared);
        let asked = thread::Builder::new().name(FETCH_TAG.into()).spawn(move || {
            // A request waits on the network and is no real-time work, which its starter's priority would make it.
            if let Err(e) = sys::reset_scheduling() {
                log!("calls: a request's scheduling: {e}");
            }
            let answer = web::ask_request(&request, hold.down());
            let answer = answer.inspect_err(|e| log!("calls: a request of the calling server: {e}")).ok();
            shared.hand(|state| state.add_answer(Answer::Fetched(number, answer)));
        });
        if let Err(e) = asked {
            log!("calls: the thread of a request: {e}");
            self.shared.hand(|state| state.add_answer(Answer::Fetched(number, None)));
        }
    }

    // Watches a socket of the agent's under a token of its own, which it gives back.
    fn watch(&mut self, socket: Socket, wire: Wire) -> io::Result<u64> {
        self.tokens += 1;
        let open = Open { socket, token: SOCKETS + self.tokens, wire, fault: Latch::default() };
        self.epoll.add(open.fd(), open.token)?;
        self.opens.push(open);
        Ok(SOCKETS + self.tokens)
    }

    // Opens a socket of the agent's on an address of the device's, any port, whose calls never wait: where it is bound.
    fn bind(&mut self, socket: Socket, local: IpAddr) -> io::Result<SocketAddr> {
        let udp = UdpSocket::bind((local, 0))?;
        udp.set_nonblocking(true)?;
        let bound = udp.local_addr()?;
        self.watch(socket, Wire::Datagrams(udp))?;
        Ok(bound)
    }

    // Begins a stream of the agent's from an address of the device's to a far one, under TLS where the server is named, watched for the connection to come.
    fn connect(&mut self, socket: Socket, local: IpAddr, far: &SocketAddr, name: Option<&str>) -> io::Result<()> {
        let stream = Stream::begin(local, far, name)?;
        let fd = stream.fd();
        let token = self.watch(socket, Wire::Stream(stream))?;
        self.epoll.set_writable(fd, token, true)
    }

    fn close(&mut self, socket: Socket) {
        let Some(at) = self.opens.iter().position(|open| open.socket == socket) else { return };
        let open = self.opens.swap_remove(at);
        if let Err(e) = self.epoll.remove(open.fd()) {
            log!("calls: ending the watch of a socket: {e}");
        }
        if let Wire::Stream(stream) = open.wire {
            stream.close();
        }
    }

    // Sends a datagram from a socket; one there is no room for now is dropped, as a link drops it, and any other error is told where it is not the one the socket told last.
    fn send(&mut self, socket: Socket, to: SocketAddr, datagram: &[u8]) {
        let Some(open) = self.opens.iter_mut().find(|open| open.socket == socket) else { return };
        let Wire::Datagrams(udp) = &open.wire else { return };
        if let Err(e) = udp.send_to(datagram, to)
            && e.kind() != io::ErrorKind::WouldBlock
            && e.raw_os_error() != Some(libc::ENOBUFS)
            && open.fault.change(e.raw_os_error()).is_some()
        {
            log!("calls: a datagram not sent: {e}");
        }
    }

    // Writes bytes to a stream, which is watched for room while some wait; a stream that broke is over.
    fn write(&mut self, machine: &mut Machine, socket: Socket, bytes: &[u8]) {
        let Some(open) = self.opens.iter_mut().find(|open| open.socket == socket) else { return };
        let Wire::Stream(stream) = &mut open.wire else { return };
        let (fd, token) = (stream.fd(), open.token);
        let watched = stream.write(bytes).and_then(|is_waiting| self.epoll.set_writable(fd, token, is_waiting));
        if let Err(e) = watched {
            log!("calls: a stream broke: {e}");
            machine.take_closed(socket);
            self.close(socket);
        }
    }

    // Reads what a socket of datagrams holds, a datagram a call, and hands each to the machine.
    fn drain(&self, machine: &mut Machine, token: u64, now: Duration) {
        let Some(open) = self.opens.iter().find(|open| open.token == token) else { return };
        let Wire::Datagrams(udp) = &open.wire else { return };
        let mut datagram = [0u8; MTU];
        loop {
            match udp.recv_from(&mut datagram) {
                Ok((count, from)) => machine.take_datagram(&Library, open.socket, from, &datagram[..count], now),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) => return log!("calls: reading a socket: {e}"),
            }
        }
    }

    // Serves a stream that is ready: its connection told the machine once it has come or failed, what it holds read and handed on, what waits for room sent; a stream that ended or broke is over.
    fn serve_stream(&mut self, machine: &mut Machine, token: u64, now: Duration) {
        let Some(open) = self.opens.iter_mut().find(|open| open.token == token) else { return };
        let Wire::Stream(stream) = &mut open.wire else { return };
        let (socket, fd) = (open.socket, stream.fd());
        match stream.take_connected() {
            Ok(Some(local)) => machine.take_connected(&Library, socket, Some(local), now),
            Ok(None) => {}
            Err(e) => {
                log!("calls: a stream not connected: {e}");
                machine.take_connected(&Library, socket, None, now);
                return self.close(socket);
            }
        }
        self.bytes.clear();
        let read = stream.read(&mut self.bytes);
        machine.take_stream(&Library, socket, &self.bytes, now);
        let kept = read.and_then(|is_open| if is_open { stream.flush().map(Some) } else { Ok(None) });
        let watched = kept.and_then(|waits| match waits {
            Some(is_waiting) => self.epoll.set_writable(fd, token, is_waiting).map(|()| true),
            None => Ok(false),
        });
        if let Err(e) = &watched {
            log!("calls: a stream broke: {e}");
        }
        if !watched.unwrap_or(false) {
            machine.take_closed(socket);
            self.close(socket);
        }
    }

    fn take_wishes(&self, machine: &mut Machine) {
        let (now, wall) = clocks();
        let wishes = self.shared.take(State::take_wishes);
        machine.take_wishes(&Library, wishes, now, wall);
    }

    fn take_ready(&mut self, machine: &mut Machine, token: u64) {
        match token {
            NUDGE => self.take_wishes(machine),
            DOWN => {
                self.release();
                machine.take_down();
            }
            SOUND => self.take_sound(machine),
            ADDRESSES => {
                self.events.iter().for_each(iface::drain);
                machine.note_addresses();
            }
            token => {
                self.drain(machine, token, clocks().0);
                self.serve_stream(machine, token, clocks().0);
            }
        }
    }

    fn wait(&mut self, machine: &mut Machine, limit: Option<Duration>) -> io::Result<()> {
        let board = &self.shared.board;
        let (has_picture_news, has_news) = machine.leave(&mut board.lock());
        if has_picture_news {
            board.notify();
        }
        if has_news {
            board.raise();
        }
        self.epoll.wait_into(limit, &mut self.ready)?;
        let ready = mem::take(&mut self.ready);
        for &token in &ready {
            self.take_ready(machine, token);
        }
        self.ready = ready;
        Ok(())
    }

    // Does a step at the times it was given at, the paced clock's and the wall clock's.
    fn act(&mut self, machine: &mut Machine, step: Step, (now, wall): (Duration, u64)) -> io::Result<()> {
        match step {
            Step::Hold(number) => {
                if !self.ask_hold(number) {
                    machine.take_hold(&Library, number, false, now, wall);
                }
            }
            Step::TakeHold(number) => {
                let hold = self.take_asked();
                if machine.take_hold(&Library, number, hold.is_some(), now, wall) {
                    hold.into_iter().for_each(|hold| self.keep(hold));
                }
            }
            Step::Release => self.release(),
            Step::Addresses => {
                let addresses = self.hold.as_ref().map(|hold| dial::local_addresses(hold.down())).unwrap_or_default();
                machine.take_addresses(&Library, addresses, now, wall);
            }
            Step::Bind { socket, local } => {
                let bound = self.bind(socket, local).inspect_err(|e| log!("calls: opening a socket: {e}")).ok();
                machine.take_bound(&Library, socket, bound, now);
            }
            Step::Connect { socket, local, far, name } => {
                if let Err(e) = self.connect(socket, local, &far, name.as_deref()) {
                    log!("calls: beginning a stream: {e}");
                    self.close(socket);
                    machine.take_connected(&Library, socket, None, now);
                }
            }
            Step::Send { socket, to, datagram } => self.send(socket, to, &datagram),
            Step::Write { socket, bytes } => self.write(machine, socket, &bytes),
            Step::Close(socket) => self.close(socket),
            Step::Sound(true) => {
                logs::snapshot(CALL_START);
                let started = self.start_sound().inspect_err(|e| log!("calls: the microphone and the speaker: {e}"));
                machine.take_sounding(&Library, started.is_ok(), now, wall);
            }
            Step::Sound(false) => {
                self.stop_sound();
                logs::snapshot(CALL_END);
            }
            Step::Mute(is_muted) => {
                self.live.iter().for_each(|live| live.sound.lock().set_muted(is_muted));
            }
            Step::Hear { member, sequence, timestamp, payload } => {
                self.live.iter().for_each(|live| live.sound.lock().push(member, sequence, timestamp, now, &payload));
            }
            Step::Fetch { number, request } => self.fetch(number, request),
            Step::Log(line) => log!("{line}"),
            Step::Wait(limit) => self.wait(machine, limit)?,
        }
        Ok(())
    }
}

fn work(shared: &Arc<Mailbox<State>>, online: &Online, epoll: Epoll, recorded: Arc<Wake>) -> io::Result<()> {
    let mut worker = Worker {
        shared,
        online,
        epoll,
        asking: None,
        hold: None,
        events: None,
        opens: Vec::new(),
        tokens: 0,
        recorded,
        live: None,
        ready: Vec::new(),
        bytes: Vec::new(),
    };
    // A call's packets wait behind no ordinary thread, the pictures' encoder among them; the governor clocks the core.
    if let Err(e) = sys::set_worker_priority(GOVERNED) {
        log!("calls: the thread's priority: {e}");
    }
    let mut machine = Machine::default();
    loop {
        let (now, wall) = clocks();
        let step = machine.next(&Library, now, wall);
        worker.act(&mut machine, step, (now, wall))?;
    }
}

/// The main loop's handle of the calls' thread, which carries Signal's calls.
pub struct Calls {
    shared: Arc<Mailbox<State>>,
}

impl Calls {
    /// Starts the threads: the calls' thread, which holds the network through `online` while a call stands, the pictures' thread, and the far pictures' thread, which makes the far side's pictures in `format`.
    pub fn start(online: Online, format: PixelFormat) -> io::Result<Calls> {
        let shared = Arc::new(Mailbox::new(State::new(format))?);
        let (mut epoll, recorded) = (Epoll::new()?, Arc::new(Wake::new()?));
        epoll.add(shared.nudge_fd(), NUDGE)?;
        epoll.add(recorded.fd(), SOUND)?;
        let worker = Arc::clone(&shared);
        thread::Builder::new().name(TAG.into()).spawn(move || {
            let _exit = Exit(&worker);
            if let Err(e) = work(&worker, &online, epoll, recorded) {
                log!("calls: the thread ends: {e}");
            }
        })?;
        let coder = Arc::clone(&shared);
        thread::Builder::new().name(pictures::TAG.into()).spawn(move || pictures::run(&coder))?;
        let decoder = Arc::clone(&shared);
        thread::Builder::new().name(far::TAG.into()).spawn(move || far::run(&decoder))?;
        Ok(Calls { shared })
    }

    /// Readable when the calls' report has news.
    pub fn fd(&self) -> RawFd {
        self.shared.board.fd()
    }

    /// Hands the thread what the owner asks of a call.
    pub fn ask(&self, order: Order) {
        self.shared.hand(|state| state.order(order));
    }

    /// Takes out of Signal's report what is the call layer's, and wakes the thread for it.
    pub fn take_news(&self, report: &mut CallReport) {
        self.shared.tell(|state| state.take_news(report));
    }

    /// Sets the room the far side's picture is fitted to.
    pub fn want(&self, room: (usize, usize)) {
        self.shared.board.lock().want(room);
    }

    /// True while the camera is to make a picture of each frame of its stream for the far side.
    pub fn wants_picture(&self) -> bool {
        self.shared.board.lock().wants_picture()
    }

    /// Swaps in the camera's newest picture for the far side, which the pictures' thread codes once free, in the place of one that still waits; `picture` holds the old one.
    pub fn add_picture(&self, picture: &mut CallPicture) {
        self.shared.board.lock().add_picture(picture);
        self.shared.board.notify();
    }

    /// Takes the thread's report, the far side's newest picture swapped into `picture`.
    pub fn latest(&self, picture: &mut Picture) -> Report {
        self.shared.board.take(|state| state.take_report(picture))
    }

    /// True while a call stands, which holds Signal's socket for its signals.
    pub fn is_standing(&self) -> bool {
        self.shared.board.lock().is_standing()
    }

    /// True while no call stands and nothing waits for the thread.
    pub fn is_off(&self) -> bool {
        self.shared.board.lock().is_off()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::radio::tests::{unanswered, without_networks};
    use r1_funcore::domain::calls::{Ending, Phase};
    use r1_funcore::domain::cause::Cause;
    use r1_funcore::net::ice;
    use r1_funcore::signal::address::{Peer, ServiceId};
    use r1_funcore::signal::command::Command;
    use std::net::Ipv4Addr;

    #[test]
    fn no_network_no_call() {
        let radio = without_networks();
        let calls = Calls::start(radio.online(), PixelFormat::XRGB8888).unwrap();
        let mut epoll = Epoll::with_fd(calls.fd());
        assert!(calls.is_off() && !calls.is_standing());
        let peer = Peer::Contact(ServiceId::Aci([7; 16]));
        calls.ask(Order::Call { peer, name: None, is_video: false });
        let (mut phase, mut commands) = (None, Vec::new());
        while phase != Some(Phase::Ended(Ending::Failed(Cause::NoNetwork))) {
            epoll.wait(Some(Duration::from_secs(10))).unwrap();
            let report = calls.latest(&mut Picture::default());
            commands.extend(report.commands);
            phase = report.view.flatten().map(|view| view.phase).or(phase);
        }
        assert!(
            commands.contains(&Command::Relays) && calls.is_off(),
            "a call begun without a network asks Signal's thread for the relays, ends for want of a stay, and holds nothing"
        );
    }

    #[test]
    fn order_served_while_hold_asked() {
        let calls = Calls::start(unanswered(), PixelFormat::XRGB8888).unwrap();
        let mut epoll = Epoll::with_fd(calls.fd());
        let mut wait_for = |phase: Phase| {
            let mut seen = None;
            while seen != Some(phase) {
                assert_eq!(epoll.wait(Some(Duration::from_secs(10))).unwrap(), vec![7], "the thread tells its news");
                seen = calls.latest(&mut Picture::default()).view.flatten().map(|view| view.phase).or(seen);
            }
        };
        calls.ask(Order::Call { peer: Peer::Contact(ServiceId::Aci([7; 16])), name: None, is_video: false });
        wait_for(Phase::Calling);
        assert!(calls.is_standing(), "the call stands on the board while the radio has not answered its asking");
        calls.ask(Order::End);
        wait_for(Phase::Ended(Ending::HungUp));
        assert!(calls.is_off(), "an order given meanwhile is served: the call ended, and its asking let go of");
    }

    // Has `run` work with a worker that holds no stay and watches its nudge.
    fn with_worker(run: impl FnOnce(&mut Worker<'_>)) {
        let shared = Arc::new(Mailbox::new(State::new(PixelFormat::XRGB8888)).unwrap());
        let radio = without_networks();
        let online = radio.online();
        let (mut epoll, recorded) = (Epoll::new().unwrap(), Arc::new(Wake::new().unwrap()));
        epoll.add(shared.nudge_fd(), NUDGE).unwrap();
        run(&mut Worker {
            shared: &shared,
            online: &online,
            epoll,
            asking: None,
            hold: None,
            events: None,
            opens: Vec::new(),
            tokens: 0,
            recorded,
            live: None,
            ready: Vec::new(),
            bytes: Vec::new(),
        });
    }

    #[test]
    fn request_without_stay() {
        with_worker(|worker| {
            let request = Request::new("GET", "https://sfu.example/".into(), Vec::new(), Vec::new().into());
            worker.fetch(1, request);
            assert_eq!(
                worker.epoll.wait(Some(Duration::from_secs(10))).unwrap(),
                [NUDGE],
                "a request of the calling server without a stay is answered at once, and wakes the thread for it"
            );
        });
    }

    #[test]
    fn sockets_carry_datagrams() {
        with_worker(carry_datagrams);
    }

    fn carry_datagrams(worker: &mut Worker<'_>) {
        let far = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut agent = ice::Agent::new(&Library, ice::Role::Controlling, false).unwrap();
        agent.local(Ipv4Addr::LOCALHOST.into());
        let Some(ice::Step::Bind { socket, .. }) = agent.next(&Library, Duration::ZERO) else {
            panic!("an agent given an address asks for a socket on it")
        };
        let bound = worker.bind(socket, Ipv4Addr::LOCALHOST.into()).unwrap();
        worker.send(socket, far.local_addr().unwrap(), b"word");
        let mut word = [0u8; 8];
        let (count, from) = far.recv_from(&mut word).unwrap();
        assert_eq!(
            (&word[..count], from),
            (&b"word"[..], bound),
            "a datagram leaves from the address the socket is bound to"
        );
        far.send_to(b"answer", bound).unwrap();
        assert_eq!(
            worker.epoll.wait(Some(Duration::from_secs(10))).unwrap(),
            [SOCKETS + 1],
            "and one for it wakes the thread"
        );
        worker.close(socket);
        assert!(worker.opens.is_empty(), "closed, the socket is watched no more");
    }
}
