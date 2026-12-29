use super::super::Account;
use crate::net::websocket::{Incoming, Socket};
use crate::{log, sys};
use r1_funcore::codec::http::Target;
use r1_funcore::net::websocket::{Kind, Message};
use r1_funcore::openai::deepinfra::heard::{
    ADDRESS, Heard, TIMEOUT, Uplink, Words, micros, session_start, to_log_line,
};
use r1_funcore::openai::deepinfra::names::entry;
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::parse_target;
use r1_funcore::openai::transcript::Subject;
use std::io;
use std::os::fd::RawFd;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError, sync_channel};
use std::time::{Duration, Instant};

/// What takes a microphone's samples while a recording runs, and ends with it as it is dropped.
pub type Ear = Box<dyn FnMut(&[i16]) + Send>;

// The microphone's samples handed over at once are a tenth of a second; the microphone waits for nobody, so past ten seconds that no one took the words miss some.
const PER_SECOND: usize = 10;
const WAITING: usize = 100;
const TICK: Duration = Duration::from_millis(100);
// The messages read between two blocks of sound.
const MOST_READ: usize = 32;

/// An ear for a recording of samples at `rate`, whose words `show` is told as they are said, all of them so far each time, while `is_on` says that the recording is meant for them; none where the owner's provider is not DeepInfra or the live words are off. Whatever goes wrong with them, there are none, and the log tells why.
pub fn listen(
    account: &Account,
    (subject, rate): (Subject, u32),
    is_on: impl Fn() -> bool + Send + 'static,
    show: impl Fn(&str) + Send + 'static,
) -> Option<Ear> {
    if !account.has_live_words() {
        return None;
    }
    let target = parse_target(ADDRESS).ok()?;
    listen_at(account, target, (subject, rate), is_on, show)
}

fn listen_at(
    account: &Account,
    target: Target,
    (subject, rate): (Subject, u32),
    is_on: impl Fn() -> bool + Send + 'static,
    show: impl Fn(&str) + Send + 'static,
) -> Option<Ear> {
    let (sender, sound) = sync_channel(WAITING);
    let account = account.clone();
    let heard = sys::spawn_background("live words", move || {
        if let Err(fault) = hear(&account, &target, (subject, rate), &sound, &is_on, &show) {
            log!("deepinfra: no live words: {fault}");
        }
    });
    heard.inspect_err(|e| log!("deepinfra: no live words: {e}")).ok()?;
    Some(to_ear(sender, rate as usize / PER_SECOND))
}

fn to_ear(sender: SyncSender<Vec<i16>>, size: usize) -> Ear {
    let (mut sender, mut block) = (Some(sender), Vec::with_capacity(size));
    Box::new(move |samples| {
        let Some(open) = &sender else { return };
        block.extend_from_slice(samples);
        if block.len() >= size {
            let full = std::mem::replace(&mut block, Vec::with_capacity(size));
            if let Err(TrySendError::Disconnected(_)) = open.try_send(full) {
                sender = None;
            }
        }
    })
}

// Takes the sound that waits; false once the recording is over.
fn take_waiting(sound: &Receiver<Vec<i16>>, uplink: &mut Uplink) -> bool {
    loop {
        match sound.try_recv() {
            Ok(block) => uplink.add(&block),
            Err(e) => return e == TryRecvError::Empty,
        }
    }
}

fn hear(
    account: &Account,
    target: &Target,
    (subject, rate): (Subject, u32),
    sound: &Receiver<Vec<i16>>,
    is_on: &impl Fn() -> bool,
    show: &impl Fn(&str),
) -> Result<(), Fault> {
    let mut uplink = Uplink::new(rate);
    // The session is opened as the button is known to be held, and what was said before goes first.
    while !is_on() {
        let Ok(block) = sound.recv() else { return Ok(()) };
        uplink.add(&block);
    }
    let key = account.paying_to(KeyKind::DeepInfra)?;
    let hold = account.hold_quietly()?;
    if !take_waiting(sound, &mut uplink) {
        return Ok(());
    }
    let mut socket = key.open(target, TIMEOUT, hold.down())?;
    let open = Instant::now();
    let result = converse(&mut socket, sound, (&mut uplink, open), is_on, show);
    let seconds = uplink.seconds(open.elapsed());
    socket.close();
    account.add(|ledger, year, month| {
        ledger.add(year, month, entry(subject), micros(seconds));
        true
    });
    log!("{}", to_log_line(seconds, result?.as_deref()));
    Ok(())
}

// The bytes sent on the socket that the other end has not taken yet.
fn unsent(socket: RawFd) -> io::Result<usize> {
    let mut count: libc::c_int = 0;
    // Safety: the request writes one int.
    unsafe { sys::ioctl(socket, libc::TIOCOUTQ as u32, &raw mut count) }?;
    Ok(count.max(0) as usize)
}

