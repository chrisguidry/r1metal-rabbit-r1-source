mod dictation;
mod feed;
mod files;
mod pictures;
mod requests;

pub use dictation::Dictation;

use crate::crypto;
use crate::log;
use crate::power::alarm::Alarm;
use crate::storage::Data;
use crate::sync::Mailbox;
use crate::sys::{self, Epoll};
use crate::wifi::radio::{self, Hold, Online};
use r1_funcore::domain::transom::THREADS;
use r1_funcore::domain::transom::screens::{Command, Report, View};
use r1_funcore::domain::transom::state::{Errand, FETCH_LINE, Now, State, Step};
use r1_funcore::hw::power::alarm::Reason;
use r1_funcore::openai::fault::Fault;
use std::cell::RefCell;
use std::io;
use std::os::fd::RawFd;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const NUDGE: u64 = 1;
const ALARM: u64 = 2;
const HOLD_THREAD: &str = "transom hold";
// The longest the sending thread waits for the network: a device asleep is not kept up by a join that does not end.
const JOIN_LIMIT: Duration = Duration::from_secs(20);

type Shared = Mailbox<State>;

fn now() -> Now {
    Now { up_ms: sys::boottime_ms(), utc_ms: sys::realtime_ms() }
}

impl Shared {
    // Tells the main loop and the live feed's thread that the state may hold something for them.
    fn tell_others(&self) {
        self.board.raise();
        self.board.notify();
    }
}

// Holds the network, for which it waits so long and no longer; a hold that comes later is let go of as it comes.
fn join(online: &Online, limit: Duration) -> Result<Hold, Fault> {
    let (sender, receiver) = mpsc::channel();
    let asking = online.ask(HOLD_THREAD, move || {
        // No one listens once the wait is over.
        let _ = sender.send(());
    })?;
    match receiver.recv_timeout(limit) {
        Ok(()) => asking.take(),
        Err(e) => Err(Fault::Offline(e.to_string())),
    }
}

// The sending thread: it keeps the files, sends what the owner did, and fetches by the alarm.
struct Sender {
    shared: Arc<Shared>,
    online: Online,
    data: Data,
    alarm: Alarm,
    epoll: Epoll,
    // Held from one errand to the next, and let go of before a wait.
    hold: Option<Hold>,
}

impl Sender {
    fn run(&mut self) -> io::Error {
        let texts = files::read(&self.data);
        self.shared.board.lock().take_files(texts);
        self.shared.tell_others();
        loop {
            let step = self.shared.board.lock().next_step(now());
            match step {
                Step::Forget => {
                    let is_forgotten = files::forget(&self.data);
                    self.shared.board.lock().note_forgotten(is_forgotten, now());
                    self.shared.tell_others();
                }
                Step::Save(texts) => {
                    let unsaved = files::write(&self.data, &texts);
                    self.shared.board.lock().note_saved(&unsaved, now());
                    self.shared.tell_others();
                }
                Step::Ask(errand) => self.go(errand),
                Step::Draw => self.shared.board.lock().take_device(crypto::random()),
                Step::Tell => self.shared.board.raise(),
                Step::Wait { alarm_s, limit } => {
                    self.hold = None;
                    if let Err(e) = self.wait(alarm_s, limit) {
                        return e;
                    }
                }
            }
        }
    }

    fn go(&mut self, errand: Errand) {
        // The errand's time runs from here: the network is joined, the server reached and its answers read within it.
        let start = Instant::now();
        drop(self.hold.take_if(|hold| hold.down().is_raised()));
        let held = self.hold.take().map_or_else(|| join(&self.online, JOIN_LIMIT), Ok);
        let result = held.and_then(|hold| {
            let responses = requests::ask_all(&errand.requests, start, hold.down());
            self.hold = Some(hold);
            Ok(responses?)
        });
        if let Err(fault) = &result {
            log!("transom: {fault}");
        }
        self.shared.board.lock().take_answers(errand, result, now());
        self.shared.tell_others();
    }

    fn wait(&mut self, alarm_s: Option<u64>, limit: Option<Duration>) -> io::Result<()> {
        let is_set = self.alarm.arm(alarm_s).unwrap_or_else(|e| {
            log!("transom: the alarm: {e}");
            true
        });
        if !is_set {
            return Ok(());
        }
        let ready = self.epoll.wait(limit)?;
        if ready.contains(&ALARM) {
            self.alarm.acknowledge();
            if self.shared.board.lock().take_alarm(now()) {
                log!("{FETCH_LINE}");
                self.shared.board.raise();
            }
        }
        if ready.contains(&NUDGE) {
            self.shared.take(|_| ());
        }
        Ok(())
    }
}

/// The main loop's handle of transom's threads.
pub struct Transom {
    shared: Arc<Shared>,
    // What the threads were last told of the screens: nothing is told twice.
    wanted: RefCell<(View, bool)>,
}

impl Transom {
    /// Starts the thread that sends and fetches and the one that follows the live feed, with files on `data` and the server through `online`.
    pub fn start(data: Data, online: Online) -> io::Result<Transom> {
        let shared = Arc::new(Shared::new(State::default())?);
        let alarm = Alarm::new(Reason::TransomMessages)?;
        let mut epoll = Epoll::new()?;
        epoll.add_wakeup(alarm.fd(), ALARM)?;
        epoll.add(shared.nudge_fd(), NUDGE)?;
        let (thread, follower, way) = (Arc::clone(&shared), Arc::clone(&shared), online.clone());
        let mut sender = Sender { shared: Arc::clone(&shared), online, data, alarm, epoll, hold: None };
        sys::spawn_background(THREADS[0], move || {
            log!("transom: waiting: {}", sender.run());
            thread.board.lock().end_thread();
            thread.board.raise();
        })?;
        sys::spawn_background(THREADS[1], move || feed::follow(&follower, &way))?;
        Ok(Transom { shared, wanted: RefCell::new((View::Nothing, true)) })
    }

    /// Readable when there is something new for the screens.
    pub fn fd(&self) -> RawFd {
        self.shared.board.fd()
    }

    /// Hands on the screens' commands.
    pub fn ask(&self, commands: Vec<Command>) {
        if !commands.is_empty() {
            self.shared.tell(|state| state.take_commands(commands));
            self.shared.board.raise();
        }
    }

    /// Sets the transom screen that shows and whether the device is awake; true where that is news. Else nothing is locked for it, whose every pass of the main loop asks.
    pub fn want(&self, view: &View, is_awake: bool) -> bool {
        let is_known = |wanted: &(View, bool)| wanted.0 == *view && wanted.1 == is_awake;
        if is_known(&self.wanted.borrow()) {
            return false;
        }
        self.wanted.replace((view.clone(), is_awake));
        if self.shared.board.lock().set_wanted(view.clone(), is_awake, now()) {
            self.shared.nudge();
            self.shared.board.raise();
        }
        true
    }

    /// Hands the thread the radio's grant for what it does while the device sleeps.
    pub fn grant_radio(&self, _: &radio::Grant) {
        self.shared.tell(State::grant_radio);
    }

    /// Takes the report for the screens.
    pub fn latest(&self) -> Report {
        self.shared.board.take(State::take_report)
    }

    /// True while nothing of transom stands in the way of a sleep; the live feed never does.
    pub fn is_off(&self) -> bool {
        self.shared.board.lock().is_off()
    }
}

#[cfg(test)]
mod tests;
