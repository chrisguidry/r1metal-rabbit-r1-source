use super::{Account, Key, deepinfra};
use crate::sys::{self, lock};
use crate::wifi::radio::{Hold, NetworkDown, Online};
use crate::{crypto, log};
use r1_funcore::codec::http::{GET, POST, Target};
use r1_funcore::openai::background::{
    Cost, End, Job, Poll, RESUMED_LINE, RUNDOWN, Request, Text, UNFINISHED, Watch, Work, WorkStatus, cancel_target,
    parse_poll, parse_status, poll_target, status_cost, to_asked_line,
};
use r1_funcore::openai::deepinfra::text::to_lost;
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::ledger::Entry;
use r1_funcore::openai::models::{Thinking, writer};
use r1_funcore::openai::provider::{self, KeyKind, Provider};
use r1_funcore::openai::request::{JSON, parse_target};
use std::time::{Duration, Instant};

fn pause(down: Option<&NetworkDown>, duration: Duration) -> bool {
    let mut fds: Vec<_> = down.into_iter().map(|down| sys::readable(down.fd())).collect();
    let ready = sys::poll(&mut fds, Some(Instant::now() + duration));
    ready.inspect_err(|e| log!("openai: waiting for background work: {e}")).is_ok_and(|ready| ready == 0)
}

fn digest(request: &str) -> String {
    let mut sum = crypto::Sum::new();
    sum.add(request.as_bytes());
    sum.hex()
}

// Books what an answer cost, where it cost anything, as `entry` tells.
fn book(account: &Account, cost: Option<Cost>, entry: Entry) {
    if let Some(cost) = cost {
        account.add(|ledger, year, month| cost.book(ledger, year, month, entry));
    }
}

// Puts a request to the writer in the stay `down` and books what its first answer cost; the work's status as that answer tells it.
fn ask_writer(
    key: &Key,
    (target, down): (&Target, &NetworkDown),
    request: &str,
    entry: Entry,
) -> Result<WorkStatus, Fault> {
    let (status, answer) = key.ask((target, down), POST, Some(JSON), request.as_bytes(), |_| {})?;
    let work_status = parse_status(status, &answer);
    book(&key.account, status_cost(&work_status, &answer), entry);
    work_status
}

// Has the service let go of work waited for no more, so that it is not paid for unbooked; what its answer tells is booked as a poll's.
fn cancel(poller: &WorkPoller, name: &str, down: &NetworkDown) {
    if let Poll::Retry(fault) = poller.cancel(name, down) {
        log!("openai: work waited for no more is not cancelled at the service: {fault}");
    }
}

fn ask_work(account: &Account, slot: &mut Option<Hold>, request: &str, entry: Entry) -> Result<(Text, u32), Fault> {
    let (key, target, request_digest) =
        (account.key_of(KeyKind::OpenAi)?, parse_target(writer::ADDRESS)?, digest(request));
    let poller = WorkPoller { key, entry };
    let online = &account.0.online;
    let down = online.keep(slot)?;
    let (pending, overdue) = lock(&account.0.state).jobs.take(&request_digest, sys::boottime_ns());
    for job in overdue {
        let owed = WorkPoller { key: poller.key.clone(), entry: job.entry };
        cancel(&owed, &job.id, &down);
    }
    let (name, start_ns) = match pending {
        Some(Job { id, start_ns, .. }) => {
            log!("{RESUMED_LINE}");
            (id, start_ns)
        }
        None => {
            account.check_limit()?;
            let start_ns = sys::boottime_ns();
            match ask_writer(&poller.key, (&target, &down), request, entry)? {
                WorkStatus::Done(text) => return Ok((text, 0)),
                WorkStatus::Pending(name, _) => (name, start_ns),
            }
        }
    };
    let Some((end, down)) = wait_work((online, slot), Watch::new(start_ns), |down| poller.poll(&name, down)) else {
        lock(&account.0.state).jobs.add(Job { digest: request_digest, id: name, start_ns, entry });
        return Err(Fault::Temporary(UNFINISHED.into()));
    };
    match end {
        End::Done(text, polls) => Ok((text, polls)),
        End::Failed(fault) => Err(fault),
        End::Overdue(fault) => {
            cancel(&poller, &name, &down);
            Err(fault)
        }
    }
}

