use crate::log;
use crate::openai::aloud::{ReadingSession, Voice};
use crate::openai::{self, Account};
use crate::sound::{self, SoundStream};
use crate::sync::Mailbox;
use crate::sys::{self, PiMutex, Wake};
use crate::wifi::radio::{Hold, NetworkDown};
use r1_funcore::base::language::Language;
use r1_funcore::domain::aloud::reading::{
    self, CLOSED_UNPAID_LINE, GONE_UNPAID_LINE, Lane, MessageOutcome, Reading, SESSION_ENDED_LINE, SETTLE_TIMEOUT,
    SessionStats, Settle, SettleWait, Step,
};
use r1_funcore::domain::aloud::state::{ReadingRequest, Report, State};
use r1_funcore::domain::aloud::{ReadingSource, Script};
use r1_funcore::openai::deepinfra::speech::Piece;
use r1_funcore::openai::fault::{self, Fault};
use r1_funcore::openai::provider::Provider;
use std::io;
use std::mem;
use std::ops::ControlFlow;
use std::os::fd::RawFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Shared {
    mailbox: Mailbox<State>,
    account: Account,
}

impl Shared {
    fn is_wanted(&self, reading: (u32, ReadingSource)) -> bool {
        self.mailbox.board.lock().is_wanted(reading)
    }

    fn should_sound(&self, reading: (u32, ReadingSource)) -> bool {
        self.mailbox.board.lock().should_sound(reading)
    }

    fn set_owing(&self, is_owing: bool) {
        self.mailbox.board.tell(|state| state.set_owing(is_owing));
    }
}

struct Connection {
    voice: Voice,
    hold: Hold,
    start: Instant,
}

impl Connection {
    fn end(self, sessions: &mut SessionStats) {
        sessions.note_ended(self.start.elapsed());
        self.voice.close();
    }
}

fn connect(
    shared: &Shared,
    provider: Provider,
    is_repeat: bool,
    told: (&str, Option<Language>),
) -> Result<Connection, Fault> {
    let start = Instant::now();
    let hold = openai::aloud::hold(&shared.account, provider, is_repeat).inspect_err(|fault| log!("aloud: {fault}"))?;
    let voice = Voice::open(&shared.account, provider, hold.down(), told)
        .inspect_err(|fault| log!("{}", reading::to_no_session_line(start.elapsed().as_millis(), fault)))?;
    log!("{}", reading::to_session_line(start.elapsed().as_millis()));
    Ok(Connection { voice, hold, start })
}

// What a reading shares with its speaker's thread: the voice on its way, under a lock that lends its holder that thread's priority, as this thread has the lowest; and the flag the speaker raises as it goes off.
fn share_lane() -> io::Result<(Arc<PiMutex<Lane>>, Arc<Wake>)> {
    let lane = PiMutex::new(Lane::default()).inspect_err(|e| log!("aloud: no lock for the voice: {e}"))?;
    let speaker_end = Wake::new().inspect_err(|e| log!("aloud: no flag for the speaker to raise: {e}"))?;
    Ok((Arc::new(lane), Arc::new(speaker_end)))
}

// What the speaker of that reading plays, block after block; false once it is to go off. It looks for itself whether the voice is still to be heard, since the reader may be busy connecting, and waits for no lock the main loop holds. With OpenAI, whose reader never connects while it plays, it looks at nothing.
fn feed(
    shared: &Arc<Shared>,
    provider: Provider,
    target: (u32, ReadingSource),
    lane: &Arc<PiMutex<Lane>>,
) -> impl FnMut(&mut [i16]) -> bool + Send + 'static {
    let (shared, lane) = ((provider != Provider::OpenAi).then(|| Arc::clone(shared)), Arc::clone(lane));
    move |block| {
        let state = shared.as_ref().and_then(|shared| shared.mailbox.board.try_lock());
        let should_sound = state.is_none_or(|state| state.should_sound(target));
        should_sound && lane.lock().fill_block(block)
    }
}

fn take_message(reading: &mut Reading, message: Option<&str>, lane: Option<&PiMutex<Lane>>) -> MessageOutcome {
    let (outcome, line) = reading.take_message(message, sys::monotonic(), lane.is_some());
    // The lane is taken only for a message that brought voice: the speaker's thread waits on it.
    if let Some(lane) = lane.filter(|_| !reading.voice().is_empty()) {
        lane.lock().add_voice(reading.voice());
    }
    if let Some(line) = line {
        log!("{line}");
    }
    outcome
}

fn take_piece(reading: &mut Reading, piece: Piece, lane: &PiMutex<Lane>) -> MessageOutcome {
    let (outcome, line) = reading.take_piece(piece, sys::monotonic());
    if !reading.voice().is_empty() {
        lane.lock().add_voice(reading.voice());
    }
    if let Some(line) = line {
        log!("{line}");
    }
    outcome
}

fn settle(reading: &mut Reading, session: &mut ReadingSession, down: &NetworkDown, limit: Duration) {
    let mut wait = SettleWait::new(sys::monotonic(), limit);
    loop {
        loop {
            match session.read_message(|message| take_message(reading, message, None)) {
                Ok(Some(MessageOutcome::Closed)) => return log!("{CLOSED_UNPAID_LINE}"),
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => return log!("aloud: the session broke before the service told what the passage cost: {e}"),
            }
        }
        match wait.next_step(reading, sys::monotonic()) {
            Settle::Done => return,
            Settle::Stop(response) => {
                if let Err(e) = session.stop(response) {
                    return log!("aloud: stopping the passage that was on its way: {e}");
                }
            }
            Settle::Wait(limit) => {
                let mut fds = [sys::readable(session.fd()), sys::readable(down.fd())];
                if let Err(e) = sys::poll(&mut fds, Some(Instant::now() + limit)) {
                    return log!("aloud: waiting for the service's word on the passage: {e}");
                }
                let [_, is_down] = fds.map(|fd| fd.revents != 0);
                if is_down {
                    return log!("{GONE_UNPAID_LINE}");
                }
            }
            Settle::Late(line) => return log!("{line}"),
        }
    }
}