// Sends the recording's sound and shows its words until it is over, or the service ends the session, whose reason is returned.
fn converse(
    socket: &mut Socket,
    sound: &Receiver<Vec<i16>>,
    (uplink, open): (&mut Uplink, Instant),
    is_on: &impl Fn() -> bool,
    show: &impl Fn(&str),
) -> Result<Option<String>, Fault> {
    socket.send(Kind::Text, session_start().as_bytes())?;
    let mut words = Words::default();
    loop {
        match sound.recv_timeout(TICK) {
            Ok(block) => uplink.add(&block),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(None),
        }
        while let Some(message) = uplink.next(open.elapsed()) {
            if Uplink::is_held_up(unsent(socket.fd())?) {
                // What waits is let go with the socket, and holds up nothing more.
                let at_once = libc::linger { l_onoff: 1, l_linger: 0 };
                sys::set_option(&socket.fd(), libc::SOL_SOCKET, libc::SO_LINGER, &at_once)?;
                return Err(Fault::Temporary("the network is too slow for them".into()));
            }
            socket.send(Kind::Text, message.as_bytes())?;
        }
        // A service that never pauses is left in time for the recording's end.
        for _ in 0..MOST_READ {
            let message = match socket.next_message(false, Message::text)? {
                Incoming::Message(message) => message,
                Incoming::Nothing => break,
                Incoming::Closed => return Ok(Some("closed".into())),
            };
            match words.take(&message) {
                Heard::Words if is_on() => words.text().iter().for_each(|text| show(text)),
                Heard::Words | Heard::Nothing => {}
                Heard::Over(reason) => return Ok(Some(reason)),
            }
            socket.give_back(message.into_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::failure::tests::ledger;
    use super::*;
    use crate::net::served::{Peer, listen as listen_on, serve};
    use crate::storage::Data;
    use crate::wifi::radio::tests::there;
    use r1_funcore::base::json::text_at;
    use r1_funcore::openai::account::Terms;
    use r1_funcore::openai::provider::Provider;
    use std::io::{Read, Write};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::thread;

    // An account DeepInfra works for, which finds the network there so many times.
    fn account(test: &str, times: u64) -> (Account, PathBuf) {
        let root = crate::storage::scratch(test);
        let account = Account::new(Data::with_root(&root), there(times));
        account.write_key(KeyKind::DeepInfra, "Fake0DeepInfraKey_-9").unwrap();
        account.set_terms(Terms { provider: Provider::DeepInfra, ..Terms::default() });
        (account, root)
    }

    const PATH: &str = "/v1/realtime";
    const RATE: u32 = 48_000;
    const TOLD: (Subject, u32) = (Subject::Conversation, RATE);
    const PATIENCE: Duration = Duration::from_secs(10);

    fn partial(text: &str) -> String {
        format!("{{\"type\":\"conversation.item.input_audio_transcription.delta\",\"transcript\":\"{text}\"}}")
    }

    // Speaks into the ear as a microphone does, until `is_over` says so.
    fn speak(ear: &mut Ear, mut is_over: impl FnMut() -> bool) {
        let start = Instant::now();
        while !is_over() {
            assert!(start.elapsed() < PATIENCE);
            ear(&[500; 960]);
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn shown() -> (Sender<String>, Receiver<String>) {
        mpsc::channel()
    }

    #[test]
    fn words_shown_while_said_and_the_session_booked() {
        let (account, root) = account("heard", 1);
        let (target, server) = serve(PATH, |connection| {
            let mut peer = Peer(connection);
            peer.greet();
            let (first, second) = (peer.read_text().unwrap(), peer.read_text().unwrap());
            peer.write_text(&partial("My cat"));
            // To the client's close, which the recording's end brings.
            while peer.read_text().is_some() {}
            [first, second].map(|message| text_at(&message, &["type"]).map(String::from).unwrap())
        });
        let (sender, words) = shown();
        let mut ear =
            listen_at(&account, target, TOLD, || true, move |text| sender.send(text.into()).unwrap()).unwrap();
        let mut heard = None;
        speak(&mut ear, || {
            heard = words.try_recv().ok();
            heard.is_some()
        });
        assert_eq!(heard.as_deref(), Some("My cat"));
        drop(ear);
        assert_eq!(server.join().unwrap(), ["session.update", "input_audio_buffer.append"]);
        assert!(words.recv_timeout(PATIENCE).is_err(), "its end says no more");
        let booked = |seconds| ledger(|ledger, y, m| ledger.add(y, m, entry(TOLD.0), micros(seconds)));
        let kept = account.ledger().unwrap();
        assert!((1..=10).any(|seconds| kept == booked(seconds)), "{kept:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nothing_opened_without_need() {
        let (account, root) = account("heard_not", 0);
        let (target, listener) = listen_on(PATH);
        listener.set_nonblocking(true).unwrap();
        let spoken = |is_on: bool, ms: u64| {
            let (sender, words) = shown();
            let show = move |text: &str| sender.send(text.into()).unwrap();
            let mut ear = listen_at(&account, target.clone(), TOLD, move || is_on, show).unwrap();
            let start = Instant::now();
            speak(&mut ear, || start.elapsed() > Duration::from_millis(ms));
            drop(ear);
            assert!(words.recv_timeout(PATIENCE).is_err(), "the thread is over, and showed nothing");
        };
        spoken(false, 600);
        account.set_terms(Terms { provider: Provider::DeepInfra, limit: Some(0), ..Terms::default() });
        spoken(true, 600);
        assert!(listener.accept().is_err(), "nobody called");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_ear_with_another_service_or_switched_off() {
        let (account, root) = account("heard_off", 0);
        let has_ear = |terms: Terms| {
            account.set_terms(terms);
            listen(&account, TOLD, || false, |_| {}).is_some()
        };
        let deepinfra = Terms { provider: Provider::DeepInfra, ..Terms::default() };
        assert!(has_ear(deepinfra));
        assert!(!has_ear(Terms { has_live_words: false, ..deepinfra }) && !has_ear(Terms::default()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn service_that_refuses_or_ends_costs_the_words_alone() {
        let (account, root) = account("heard_refused", 2);
        let (target, server) = serve(PATH, |connection| {
            let mut peer = Peer(connection);
            peer.greet();
            peer.write_text("{\"type\":\"error\",\"error\":{\"code\":\"audio_backlog\"}}");
            while peer.read_text().is_some() {}
        });
        // Hung up on, not left waiting: the opening ends at once.
        let (refusing, refused) = serve(PATH, drop);
        for target in [target, refusing] {
            let (sender, words) = shown();
            let is_over = Arc::new(AtomicBool::new(false));
            let over = Arc::clone(&is_over);
            let mut ear =
                listen_at(&account, target, TOLD, || true, move |text| sender.send(text.into()).unwrap()).unwrap();
            let watch = thread::spawn(move || {
                let end = words.recv_timeout(PATIENCE);
                over.store(true, Ordering::Relaxed);
                end
            });
            speak(&mut ear, || is_over.load(Ordering::Relaxed));
            assert_eq!(
                watch.join().unwrap(),
                Err(RecvTimeoutError::Disconnected),
                "the thread is over, and showed nothing"
            );
            // The microphone goes on, and waits for nobody.
            (0..500).for_each(|_| ear(&[500; 960]));
        }
        server.join().unwrap();
        refused.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn network_too_slow_ends_the_session() {
        let (account, root) = account("heard_slow", 1);
        let (release, released) = mpsc::channel::<()>();
        let (target, server) = serve(PATH, move |connection| {
            let mut peer = Peer(connection);
            peer.greet();
            // Nothing is taken off the socket.
            released.recv().unwrap();
            peer.0.read_to_end(&mut Vec::new())
        });
        let (sender, words) = shown();
        let mut ear =
            listen_at(&account, target, TOLD, || true, move |text| sender.send(text.into()).unwrap()).unwrap();
        speak(&mut ear, || words.try_recv() == Err(TryRecvError::Disconnected));
        release.send(()).unwrap();
        assert_eq!(server.join().unwrap().unwrap_err().kind(), io::ErrorKind::ConnectionReset, "what waited is let go");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn service_that_never_pauses_ends_with_the_recording() {
        let (account, root) = account("heard_flood", 1);
        let (target, server) = serve(PATH, |connection| {
            let mut peer = Peer(connection);
            peer.greet();
            let text = partial("My cat");
            let frames = [&[0x81, text.len() as u8], text.as_bytes()].concat().repeat(200);
            while peer.0.write_all(&frames).is_ok() {}
        });
        let (sender, words) = shown();
        let mut ear = listen_at(&account, target, TOLD, || true, move |text| drop(sender.send(text.into()))).unwrap();
        speak(&mut ear, || words.try_recv().is_ok());
        drop(ear);
        let end = Instant::now();
        while words.recv_timeout(PATIENCE) != Err(RecvTimeoutError::Disconnected) {
            assert!(end.elapsed() < PATIENCE, "the session goes on after its recording");
        }
        server.join().unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn microphone_waits_for_nobody() {
        let (sender, sound) = sync_channel(1);
        let mut ear = to_ear(sender, 2);
        (0..10).for_each(|_| ear(&[1, 2, 3]));
        assert_eq!(sound.try_iter().collect::<Vec<_>>(), [vec![1, 2, 3]], "what finds no room is let go");
    }
}