/// Has `work` written of `input` by the model of its use, as `to_request` asks for it, over the network `slot` keeps; logs and books it as funcore says of its kind.
pub fn write_text(
    account: &Account,
    slot: &mut Option<Hold>,
    work: Work,
    input: &str,
    to_request: impl FnOnce(Thinking, &str) -> Request,
) -> Result<Text, Fault> {
    let (start, request) = (Instant::now(), to_request(account.thinking(work.task()), input));
    let (text, polls) = match account.provider_of(provider::Job::Writing) {
        Provider::OpenAi => ask_work(account, slot, &request.to_body(), work.entry())?,
        Provider::DeepInfra => {
            let keep = || account.0.online.keep(slot);
            (deepinfra::text::write(account, (work.task(), work.entry()), request, keep)?, 0)
        }
    };
    log!("{}", text.to_written_line(&work.to_name(input), start.elapsed().as_millis(), polls));
    Ok(text)
}

/// Puts a day's rundown of that name, written of `report`, to the language model as `to_request` asks for it; returns the work's status, at OpenAI as a rule pending under the name to poll by, at DeepInfra done, or offline where the stay ended before the text was whole. A rundown there at once is booked.
pub fn ask_rundown(
    account: &Account,
    down: &NetworkDown,
    (topic, report): (&str, &str),
    to_request: impl FnOnce(Thinking) -> Request,
) -> Result<WorkStatus, Fault> {
    let (model_use, entry) = RUNDOWN;
    match account.provider_of(provider::Job::Writing) {
        Provider::OpenAi => {
            let (key, target, start) =
                (account.paying_to(KeyKind::OpenAi)?, parse_target(writer::ADDRESS)?, Instant::now());
            let request = to_request(account.thinking(model_use)).to_body();
            let work_status = ask_writer(&key, (&target, down), &request, entry)?;
            log!("{}", to_asked_line(topic, report, start.elapsed().as_millis(), &work_status));
            Ok(work_status)
        }
        Provider::DeepInfra => {
            let request = to_request(account.thinking(model_use));
            let text = deepinfra::text::write(account, RUNDOWN, request, || Ok(down.clone()));
            text.map(WorkStatus::Done).map_err(|fault| to_lost(fault, down.is_raised()))
        }
    }
}

/// Polls the language model's work over the connection a stay keeps open, booking what it came to.
pub struct WorkPoller {
    key: Key,
    entry: Entry,
}

impl WorkPoller {
    /// Polls rundowns with the account's key, read before any network is held for it.
    pub fn new(account: &Account) -> Result<WorkPoller, Fault> {
        Ok(WorkPoller { key: account.key_of(KeyKind::OpenAi)?, entry: RUNDOWN.1 })
    }

    /// Polls once for the work of that name in the stay `down`, over a connection the stay left open where there is one; books what the poll found.
    pub fn poll(&self, name: &str, down: &NetworkDown) -> Poll {
        self.ask(poll_target(name), GET, down)
    }

    /// Has the service cancel the work of that name in the stay `down`; books what its answer tells as a poll does.
    pub fn cancel(&self, name: &str, down: &NetworkDown) -> Poll {
        self.ask(cancel_target(name), POST, down)
    }

    fn ask(&self, target: Result<Target, Fault>, method: &str, down: &NetworkDown) -> Poll {
        match target.and_then(|target| Ok(self.key.ask((&target, down), method, None, &[], |_| {})?)) {
            Ok((status, answer)) => {
                let poll = parse_poll(status, &answer);
                book(&self.key.account, poll.cost(&answer), self.entry);
                poll
            }
            Err(fault) => Poll::from_fault(&fault),
        }
    }
}

// The watch's end and the stay of its last poll; none where the stay ended or none could be had for a poll.
fn wait_work(
    (online, slot): (&Online, &mut Option<Hold>),
    mut watch: Watch,
    mut poll: impl FnMut(&NetworkDown) -> Poll,
) -> Option<(End, NetworkDown)> {
    loop {
        let (due_ns, should_hold) = watch.next();
        if !should_hold {
            *slot = None;
        }
        let wait = Duration::from_nanos(due_ns.saturating_sub(sys::boottime_ns()));
        if !pause(slot.as_ref().map(Hold::down), wait) {
            return None;
        }
        let down = online.keep(slot).ok()?;
        if let Some(end) = watch.note_poll(poll(&down), sys::boottime_ns()) {
            return Some((end, down));
        }
    }
}