// Asks for the reading's next passage over its session.
fn ask(
    shared: &Shared,
    reading: &mut Reading,
    lane: &PiMutex<Lane>,
    connection: &mut Connection,
) -> ControlFlow<fault::Ending> {
    match &mut connection.voice {
        Voice::OpenAi(session) => {
            let (number, words) = reading.next_passage();
            // Owed from before the asking, so that a sleep that comes between the two does not take the network from under it.
            shared.set_owing(true);
            if let Err(e) = session.ask(number, words) {
                log!("{}", reading.fail_asking(&e));
                return ControlFlow::Break(fault::Ending::Failed(e.into()));
            }
            reading.mark_asked(sys::monotonic());
        }
        Voice::DeepInfra(stream) => match stream.ask(reading.next_part()) {
            Ok(micros) => reading.mark_paid(sys::monotonic(), micros),
            Err(e) => {
                if let Some(ending) = take_piece(reading, Piece::Broken(e.into()), lane).into_ending() {
                    return ControlFlow::Break(ending);
                }
            }
        },
    }
    ControlFlow::Continue(())
}

struct ReadingRun<'a> {
    shared: &'a Arc<Shared>,
    round: u32,
    source: ReadingSource,
    task: String,
    language: Option<Language>,
    lane: Arc<PiMutex<Lane>>,
    speaker_end: Arc<Wake>,
    reading: Reading,
    connection: Option<Connection>,
    speaker: Option<SoundStream>,
    sessions: SessionStats,
    start: Instant,
}

