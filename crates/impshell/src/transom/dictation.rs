use crate::log;
use crate::openai::{Account, transcript};
use crate::voiced::{ChoreRunner, Part, Shared, Worker};
use crate::wifi::radio::{Hold, NetworkDown};
use r1_funcore::domain::transom::DICTATION_THREADS;
use r1_funcore::domain::transom::drafts::{self, Chore, Recording, Report};
use r1_funcore::domain::transom::screens::View;
use r1_funcore::domain::voice::{Bid, Phase};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::transcript::Subject;
use std::ffi::CStr;
use std::os::fd::RawFd;

/// The worker that writes an answer or a message said down for a draft.
pub struct Writer;

type Job = Part<Writer>;

/// The main loop's handle of the job that writes answers and messages said down, whose threads begin with the first page that takes one.
pub struct Dictation {
    account: Account,
    pub(super) job: Option<Job>,
}

impl Dictation {
    /// The job on `account`; no thread runs before such a page shows.
    pub const fn new(account: Account) -> Dictation {
        Dictation { account, job: None }
    }

    /// Sets the transom screen that shows on a device that is awake or not: an answer is said to the exchange that shows, a message to whom its page is of. The first starts the threads and returns the descriptor to watch, readable while there is something new.
    pub fn want_for(&mut self, view: &View, is_awake: bool) -> Option<RawFd> {
        let is_first = self.job.is_none();
        if is_first && view.talked_to().is_some() {
            let job = Part::spawn(Writer, false, self.account.clone());
            self.job = job.inspect_err(|e| log!("transom: the threads that write answers down do not start: {e}")).ok();
        }
        let job = self.job.as_ref()?;
        let is_wanted = job.shared.board.lock().job.set_view(view, is_awake);
        job.want(is_wanted);
        is_first.then(|| job.fd())
    }

    /// Hands on the bids the exchange's page made.
    pub fn ask(&self, bids: Vec<Bid<Chore>>) {
        if let Some(job) = &self.job {
            job.ask(bids);
        }
    }

    /// Takes the report for the screens.
    pub fn latest(&self) -> Report {
        self.job.as_ref().map(Part::latest).unwrap_or_default()
    }

    /// True while no thread has anything to do.
    pub fn is_off(&self) -> bool {
        self.job.as_ref().is_none_or(Part::is_off)
    }
}

impl Worker for Writer {
    type State = drafts::Dictation;
    type Stay = Hold;
    const NAME: &str = "transom";
    const THREADS: [&str; 2] = DICTATION_THREADS;
    const FILE: &CStr = c"transom";
    const CHORE: Option<ChoreRunner<Self>> = Some(|shared, chore| {
        shared.board.lock().run_chore(chore);
        shared.wake_all();
    });
    const DOWN: fn(&Hold) -> &NetworkDown = Hold::down;

    fn stay(&self, shared: &Shared<Self>, _: bool) -> Result<Hold, Fault> {
        shared.account.hold()
    }

    fn turn(&self, shared: &Shared<Self>, stay: &mut Option<Hold>, recordings: Vec<Recording>) {
        let Some(hold) = stay else { return };
        for recording in recordings {
            shared.set_phase(Phase::Writing);
            let sound = (&recording.sound[..], recording.seconds);
            match transcript::transcribe(&shared.account, hold.down(), sound, (Subject::Message, "", &[]), None) {
                Ok(words) => shared.board.tell(|state| state.take_words(&recording, words)),
                Err(fault) => {
                    log!("transom: the answer said is not written down, and its recording is kept: {fault}");
                    shared.fail(&fault);
                }
            }
        }
    }
}