/// Logs a day's rundown the model wrote, booked as its answer was read; `elapsed` is the time since it was asked for.
pub fn log_rundown(topic: &str, text: &Text, elapsed: Duration) {
    log!("{}", text.to_rundown_line(topic, elapsed.as_secs()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock;
    use crate::wifi::radio::tests::{up, without_networks};
    use r1_funcore::base::time::Moment;
    use r1_funcore::domain::chat::recollect;
    use r1_funcore::openai::ledger::Ledger;

    #[test]
    fn pause_ends_on_network_down() {
        let down = up();
        let start = Instant::now();
        assert!(pause(Some(&down), Duration::from_millis(30)) && start.elapsed() >= Duration::from_millis(30));
        down.raise();
        let start = Instant::now();
        assert!(!pause(Some(&down), Duration::from_secs(60)) && start.elapsed() < Duration::from_secs(1));
        assert!(pause(None, Duration::from_millis(30)) && start.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn work_polled_in_stay() {
        let radio = without_networks();
        assert!(
            wait_work((&radio.online(), &mut None), Watch::new(0), |_| unreachable!()).is_none(),
            "here no network is known: nothing is asked"
        );
    }

    #[test]
    fn slow_poll_lets_stay_go() {
        use r1_funcore::openai::background::Standing;
        let (online, now) = (without_networks().online(), sys::boottime());
        let mut slot = Some(crate::wifi::radio::tests::hold(&online));
        // A machine just started has no such past: there the last poll is yet to come, and the next is waited for.
        let start = now.saturating_sub(Duration::from_secs(100));
        let last_poll = now.saturating_sub(Duration::from_secs(40)).max(start + Duration::from_secs(60));
        let mut watch = Watch::new(start.as_nanos() as u64);
        let asked_again = watch.note_poll(Poll::Pending(Standing::InProgress), last_poll.as_nanos() as u64).is_none();
        assert!(asked_again, "asked after again");
        assert!(!watch.next().1, "past the seconds its asking's network is held, a poll is a slow one");
        assert!(wait_work((&online, &mut slot), watch, |_| unreachable!()).is_none());
        assert!(
            slot.is_none(),
            "the stay handed in, a turn's own too, is let go for a slow poll; here no network is to be had for it again"
        );
    }

    #[test]
    fn cost_booked_in_held_ledger() {
        let account = crate::openai::tests::unusable();
        lock(&account.0.state).ledger.give(Some(Ledger::default()));
        let (now, entry) = (Moment::from_seconds(clock::local()), RUNDOWN.1);
        book(&account, None, entry);
        assert_eq!(account.ledger().unwrap(), Ledger::default(), "an answer that cost nothing leaves the book alone");
        book(&account, Some(Cost::Done(7_000)), entry);
        let mut expected = Ledger::default();
        expected.add(now.year, now.month, entry, 7_000);
        assert_eq!(account.ledger().unwrap(), expected, "what an answer cost is booked in the month the clock tells");
    }

    #[test]
    fn digest_of_request() {
        assert_eq!(digest("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "FIPS 180");
        assert_ne!(digest("summarize a"), digest("summarize b"));
    }

    #[test]
    fn rundown_lost_with_its_stay() {
        let (account, root) = deepinfra::failure::tests::account("rundown_lost");
        let down = up();
        down.raise();
        let asked =
            ask_rundown(&account, &down, ("news", "stories"), |thinking| recollect::to_request(thinking, "stories"));
        assert!(matches!(asked, Err(Fault::Offline(_))), "it may be asked for anew in another stay");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_key_no_request() {
        let (account, down, mut slot) = (crate::openai::tests::unusable(), up(), None);
        assert!(
            matches!(
                write_text(&account, &mut slot, Work::Recollection, "words", recollect::to_request),
                Err(Fault::Temporary(_))
            ),
            "a partition that cannot be read"
        );
        assert!(matches!(
            ask_rundown(&account, &down, ("news", "stories"), |thinking| recollect::to_request(thinking, "stories")),
            Err(Fault::Temporary(_))
        ));
        assert!(matches!(WorkPoller::new(&account), Err(Fault::Temporary(_))), "nor is anything asked after");
    }
}