impl ReadingRun<'_> {
    fn step(&mut self) -> ControlFlow<fault::Ending> {
        let hold_state = self.shared.mailbox.take(|state| state.follow((self.round, self.source), &mut self.reading));
        self.post_heard();
        let line = self.reading.begin_pass(hold_state, &mut self.lane.lock());
        if let Some(line) = line {
            log!("{line}");
        }
        loop {
            let (is_playing, has_link) = (self.speaker.is_some(), self.connection.is_some());
            match self.reading.next_step(is_playing, has_link, sys::monotonic()) {
                Step::End(ending) => return ControlFlow::Break(ending),
                Step::Speak => match self.speak() {
                    Ok(speaker) => self.speaker = Some(speaker),
                    Err(e) => {
                        log!("aloud: the speaker: {e}");
                        return ControlFlow::Break(fault::Ending::Failed(e.into()));
                    }
                },
                Step::Close(line) => {
                    self.end_connection();
                    if let Some(line) = line {
                        log!("{line}");
                    }
                }
                Step::Connect(limit) => {
                    if let Err(fault) = self.connect()
                        && let Some(ending) = self.reading.fail_connecting(fault, limit, sys::monotonic())
                    {
                        return ControlFlow::Break(ending);
                    }
                }
                Step::Ask => self.ask()?,
                Step::Wait(limit) => self.wait(limit)?,
                Step::Read => {
                    if let Some(ending) = self.read() {
                        return ControlFlow::Break(ending);
                    }
                }
                Step::Pass => return ControlFlow::Continue(()),
            }
        }
    }

    fn speak(&self) -> io::Result<SoundStream> {
        let mut next = feed(self.shared, self.reading.provider(), (self.round, self.source), &self.lane);
        let speaker_end = Arc::clone(&self.speaker_end);
        sound::play_live("aloud", move |block, _| next(block), move || speaker_end.raise())
    }

    fn post_heard(&self) {
        let count = self.reading.heard_count(self.lane.lock().played_samples());
        self.shared.mailbox.board.tell(|state| state.set_heard((self.round, self.source), count));
    }

    fn connect(&mut self) -> Result<(), Fault> {
        let start = Instant::now();
        let connection =
            connect(self.shared, self.reading.provider(), self.sessions.is_repeat(), (&self.task, self.language))?;
        self.reading.mark_connected(start.elapsed());
        self.sessions.note_opened();
        self.connection = Some(connection);
        Ok(())
    }

    // A passage is asked for only over a session that stands, which `has_link` told.
    fn ask(&mut self) -> ControlFlow<fault::Ending> {
        let Some(connection) = self.connection.as_mut() else {
            return ControlFlow::Continue(());
        };
        let start = Instant::now();
        match connection.voice.renew() {
            Ok(false) => ask(self.shared, &mut self.reading, &self.lane, connection),
            Ok(true) => {
                self.reading.mark_renewed(start.elapsed());
                // It may have been held or let go of while the connection was made, before the passage is paid for.
                if self.shared.should_sound((self.round, self.source)) {
                    ask(self.shared, &mut self.reading, &self.lane, connection)
                } else {
                    ControlFlow::Continue(())
                }
            }
            Err(e) => {
                // The next pass connects anew, as for a first passage, and tries again while voice is left.
                log!("aloud: no connection for the next passage: {e}");
                self.end_connection();
                ControlFlow::Continue(())
            }
        }
    }

    fn end_connection(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.end(&mut self.sessions);
        }
    }

    fn wait(&mut self, limit: Option<Duration>) -> ControlFlow<fault::Ending> {
        // What waits outside the socket wakes nobody.
        let is_pending = self.connection.as_mut().is_some_and(|connection| connection.voice.is_pending());
        let limit = if is_pending { Some(Duration::ZERO) } else { limit };
        let mut fds = [
            sys::readable(self.shared.mailbox.nudge_fd()),
            sys::readable(self.speaker_end.fd()),
            sys::readable(self.connection.as_ref().map_or(-1, |connection| connection.voice.fd())),
            sys::readable(self.connection.as_ref().map_or(-1, |connection| connection.hold.down().fd())),
        ];
        // Nothing wakes the wait when the voice runs short, or when the service falls silent over a passage: those moments are waited for by the clock.
        let now = Instant::now();
        if let Err(e) = sys::poll(&mut fds, limit.map(|limit| now + limit)) {
            log!("aloud: waiting: {e}");
            return ControlFlow::Break(fault::Ending::Failed(e.into()));
        }
        // What was handed over is taken as the next pass begins.
        let [_, is_speaker_end, _, is_down] = fds.map(|fd| fd.revents != 0);
        if is_speaker_end {
            // The speaker has gone off: held, or with the last of the voice played.
            self.speaker_end.clear();
            self.speaker = None;
        }
        if is_down {
            let is_wanted = self.shared.is_wanted((self.round, self.source));
            log!("{}", reading::to_gone_line(is_wanted));
            return ControlFlow::Break(self.reading.end_offline(is_wanted));
        }
        ControlFlow::Continue(())
    }

    fn read(&mut self) -> Option<fault::Ending> {
        let ending = match &mut self.connection.as_mut()?.voice {
            Voice::OpenAi(_) => self.read_messages(),
            Voice::DeepInfra(_) => self.read_piece(),
        };
        if ending.is_some() {
            return ending;
        }
        let (ending, line) = self.reading.check_stall(sys::monotonic())?;
        log!("{line}");
        Some(ending)
    }

    // Reads one piece of a passage's sound, so that a reading stopped or held is so before the next.
    fn read_piece(&mut self) -> Option<fault::Ending> {
        let Voice::DeepInfra(stream) = &mut self.connection.as_mut()?.voice else {
            return None;
        };
        let piece = stream.read()?;
        let outcome = take_piece(&mut self.reading, piece, &self.lane);
        if outcome == MessageOutcome::Began {
            self.shared.mailbox.board.tell(|state| state.note_voice((self.round, self.source)));
        }
        outcome.into_ending()
    }

    fn read_messages(&mut self) -> Option<fault::Ending> {
        let Voice::OpenAi(session) = &mut self.connection.as_mut()?.voice else {
            return None;
        };
        let (reading, lane) = (&mut self.reading, &self.lane);
        loop {
            let outcome = match session.read_message(|message| take_message(reading, message, Some(lane))) {
                Ok(Some(outcome)) => outcome,
                Ok(None) => break,
                Err(e) => {
                    log!("aloud: the session broke: {e}");
                    reading.lose_session();
                    return Some(fault::Ending::Failed(e.into()));
                }
            };
            match &outcome {
                MessageOutcome::Began => {
                    self.shared.mailbox.board.tell(|state| state.note_voice((self.round, self.source)));
                }
                MessageOutcome::Done => self.shared.set_owing(false),
                MessageOutcome::Closed => log!("{SESSION_ENDED_LINE}"),
                MessageOutcome::Refused(_) | MessageOutcome::Failed(_) | MessageOutcome::Nothing => {}
            }
            if let Some(ending) = outcome.into_ending() {
                return Some(ending);
            }
        }
        None
    }

    fn finish(mut self, ending: fault::Ending) -> (fault::Ending, Option<u64>) {
        self.lane.lock().is_held = true;
        drop(self.speaker.take());
        self.post_heard();
        if let Some(mut connection) = self.connection.take() {
            if self.reading.should_settle()
                && let Voice::OpenAi(session) = &mut connection.voice
            {
                settle(&mut self.reading, session, connection.hold.down(), SETTLE_TIMEOUT);
            }
            connection.end(&mut self.sessions);
        }
        // Whatever was owed is paid for or given up: the network may go now, the sleep's included.
        self.shared.set_owing(false);
        let silence = self.lane.lock().silence();
        let (line, micros) = self.reading.finish(self.round, self.start.elapsed(), silence, &self.sessions);
        log!("{line}");
        (ending, micros)
    }
}

fn run_reading(
    shared: &Arc<Shared>,
    (round, source): (u32, ReadingSource),
    script: Script,
) -> (fault::Ending, Option<u64>) {
    // A reading that may not be paid for fails at once, before anything of it is begun.
    let provider = openai::aloud::provider(&shared.account);
    if let Err(fault) = shared.account.check_paying() {
        log!("aloud: {fault}");
        return (fault::Ending::Failed(fault), None);
    }
    let (lane, speaker_end) = match share_lane() {
        Ok(shared) => shared,
        Err(e) => return (fault::Ending::Failed(e.into()), None),
    };
    let Script { passages, is_growing, language, task } = script;
    let mut run = ReadingRun {
        shared,
        round,
        source,
        task,
        language,
        lane,
        speaker_end,
        reading: Reading::new(passages, is_growing, sys::monotonic()).read_by(provider),
        connection: None,
        speaker: None,
        sessions: SessionStats::default(),
        start: Instant::now(),
    };
    let ending = loop {
        if let ControlFlow::Break(ending) = run.step() {
            break ending;
        }
    };
    run.finish(ending)
}

fn work(shared: &Arc<Shared>) -> ! {
    let board = &shared.mailbox.board;
    loop {
        let ((round, source), script) = board.wait(State::next_reading);
        board.tell(|state| state.begin((round, source)));
        log!("{}", source.to_begun_line(round, script.passages.len()));
        let (ending, micros) = run_reading(shared, (round, source), script);
        if let Some(micros) = micros {
            openai::aloud::book_reading(&shared.account, source.ledger_kind(), micros);
        }
        board.tell(|state| state.end((round, source), &ending));
    }
}

/// The main loop's handle of the reader's thread.
pub struct Reader {
    shared: Arc<Shared>,
}

impl Reader {
    /// Starts the thread, idle until a reading is wanted; `account` has the key, the ledger and the network.
    pub fn start(account: Account) -> io::Result<Reader> {
        let shared = Arc::new(Shared { mailbox: Mailbox::new(State::default())?, account });
        let worker = Arc::clone(&shared);
        sys::spawn_background("aloud", move || work(&worker))?;
        Ok(Reader { shared })
    }

    /// Readable when a reading has got on.
    pub fn fd(&self) -> RawFd {
        self.shared.mailbox.board.fd()
    }

    /// Sets which reading is wanted, held or not, or that none is; a running one ends when another or none is wanted.
    pub fn want(&self, request: Option<ReadingRequest>) {
        self.shared.mailbox.tell(|state| state.set_wanted(request));
    }

    /// Hands over the reply of `round` as far as it is written.
    pub fn set_reply(&self, round: u32, script: Script) {
        self.shared.mailbox.tell(|state| state.set_reply(round, script));
    }

    /// True while no reading runs on the thread or waits to begin.
    pub fn is_off(&self) -> bool {
        self.shared.mailbox.board.lock().is_off()
    }

    /// True while a passage is on its way whose cost the service has not told: the network stays until it has, `SETTLE_TIMEOUT` at the most once the reading is let go of.
    pub fn is_owing(&self) -> bool {
        self.shared.mailbox.board.lock().is_owing
    }

    /// Takes the report on the readings of a text, of the conversation's reply and of Signal's messages.
    pub fn latest(&self) -> Report {
        self.shared.mailbox.board.take(|state| mem::take(&mut state.report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::served::{self, Peer, peer, serve_answers};
    use crate::storage::Data;
    use crate::sync::tests::wait_until;
    use crate::sys::Epoll;
    use crate::wifi::radio::tests::{hold, up, without_networks};
    use r1_funcore::domain::aloud::Words;
    use r1_funcore::domain::cause::Cause;
    use r1_funcore::domain::shelf::Shelf;
    use r1_funcore::domain::voice::Phase;
    use r1_funcore::openai::aloud::TASK;
    use r1_funcore::openai::deepinfra::ADDRESS_SPEECH;
    use r1_funcore::openai::deepinfra::choices::{Choices, Chosen, Slot};
    use r1_funcore::openai::provider::KeyKind;
    use r1_funcore::openai::request::parse_target;
    use std::io::{Read, Write};
    use std::thread::{self, JoinHandle};

    const CREATED: &str = r#"{"type":"response.created","response":{"id":"resp_9","status":"in_progress"}}"#;
    const STOPPED: &str = r#"{"type":"response.done","response":{"id":"resp_9","status":"cancelled","status_details":{"type":"cancelled","reason":"client_cancelled"},"usage":{"input_token_details":{"text_tokens":1270,"cached_tokens_details":{"text_tokens":1152}},"output_token_details":{"text_tokens":20,"audio_tokens":310}}}}"#;

    #[test]
    fn failed_reading_phase() {
        let radio = without_networks();
        let reader = Reader::start(Account::new(Data::unusable(), radio.online())).unwrap();
        let mut epoll = Epoll::with_fd(reader.fd());
        assert!(reader.is_off() && reader.latest() == Report::default());
        reader.set_reply(4, Script::for_reply("Say it.".into()));
        let reply = || Some(ReadingRequest { round: 4, source: ReadingSource::Reply, is_held: false, words: None });
        reader.want(reply());
        reader.want(reply());
        let mut phases = || {
            let mut phases: Vec<(u32, ReadingSource, Phase)> = Vec::new();
            while phases.last().is_none_or(|(.., phase)| *phase == Phase::Connecting) {
                assert_eq!(epoll.wait(Some(Duration::from_secs(10))).unwrap(), vec![7]);
                let Report { text, reply, .. } = reader.latest();
                phases.extend([text, reply].into_iter().flatten());
            }
            phases
        };
        let reply_phases = phases();
        assert!(
            reply_phases.iter().all(|(_, source, _)| *source == ReadingSource::Reply)
                && reply_phases.last() == Some(&(4, ReadingSource::Reply, Phase::Failed(Cause::SessionFailed))),
            "without a partition there is no key to ask the service with: the reply is told so as a reply's, and no screen of a text hears of it"
        );
        let news = ReadingSource::Text(Shelf::News);
        let passages = [String::from("A passage.")];
        let words = Some(Words::Arrived(&passages));
        let text = |is_held, words| Some(ReadingRequest { round: 4, source: news, is_held, words });
        reader.want(text(false, words));
        reader.want(text(false, Some(Words::Arrived(&[]))));
        assert_eq!(
            phases().last(),
            Some(&(4, news, Phase::Failed(Cause::SessionFailed))),
            "a text of the number a reply had is another reading, told under its number"
        );
        reader.want(None);
        wait_until(|| reader.is_off());
        reader.want(text(true, Some(Words::Arrived(&[]))));
        thread::yield_now();
        assert_eq!(reader.latest(), Report::default(), "a reading that was held and has ended is not begun again");
    }

    fn passages() -> Vec<String> {
        vec!["First.".into(), "Second.".into()]
    }

    #[test]
    fn voice_lane_while_read() {
        let (mut reading, lane) =
            (Reading::new(passages(), false, sys::monotonic()), PiMutex::new(Lane::default()).unwrap());
        reading.mark_asked(sys::monotonic());
        let voice = Some(r#"{"type":"response.output_audio.delta","delta":"AAABAA=="}"#);
        assert_eq!(take_message(&mut reading, voice, Some(&lane)), MessageOutcome::Began);
        assert_eq!(take_message(&mut reading, voice, Some(&lane)), MessageOutcome::Nothing);
        assert_eq!(lane.lock().pending_samples(), 8, "four samples at the service's rate are eight at the card's");
        assert_eq!(take_message(&mut reading, voice, None), MessageOutcome::Nothing);
        assert_eq!(lane.lock().pending_samples(), 8, "a reading that is left plays none of it");
    }

    #[test]
    fn growing_reply_wakes_reading() {
        let radio = without_networks();
        let mailbox = Mailbox::new(State::default()).unwrap();
        let account = Account::new(Data::unusable(), radio.online());
        let reader = Reader { shared: Arc::new(Shared { mailbox, account }) };
        let mut epoll = Epoll::with_fd(reader.shared.mailbox.nudge_fd());
        reader.set_reply(4, Script::for_reply("Say it.".into()));
        assert!(epoll.wait(Some(Duration::ZERO)).unwrap().is_empty(), "nothing reads it");
        reader.want(Some(ReadingRequest { round: 4, source: ReadingSource::Reply, is_held: false, words: None }));
        reader.shared.mailbox.take(|_| {});
        assert!(epoll.wait(Some(Duration::ZERO)).unwrap().is_empty(), "nothing has grown");
        reader.set_reply(4, Script { passages: passages(), ..Script::for_reply("Say it.".into()) });
        assert_eq!(epoll.wait(Some(Duration::ZERO)).unwrap(), vec![7], "the reading is woken for what is new");
    }

    fn serve_session<T: Send + 'static>(
        service: impl FnOnce(&mut Peer) -> T + Send + 'static,
    ) -> (ReadingSession, JoinHandle<T>) {
        let (socket, server) = peer(service);
        (ReadingSession::with_socket(socket, TASK), server)
    }

    #[test]
    fn left_passage_stopped_and_booked() {
        let (mut session, server) = serve_session(|peer| {
            peer.write_text(CREATED);
            let request = peer.read_text();
            peer.write_text(r#"{"type":"response.output_audio.delta","delta":"AAABAA=="}"#);
            peer.write_text(STOPPED);
            request
        });
        let mut reading = Reading::new(passages(), false, sys::monotonic());
        reading.mark_asked(sys::monotonic());
        let start = Instant::now();
        settle(&mut reading, &mut session, &up(), Duration::from_secs(10));
        assert_eq!(
            (reading.finish(1, Duration::ZERO, (0, 0), &SessionStats::default()).1, reading.is_in_flight()),
            (Some(6_388), false),
            "what the service made of the passage is booked, 6388 millionths of a dollar"
        );
        assert!(start.elapsed() < Duration::from_secs(5), "it did not wait for more than it was told");
        assert_eq!(server.join().unwrap().unwrap(), "{\"type\":\"response.cancel\",\"response_id\":\"resp_9\"}");
    }

    #[test]
    fn settle_bounded_by_limit_and_network() {
        let (mut session, server) = serve_session(|peer| peer.read_text());
        let mut reading = Reading::new(passages(), false, sys::monotonic());
        reading.mark_asked(sys::monotonic());
        let start = Instant::now();
        settle(&mut reading, &mut session, &up(), Duration::from_millis(150));
        assert!(
            start.elapsed() >= Duration::from_millis(150) && start.elapsed() < Duration::from_secs(5),
            "waited for what it was given and no longer: {:?}",
            start.elapsed()
        );
        assert_eq!(
            (reading.finish(1, Duration::ZERO, (0, 0), &SessionStats::default()).1, reading.is_in_flight()),
            (None, true),
            "a passage the service never counted is not booked"
        );
        let down = up();
        down.raise();
        let start = Instant::now();
        settle(&mut reading, &mut session, &down, Duration::from_secs(60));
        assert!(start.elapsed() < Duration::from_secs(5), "with the network gone nothing is waited for");
        let mut idle = Reading::new(passages(), false, sys::monotonic());
        settle(&mut idle, &mut session, &down, Duration::from_secs(60));
        assert_eq!(
            idle.finish(1, Duration::ZERO, (0, 0), &SessionStats::default()).1,
            None,
            "with no passage on its way there is nothing to settle"
        );
        drop(session);
        server.join().unwrap();
    }

    #[test]
    fn paid_passage_wakes_main_loop() {
        let radio = without_networks();
        let reader = Reader::start(Account::new(Data::unusable(), radio.online())).unwrap();
        let mut epoll = Epoll::with_fd(reader.fd());
        assert!(!reader.is_owing());
        reader.shared.set_owing(true);
        assert!(reader.is_owing());
        assert_eq!(epoll.wait(Some(Duration::ZERO)).unwrap(), Vec::<u64>::new(), "an owing raises nothing");
        reader.shared.set_owing(false);
        assert!(!reader.is_owing());
        assert_eq!(
            epoll.wait(Some(Duration::ZERO)).unwrap(),
            vec![7],
            "what is paid for wakes the loop, whose radio may rest now"
        );
        reader.latest();
        reader.shared.set_owing(false);
        assert_eq!(
            epoll.wait(Some(Duration::ZERO)).unwrap(),
            Vec::<u64>::new(),
            "and nothing more is told of what is not owed"
        );
    }

    const SOUND_HEAD: &str =
        "HTTP/1.1 200 OK\r\nContent-Type: audio/pcm\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
    const FAKE_KEY: &str = "Fake0Fake0Fake0Fake0Fake0Fake0Fa";
    const REPLY: (u32, ReadingSource) = (4, ReadingSource::Reply);

    fn shared_of(account: Account) -> Arc<Shared> {
        let shared = Arc::new(Shared { mailbox: Mailbox::new(State::default()).unwrap(), account });
        want(&shared, true);
        shared
    }

    fn want(shared: &Shared, is_wanted: bool) {
        let request = ReadingRequest { round: REPLY.0, source: REPLY.1, is_held: false, words: None };
        shared.mailbox.tell(|state| state.set_wanted(is_wanted.then_some(request)));
    }

    // A reading whose speaker is the test.
    fn run_of(shared: &Arc<Shared>, passages: Vec<String>) -> ReadingRun<'_> {
        let (lane, speaker_end) = share_lane().unwrap();
        ReadingRun {
            shared,
            round: REPLY.0,
            source: REPLY.1,
            task: TASK.into(),
            language: None,
            lane,
            speaker_end,
            reading: Reading::new(passages, false, sys::monotonic()).read_by(Provider::DeepInfra),
            connection: None,
            speaker: Some(SoundStream::unplayed()),
            sessions: SessionStats::default(),
            start: Instant::now(),
        }
    }

    fn connect_to(run: &mut ReadingRun<'_>, voice: Voice) {
        let hold = hold(&without_networks().online());
        run.connection = Some(Connection { voice, hold, start: Instant::now() });
        run.sessions.note_opened();
    }

    // The test's speaker, which plays what has come at once: all it played, once it went off.
    fn listen(run: &ReadingRun<'_>) -> JoinHandle<Vec<i16>> {
        let (lane, speaker_end) = (Arc::clone(&run.lane), Arc::clone(&run.speaker_end));
        let mut next = feed(run.shared, run.reading.provider(), REPLY, &lane);
        thread::spawn(move || {
            let mut played = Vec::new();
            loop {
                let mut block = vec![0; lane.lock().pending_samples()];
                if !next(&mut block) {
                    break;
                }
                played.extend(block);
                thread::sleep(Duration::from_millis(1));
            }
            speaker_end.raise();
            played
        })
    }

    fn play(run: &mut ReadingRun<'_>) -> fault::Ending {
        loop {
            if let ControlFlow::Break(ending) = run.step() {
                return ending;
            }
        }
    }

    // Steps until the first voice has come.
    fn play_first(run: &mut ReadingRun<'_>) {
        while run.shared.mailbox.board.lock().report.reply.is_none() {
            assert_eq!(run.step(), ControlFlow::Continue(()));
        }
    }

    #[test]
    fn speech_read_as_it_comes() {
        let (target, listener) = served::listen("/v1/audio/speech");
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let server = thread::spawn(move || {
            let mut first = served::Connection::accept(&listener);
            let (head, body) = served::head(&mut first).unwrap();
            first.write_all(format!("{SOUND_HEAD}3\r\n\x01\x00\x02\r\n").as_bytes()).unwrap();
            receiver.recv().unwrap();
            first.write_all(b"5\r\n\x00\x03\x00\x04\x00\r\n0\r\n\r\n").unwrap();
            drop(first);
            let mut second = served::Connection::accept(&listener);
            let (_, second_body) = served::head(&mut second).unwrap();
            second.write_all(format!("{SOUND_HEAD}2\r\n\x05\x00\r\n0\r\n\r\n").as_bytes()).unwrap();
            (head, [body, second_body].map(|body| String::from_utf8(body).unwrap()))
        });
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let mut run = run_of(&shared, passages());
        let speaker = listen(&run);
        connect_to(&mut run, Voice::to_server(&shared.account, &target, FAKE_KEY, &down));
        play_first(&mut run);
        assert_eq!(shared.mailbox.board.lock().report.reply, Some((REPLY.0, REPLY.1, Phase::Speaking)));
        assert!(!shared.mailbox.board.lock().is_owing, "its cost is known, and the network free to go");
        sender.send(()).unwrap();
        let ending = play(&mut run);
        assert_eq!(speaker.join().unwrap().len(), 10, "each of the five samples twice, none lost between two reads");
        assert_eq!(run.finish(ending), (fault::Ending::Done, Some(13)), "both passages, by their characters");
        let (head, bodies) = server.join().unwrap();
        assert!(
            head.contains("\r\nAuthorization: Bearer Fake0") && head.contains("\r\nAccept: audio/pcm\r\n"),
            "{head}"
        );
        assert!(
            bodies[0].contains("\"input\":\"First.\"") && bodies[1].contains("\"input\":\"Second.\""),
            "{bodies:?}"
        );
    }

    #[test]
    fn speaker_silent_at_once() {
        let shared = shared_of(crate::openai::tests::unusable());
        let run = run_of(&shared, passages());
        run.lane.lock().add_voice(&[7; 8]);
        let (mut next, mut block) = (feed(&shared, Provider::DeepInfra, REPLY, &run.lane), [0; 2]);
        assert!(next(&mut block) && block == [7; 2]);
        let held = ReadingRequest { round: REPLY.0, source: REPLY.1, is_held: true, words: None };
        shared.mailbox.tell(|state| state.set_wanted(Some(held)));
        assert!(!next(&mut block), "held, though the reader is busy connecting");
        want(&shared, true);
        assert!(next(&mut block));
        let guard = shared.mailbox.board.lock();
        assert!(next(&mut block), "the card waits for no lock of the drawing thread's");
        drop(guard);
        want(&shared, false);
        assert!(!next(&mut block), "let go of");
        assert!(feed(&shared, Provider::OpenAi, REPLY, &run.lane)(&mut block), "with OpenAI no block looks for that");
        assert_eq!(run.lane.lock().pending_samples(), 0);
    }

    #[test]
    fn stop_closes_the_stream() {
        let (target, listener) = served::listen("/v1/audio/speech");
        let server = thread::spawn(move || {
            let mut connection = served::Connection::accept(&listener);
            served::head(&mut connection).unwrap();
            connection.write_all(format!("{SOUND_HEAD}2\r\n\x01\x00\r\n").as_bytes()).unwrap();
            connection.read(&mut [0u8]).unwrap_or(0)
        });
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let mut run = run_of(&shared, passages());
        let voice = Voice::to_server(&shared.account, &target, FAKE_KEY, &down);
        connect_to(&mut run, voice);
        play_first(&mut run);
        want(&shared, false);
        let start = Instant::now();
        assert_eq!(run.step(), ControlFlow::Break(fault::Ending::Done));
        let lane = Arc::clone(&run.lane);
        assert_eq!(run.finish(fault::Ending::Done).1, Some(6), "the passage on its way is paid for");
        assert!(!lane.lock().fill_block(&mut [0; 2]), "nothing more of it is played");
        assert_eq!(server.join().unwrap(), 0, "the service sees the connection close");
        assert!(start.elapsed() < Duration::from_secs(5), "nothing is waited for");
    }

    #[test]
    fn broken_sound_ends_the_reading() {
        let short =
            "HTTP/1.1 200 OK\r\nContent-Type: audio/pcm\r\nContent-Length: 9\r\nConnection: close\r\n\r\n\x01\x00";
        let empty = "HTTP/1.1 200 OK\r\nContent-Type: audio/pcm\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let refusal = "HTTP/1.1 401 X\r\nContent-Length: 40\r\nConnection: close\r\n\r\n{\"error\":{\"code\":\"invalid_api_key\"}}     ";
        for (answer, cost) in [(short, Some(6)), (empty, Some(6)), (refusal, None)] {
            let (target, _requests) = serve_answers("/v1/audio/speech", vec![answer.into()]);
            let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
            let mut run = run_of(&shared, passages());
            let voice = Voice::to_server(&shared.account, &target, FAKE_KEY, &down);
            connect_to(&mut run, voice);
            let ending = play(&mut run);
            assert!(matches!(ending, fault::Ending::Failed(_)), "{answer}: {ending:?}");
            assert_eq!(run.finish(ending).1, cost, "{answer}");
            assert_eq!(shared.account.take_refused(), cost.is_none().then_some(KeyKind::DeepInfra));
        }
    }

    #[test]
    fn gone_model_gives_way_to_the_default() {
        let refusal = "HTTP/1.1 404 X\r\nContent-Length: 36\r\nConnection: close\r\n\r\n{\"error\":{\"code\":\"model_not_found\"}}";
        let sound =
            "HTTP/1.1 200 OK\r\nContent-Type: audio/pcm\r\nContent-Length: 2\r\nConnection: close\r\n\r\n\x01\x00";
        let (target, requests) = serve_answers("/v1/audio/speech", vec![refusal.into(), sound.into(), refusal.into()]);
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let mut choices = Choices::default();
        let standard = choices.chosen(Slot::Voice);
        choices.choose(Slot::Voice, Chosen { name: "example/Voice-1".into(), ..standard.clone() });
        shared.account.set_choices(choices);
        let mut run = run_of(&shared, passages());
        connect_to(&mut run, Voice::to_server(&shared.account, &target, FAKE_KEY, &down));
        let ending = play(&mut run);
        assert!(matches!(ending, fault::Ending::Failed(Fault::Refused(_))), "a default that is gone too ends it");
        let bodies: Vec<String> =
            requests.recv().unwrap().into_iter().map(|(.., body)| String::from_utf8(body).unwrap()).collect();
        assert!(bodies[0].contains("\"example/Voice-1\"") && bodies[0].contains("First."), "{bodies:?}");
        assert!(bodies[1].contains(&standard.name) && bodies[1].contains("First."), "{bodies:?}");
        assert!(bodies[2].contains(&standard.name) && bodies[2].contains("Second."), "{bodies:?}");
    }

    #[test]
    fn failed_passage_asked_once_more() {
        let (target, listener) = served::listen("/v1/audio/speech");
        let unwell =
            "HTTP/1.1 500 X\r\nContent-Length: 28\r\nConnection: close\r\n\r\n{\"detail\":\"inference error\"}";
        let sound = format!("{SOUND_HEAD}2\r\n\x01\x00\r\n0\r\n\r\n");
        let answers = [unwell.into(), sound.clone(), String::new(), sound];
        let server = thread::spawn(move || {
            answers.map(|answer| {
                let mut connection = served::Connection::accept(&listener);
                let (_, body) = served::head(&mut connection).unwrap();
                connection.write_all(answer.as_bytes()).unwrap();
                String::from_utf8(body).unwrap()
            })
        });
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let mut run = run_of(&shared, passages());
        let speaker = listen(&run);
        connect_to(&mut run, Voice::to_server(&shared.account, &target, FAKE_KEY, &down));
        let ending = play(&mut run);
        assert_eq!(run.finish(ending), (fault::Ending::Done, Some(20)), "the refusal cost nothing, the break may have");
        assert_eq!(speaker.join().unwrap().len(), 4, "each is heard once");
        let said = server.join().unwrap().map(|body| body.contains("First."));
        assert_eq!(said, [true, true, false, false]);
    }

    #[test]
    fn long_passage_asked_for_in_parts() {
        let sound = format!("{SOUND_HEAD}2\r\n\x01\x00\r\n0\r\n\r\n");
        let (target, requests) = serve_answers("/v1/audio/speech", vec![sound.clone().into(), sound.into()]);
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let mut run = run_of(&shared, vec![format!("{}. The end.", "a".repeat(999))]);
        let speaker = listen(&run);
        connect_to(&mut run, Voice::to_server(&shared.account, &target, FAKE_KEY, &down));
        assert_eq!(play(&mut run), fault::Ending::Done);
        assert_eq!((speaker.join().unwrap().len(), run.reading.heard_count(4)), (4, 1));
        let bodies = requests.recv().unwrap().into_iter().map(|(.., body)| String::from_utf8(body).unwrap());
        let is_end: Vec<bool> = bodies.map(|body| body.contains("\"input\":\"The end.\"")).collect();
        assert_eq!(is_end, [false, true]);
    }

    #[test]
    fn endless_sound_closes_the_stream() {
        let (target, listener) = served::listen("/v1/audio/speech");
        let server = thread::spawn(move || {
            let mut connection = served::Connection::accept(&listener);
            served::head(&mut connection).unwrap();
            connection.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: audio/pcm\r\n\r\n").unwrap();
            (0..10_000).position(|_| connection.write_all(&[1; 4_800]).is_err())
        });
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let mut run = run_of(&shared, passages());
        connect_to(&mut run, Voice::to_server(&shared.account, &target, FAKE_KEY, &down));
        let ending = play(&mut run);
        assert!(matches!(ending, fault::Ending::Failed(Fault::Refused(_))), "{ending:?}");
        assert!(server.join().unwrap().is_some(), "the service sees the connection close");
        assert_eq!(run.lane.lock().pending_samples(), 30 * 48_000, "no more than half a minute of it was kept");
    }

    #[test]
    fn idle_connection_closed_is_let_go() {
        let (target, listener) = served::listen("/v1/audio/speech");
        let server = thread::spawn(move || drop(served::Connection::accept(&listener)));
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let mut run = run_of(&shared, Vec::new());
        run.reading = Reading::new(Vec::new(), true, sys::monotonic()).read_by(Provider::DeepInfra);
        let voice = Voice::to_server(&shared.account, &target, FAKE_KEY, &down);
        connect_to(&mut run, voice);
        server.join().unwrap();
        while run.connection.as_ref().is_some_and(|connection| connection.voice.fd() >= 0) {
            assert_eq!(run.step(), ControlFlow::Continue(()), "a reply not yet written goes on");
        }
        assert!(run.connection.is_some_and(|mut connection| !connection.voice.is_pending()), "and nothing wakes it");
    }

    #[test]
    fn lost_way_to_the_next_passage_ends_the_reading() {
        let (target, listener) = served::listen("/v1/audio/speech");
        let server = thread::spawn(move || {
            let mut connection = served::Connection::accept(&listener);
            served::head(&mut connection).unwrap();
            drop(listener);
            connection.write_all(format!("{SOUND_HEAD}2\r\n\x01\x00\r\n0\r\n\r\n").as_bytes()).unwrap();
        });
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let mut run = run_of(&shared, passages());
        let speaker = listen(&run);
        connect_to(&mut run, Voice::to_server(&shared.account, &target, FAKE_KEY, &down));
        let ending = play(&mut run);
        server.join().unwrap();
        assert!(matches!(ending, fault::Ending::Failed(_)), "{ending:?}");
        assert_eq!(run.finish(ending).1, Some(6), "the first passage alone");
        assert_eq!(speaker.join().unwrap().len(), 2);
    }

    // DeepInfra's own service, with the key in the environment: run by hand.
    #[test]
    #[ignore = "asks the live service, which is paid for"]
    fn live_deepinfra_reads_two_passages() {
        let key = std::env::var("DEEPINFRA_API_KEY").expect("a key in DEEPINFRA_API_KEY");
        let target = parse_target(ADDRESS_SPEECH).unwrap();
        let (shared, down) = (shared_of(crate::openai::tests::unusable()), up());
        let texts = ["The morning train leaves at seven fifteen.", "Bring a warm coat, for the wind is cold."];
        let mut run = run_of(&shared, texts.map(String::from).into());
        let speaker = listen(&run);
        connect_to(&mut run, Voice::to_server(&shared.account, &target, &key, &down));
        let ending = play(&mut run);
        let played = speaker.join().unwrap();
        let heard = run.reading.heard_count(played.len() as u64);
        let cost = run.finish(ending.clone()).1;
        let seconds = played.len() / 48_000;
        println!("{ending:?}, {heard} passages heard, {seconds} s of voice for {cost:?} millionths of a dollar");
        assert_eq!((ending, heard, cost), (fault::Ending::Done, 2, Some(82)));
        assert!((3..12).contains(&seconds) && played.iter().any(|sample| sample.unsigned_abs() > 2_000));
    }
}
