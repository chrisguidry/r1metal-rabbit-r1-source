use super::*;
use crate::domain::transom::exchange::tests::exchange;
use crate::domain::transom::pairing::to_server;
use crate::domain::transom::service::tests::response;
use crate::domain::transom::session::tests::session;
use crate::gfx::portrait::Portrait;
use alloc::string::ToString;
use alloc::{format, vec};

const DEVICE: [u8; DEVICE_BYTES] = [7; DEVICE_BYTES];
// 2026-10-16, 14:02:00 UTC.
const UTC_MS: u64 = 1_792_159_320_000;
const OK: &str = "200 OK";
const OVER: (&str, &str, &str) = (
    "401 Unauthorized",
    "WWW-Authenticate: Bearer realm=\"transom\", error=\"invalid_token\"\r\n",
    r#"{"error":"sign in again"}"#,
);

pub(super) const fn at(seconds: u64) -> Now {
    Now { up_ms: seconds * MILLIS_PER_SECOND, utc_ms: UTC_MS + seconds * MILLIS_PER_SECOND }
}

// A question as the server writes it, with `fields` besides.
pub(super) fn question(id: &str, fields: &str) -> String {
    format!(
        r#"{{"id":"{id}","from":"@deployer","to":"@sam","state":"open","replyable":true,"waiting":true,"read":false,"updated":"2026-10-16T14:00:00Z","message":{{"choices":[{{"id":"yes","label":"Yes"}}]}}{fields}}}"#
    )
}

fn list(exchanges: &[String]) -> Response {
    response(OK, "", &format!(r#"{{"exchanges":[{}]}}"#, exchanges.join(",")))
}

fn lists(exchanges: &[String]) -> Vec<Response> {
    vec![list(exchanges), list(&[]), list(&[])]
}

// The feed's opening: the device's registration, then the lists.
pub(super) fn open_feed(state: &mut State, exchanges: &[String]) -> u64 {
    let FeedStep::Open(following) = state.next_feed_step(at(0)) else { panic!("no feed is followed") };
    let opening = [vec![response("201 Created", "", "{}")], lists(exchanges)].concat();
    assert!(state.take_opening(following.generation, opening, at(0)));
    following.generation
}

// A device of `session`'s that was started with its files, `outbox` among them.
pub(super) fn started(session: &Session, outbox: &Outbox) -> State {
    let mut state = State::default();
    let texts = [Some(session.to_text()), Some(outbox.to_text(session)), None, None, None];
    state.take_files(Some(texts));
    state
}

// A device signed in and awake, whose inbox holds the question `a`.
pub(super) fn paired() -> State {
    let mut state = started(&session(), &Outbox::default());
    open_feed(&mut state, &[question("a", "")]);
    settle_files(&mut state);
    state.take_report();
    state
}

// Writes what is to be written, as a disk does that takes it.
pub(super) fn settle_files(state: &mut State) {
    while let Step::Save(_) = peek(state, at(0)) {
        state.note_saved(&[], at(0));
    }
}

// The next step, which only a request changes the state by.
fn peek(state: &mut State, now: Now) -> Step {
    let step = state.next_step(now);
    if matches!(step, Step::Ask(_)) {
        panic!("a request goes out before it is looked for: {}", state.outbox.unsent());
    }
    step
}

// As `settle_files`, where a request waits behind the files.
fn settle_files_before_asking(state: &mut State) {
    while state.dirty.contains(&true) {
        state.take_dirty();
    }
}

pub(super) fn errand(state: &mut State, now: Now) -> Errand {
    loop {
        match state.next_step(now) {
            Step::Ask(errand) => return errand,
            Step::Save(_) => state.note_saved(&[], now),
            Step::Draw => state.take_drawn(Some(DEVICE)),
            _ => panic!("nothing is asked"),
        }
    }
}

fn is_waiting(step: &Step) -> bool {
    matches!(step, Step::Wait { .. })
}

// Has the server answer what is asked next.
pub(super) fn serve(state: &mut State, now: Now, (status, headers, body): (&str, &str, &str)) -> String {
    let errand = errand(state, now);
    let path = errand.requests[0].target.path.clone();
    state.take_answers(errand, Ok(vec![response(status, headers, body)]), now);
    path
}

fn answer(id: &str, revision: u64) -> Command {
    Command::Answer { id: id.into(), revision, answer: Answer::Choice("yes".into()) }
}

pub(super) fn opened(state: &mut State) -> Detail {
    match state.take_report().opened {
        Some(Opened::Here(detail)) => *detail,
        _ => panic!("no exchange shows"),
    }
}

pub(super) fn show(state: &mut State, id: &str) {
    state.set_wanted(View::Exchange(id.into()), true, at(0));
}

fn pairing() -> Pairing {
    Pairing::parse("transom-pair:1?server=https://transom.example.com&code=c&verifier=v").unwrap()
}

fn unpaired() -> State {
    let mut state = State::default();
    state.take_files(Some([None, None, None, None, None]));
    state.set_wanted(View::Pairing, true, at(0));
    state
}

#[test]
fn pairing_to_paired() {
    let mut state = unpaired();
    assert_eq!(state.take_report().status.link, Link::Unpaired(None));
    assert!(state.take_commands(vec![Command::Pair(pairing())]));
    assert_eq!(state.take_report().status.link, Link::Pairing);
    assert_eq!(serve(&mut state, at(0), (OK, "", r#"{"token":"transom_t0ken"}"#)), "/login/app");
    let Step::Save(files) = state.next_step(at(0)) else { panic!("the session is not written at once") };
    assert_eq!(files.iter().map(|(place, _)| FILES[*place]).collect::<Vec<_>>(), ["session", "outbox", "notices"]);
    assert!(Session::parse(&files[0].1).is_some_and(|kept| kept.name.is_none() && kept.token == "transom_t0ken"));
    state.note_saved(&[], at(0));
    assert_eq!(state.take_report().status.link, Link::Pairing, "until the server tells who it is");
    assert_eq!(serve(&mut state, at(0), ("303 See Other", "Location: /@sam/exchanges\r\n", "")), "/");
    assert!(matches!(state.next_feed_step(at(0)), FeedStep::Wait(None)));
    let path = "/@sam/devices/r1-07070707070707070707070707070707";
    assert_eq!(serve(&mut state, at(0), ("503 Service Unavailable", "", "")), path);
    let link = state.take_report().status.link;
    assert_eq!(link, Link::Failed(Cause::NoAnswer), "told, until the server holds the device");
    assert_eq!(serve(&mut state, at(1), ("201 Created", "", "{}")), path, "and it is asked again soon");
    let Link::Paired(account) = state.take_report().status.link else { panic!("not paired") };
    assert_eq!((account.host.as_str(), account.handle.as_str()), ("transom.example.com", "@sam"));
    assert!(matches!(state.next_feed_step(at(0)), FeedStep::Open(_)));
}

#[test]
fn pairing_that_fails() {
    for (status, body, cause) in [
        ("400 Bad Request", r#"{"error":"this code is spent"}"#, Cause::CodeExpired),
        ("502 Bad Gateway", "<html>", Cause::NoAnswer),
        (OK, "<html>", Cause::NoAnswer),
    ] {
        let mut state = unpaired();
        state.take_commands(vec![Command::Pair(pairing())]);
        serve(&mut state, at(0), (status, "", body));
        assert_eq!(state.take_report().status.link, Link::Failed(cause), "{status}");
        assert!(is_waiting(&state.next_step(at(99))), "a spent code is not tried again");
        state.set_wanted(View::Nothing, true, at(0));
        assert_eq!(state.take_report().status.link, Link::Unpaired(None), "told where codes are scanned alone");
    }
    let mut state = unpaired();
    state.take_commands(vec![Command::Pair(pairing())]);
    assert!(matches!(state.next_step(at(0)), Step::Draw));
    state.take_drawn(None);
    assert_eq!(state.take_report().status.link, Link::Failed(Cause::Refused), "without an id no code is spent");
    assert!(is_waiting(&state.next_step(at(0))));
    state.take_commands(vec![Command::Pair(pairing())]);
    let errand = errand(&mut state, at(0));
    state.take_answers(errand, Err(Fault::Offline("no network".into())), at(0));
    assert_eq!(state.take_report().status.link, Link::Failed(Cause::NoNetwork));
}

#[test]
fn every_pairing_draws_a_new_device() {
    let mut state = unpaired();
    for _ in 0..2 {
        state.take_commands(vec![Command::Pair(pairing())]);
        assert!(matches!(state.next_step(at(0)), Step::Draw));
        serve(&mut state, at(0), ("400 Bad Request", "", r#"{"error":"this code is spent"}"#));
    }
}

#[test]
fn session_that_ends_before_it_is_registered() {
    let mut state = started(&Session { is_registered: false, ..session() }, &Outbox::default());
    assert_eq!(state.take_report().status.link, Link::Pairing, "a start in the middle of a pairing goes on with it");
    state.set_wanted(View::Inbox, true, at(0));
    serve(&mut state, at(600), OVER);
    state.set_wanted(View::Inbox, false, at(600));
    state.set_wanted(View::Pairing, true, at(601));
    assert_eq!(state.take_report().status.link, Link::Failed(Cause::CodeExpired), "told once its screen shows");
    state.set_wanted(View::Nothing, true, at(602));
    assert_eq!(state.take_report().status.link, Link::Unpaired(None));
    assert!(matches!(state.next_step(at(602)), Step::Forget));
}

#[test]
fn device_that_is_refused() {
    let mut state = started(&Session { is_registered: false, ..session() }, &Outbox::default());
    serve(&mut state, at(0), ("400 Bad Request", "", r#"{"error":"no such wake"}"#));
    assert_eq!(state.take_report().status.link, Link::Failed(Cause::Refused));
    state.note_forgotten(true, at(0));
    assert_eq!(errand(&mut state, at(0)).requests[0].target.path, "/logout");
}

#[test]
fn nameless_account_is_let_go() {
    let mut state = started(&Session { name: None, ..session() }, &Outbox::default());
    assert_eq!(serve(&mut state, at(0), ("409 Conflict", "", r#"{"error":"no usable name"}"#)), "/");
    assert_eq!(state.take_report().status.link, Link::Failed(Cause::Refused));
    assert!(matches!(state.next_step(at(0)), Step::Forget));
}

#[test]
fn answer_written_before_it_is_sent() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    let Step::Save(files) = state.next_step(at(0)) else { panic!("it is sent before it is written") };
    assert!(files.iter().any(|(place, text)| *place == OUTBOX && text.contains("\"yes\"")));
    state.note_saved(&[OUTBOX], at(0));
    assert!(is_waiting(&state.next_step(at(0))), "what is on no disk is not sent");
    let report = state.take_report().status;
    assert_eq!((report.failure, report.unsent, report.waiting), (Some(Cause::NotWritten), 1, 0));
    assert!(matches!(state.next_step(at(1)), Step::Save(_)));
    state.note_saved(&[], at(1));
    assert_eq!(serve(&mut state, at(1), (OK, "", &question("a", r#","state":"replied""#))), "/exchanges/a/reply");
    assert_eq!(state.take_report().status.unsent, 0);
}

#[test]
fn answer_is_sent_again_unchanged() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    let first = errand(&mut state, at(0));
    let request = first.requests[0].clone();
    state.take_answers(first, Err(Fault::Temporary("the connection broke".into())), at(0));
    assert!(is_waiting(&state.next_step(at(0))), "after a wait");
    for (number, seconds) in [(503, 1), (502, 3), (404, 7)] {
        assert!(errand(&mut state, at(seconds)).requests[0] == request, "{number}");
        let page = response(&format!("{number} Away"), "", "<html>");
        let again =
            Errand { requests: vec![], task: Task::Send(state.outbox.next().unwrap()), generation: state.generation };
        state.take_answers(again, Ok(vec![page]), at(seconds));
        assert_eq!(state.take_report().status.unsent, 1, "a proxy's {number} settles nothing");
    }
    let mut state = started(&session(), &state.outbox);
    assert!(errand(&mut state, at(0)).requests[0] == request, "the same after a restart, before any list is read");
}

#[test]
fn page_in_place_of_a_reply_settles_nothing() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    serve(&mut state, at(0), (OK, "", "<html>Sign in to the wifi</html>"));
    assert_eq!(state.take_report().status.unsent, 1);
}

#[test]
fn someone_answered_first() {
    let mut state = paired();
    show(&mut state, "a");
    state.take_commands(vec![answer("a", 1)]);
    let detail = opened(&mut state);
    assert!(detail.sending.is_some() && !detail.can_answer);
    let first = r#"{"error":"answered","reply":{"by":"@alex","choice":"no"}}"#;
    serve(&mut state, at(0), ("409 Conflict", "", first));
    let detail = opened(&mut state);
    assert_eq!(detail.unused.map(|unused| unused.loss), Some(Loss::AnsweredFirst));
    assert_eq!(detail.exchange.reply.map(|reply| reply.by.handle), Some("@alex".into()));
    assert_eq!((detail.exchange.standing, detail.can_answer, detail.sending), (Standing::Replied, false, None));
}

#[test]
fn stale_answer_rereads_before_it_tells() {
    let stale = ("409 Conflict", "", r#"{"error":"the exchange moved on"}"#);
    let own = question("a", r#","ongoing":true,"revision":2,"reply":{"by":"@sam","choice":"yes"}"#);
    let other = question("a", r#","ongoing":true,"revision":2,"reply":{"by":"@alex","choice":"yes"}"#);
    let changed = question("a", r#","ongoing":true,"revision":2"#);
    let closed = changed.replace("\"replyable\":true", "\"replyable\":false");
    for (reread, loss) in
        [(own, None), (other, Some(Loss::AnsweredFirst)), (changed, Some(Loss::Changed)), (closed, Some(Loss::Closed))]
    {
        let mut state = paired();
        show(&mut state, "a");
        state.take_commands(vec![answer("a", 1)]);
        serve(&mut state, at(0), stale);
        let detail = opened(&mut state);
        assert!(detail.sending.is_some() && detail.unused.is_none(), "nothing is told before the exchange is read");
        assert_eq!(serve(&mut state, at(0), (OK, "", &reread)), "/exchanges/a");
        let detail = opened(&mut state);
        assert_eq!(detail.unused.as_ref().map(|unused| unused.loss), loss, "{reread}");
        assert!(detail.sending.is_none() && detail.exchange.revision == 2);
        assert_eq!(detail.unused.is_some_and(|unused| unused.answer.is_some()), loss.is_some(), "its words are kept");
    }
}

#[test]
fn stale_answer_survives_a_reread_that_fails() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    serve(&mut state, at(0), ("409 Conflict", "", r#"{"error":"the exchange moved on"}"#));
    assert_eq!(serve(&mut state, at(0), ("503 Service Unavailable", "", "")), "/exchanges/a");
    assert_eq!(state.take_report().status.unsent, 1);
    let again = ("409 Conflict", "", r#"{"error":"the exchange moved on"}"#);
    assert_eq!(serve(&mut state, at(1), again), "/exchanges/a/reply", "it goes out again, after the others' turns");
    assert_eq!(serve(&mut state, at(1), ("404 Not Found", "", r#"{"error":"not found"}"#)), "/exchanges/a");
    assert_eq!(state.take_report().status.unsent, 0);
}

#[test]
fn changed_message_is_answered_anew() {
    let mut state = paired();
    show(&mut state, "a");
    state.take_commands(vec![answer("a", 1)]);
    serve(&mut state, at(0), ("409 Conflict", "", r#"{"error":"the exchange moved on"}"#));
    serve(&mut state, at(0), (OK, "", &question("a", r#","revision":2"#)));
    let report = state.take_report();
    assert!(report.rows.is_some_and(|rows| rows[0].is_unused));
    state.take_commands(vec![answer("a", 2)]);
    let detail = opened(&mut state);
    assert!(detail.unused.is_none() && detail.sending.is_some());
}

#[test]
fn session_that_is_over() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    serve(&mut state, at(0), ("401 Unauthorized", "", r#"{"error":"a proxy's"}"#));
    assert!(matches!(state.take_report().status.link, Link::Paired(_)), "a proxy ends no session");
    serve(&mut state, at(1), OVER);
    let report = state.take_report();
    assert_eq!(report.status.link, Link::Unpaired(Some(Farewell { is_over: true, dropped: 1 })));
    assert_eq!((report.rows, report.status.unsent), (Some(vec![]), 0));
    assert!(matches!(state.next_step(at(1)), Step::Forget));
    state.note_forgotten(true, at(1));
    let Step::Save(texts) = state.next_step(at(1)) else { panic!("how many answers went with it is not kept") };
    assert_eq!(texts, [(OUTBOX, String::from(r#"{"over":true,"dropped":1}"#))], "and nothing else of the sign-in");
    assert!(is_waiting(&state.next_step(at(1))) && matches!(state.next_feed_step(at(1)), FeedStep::Wait(None)));
}

#[test]
fn unpaired_by_the_owner() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1), Command::Unpair]);
    assert_eq!(state.take_report().status.link, Link::Unpaired(Some(Farewell { is_over: false, dropped: 1 })));
    assert!(matches!(state.next_step(at(0)), Step::Forget), "the files go whether or not the server hears of it");
    state.note_forgotten(true, at(0));
    let sign_out = errand(&mut state, at(0));
    assert_eq!(sign_out.requests[0].target.path, "/logout");
    state.take_answers(sign_out, Err(Fault::Offline("no network".into())), at(0));
    assert!(is_waiting(&state.next_step(at(9))) && state.is_off(), "it is tried once");
}

#[test]
fn files_that_stay_are_taken_away_later() {
    let mut state = paired();
    state.take_commands(vec![Command::Unpair]);
    assert!(matches!(state.next_step(at(0)), Step::Forget));
    state.note_forgotten(false, at(0));
    state.take_commands(vec![Command::Pair(pairing())]);
    assert_eq!(errand(&mut state, at(0)).requests[0].target.path, "/logout");
    assert!(is_waiting(&state.next_step(at(0))), "no code is spent before the files of the last sign-in are gone");
    assert!(matches!(state.next_step(at(1)), Step::Forget));
}

#[test]
fn leftovers_of_a_sign_in() {
    let mut state = State::default();
    state.take_files(Some([None, Some("{}".into()), None, Some("60".into()), None]));
    assert!(matches!(state.next_step(at(0)), Step::Forget));
    assert_eq!(state.take_report().status.interval.minutes(), Some(60), "the settings are the device's");
    let mut state = State::default();
    state.take_files(Some([None, None, None, Some("5".into()), None]));
    assert!(is_waiting(&state.next_step(at(0))));
}

#[test]
fn outbox_of_another_sign_in_is_not_sent() {
    let mut outbox = Outbox::default();
    outbox.put(Item { id: "a".into(), deed: Deed::End });
    let mut state = State::default();
    let other = Session { server: to_server("https://other.example.com").unwrap(), ..session() };
    state.take_files(Some([Some(session().to_text()), Some(outbox.to_text(&other)), None, None, None]));
    assert_eq!(state.take_report().status.unsent, 0);
    assert!(is_waiting(&state.next_step(at(0))));
}

#[test]
fn opening_reads_the_exchange() {
    let mut state = paired();
    state.set_wanted(View::Exchange("a".into()), false, at(0));
    assert!(opened(&mut state).is_unread, "a screen that is off shows nothing");
    show(&mut state, "a");
    assert!(!opened(&mut state).is_unread);
    assert_eq!(serve(&mut state, at(0), (OK, "", r#"{"read":1}"#)), "/@sam/read");
    state.take_commands(vec![Command::Mark { id: "a".into(), is_read: false }]);
    assert!(opened(&mut state).is_unread);
    assert_eq!(serve(&mut state, at(0), (OK, "", "{}")), "/exchanges/a/@sam");
    let generation = state.generation;
    let same = Event::Changed(Exchange::parse(&question("a", "")).unwrap().into());
    assert!(state.take_events(generation, vec![same], at(0)) && opened(&mut state).is_unread, "marked so on purpose");
    let revised = Event::Changed(Exchange::parse(&question("a", r#","revision":2"#)).unwrap().into());
    assert!(
        state.take_events(generation, vec![revised], at(0)) && !opened(&mut state).is_unread,
        "it shows as it changes"
    );
}

#[test]
fn blank_words_are_no_answer() {
    let mut state = paired();
    let words = |text: &str| Command::Answer { id: "a".into(), revision: 1, answer: Answer::Text(text.into()) };
    state.take_commands(vec![words(" \n")]);
    assert_eq!(state.take_report().status.unsent, 0);
    state.take_commands(vec![words(" At noon\n")]);
    let sent = errand(&mut state, at(0)).requests.remove(0);
    assert_eq!(sent.body, br#"{"choice":null,"text":"At noon","revision":1}"#);
}

#[test]
fn answer_to_what_closed_meanwhile() {
    let mut state = paired();
    show(&mut state, "a");
    let closed = question("a", "").replace("\"replyable\":true", "\"replyable\":false");
    let closed = Event::Changed(Exchange::parse(&closed).unwrap().into());
    let generation = state.generation;
    state.take_events(generation, vec![closed], at(0));
    state.take_commands(vec![answer("a", 1)]);
    assert_eq!(opened(&mut state).unused.map(|unused| unused.loss), Some(Loss::Closed));
}

#[test]
fn ongoing_exchange_ended() {
    let mut state = started(&session(), &Outbox::default());
    open_feed(&mut state, &[question("a", r#","ongoing":true"#), question("b", "")]);
    show(&mut state, "a");
    assert!(opened(&mut state).can_end);
    state.take_commands(vec![Command::End("a".into()), Command::End("b".into())]);
    let detail = opened(&mut state);
    assert!(detail.is_ending && !detail.can_end);
    assert_eq!(state.take_report().status.unsent, 1, "only what goes on is ended");
    let ended = question("a", r#","ongoing":true,"revision":2"#).replace("\"open\"", "\"ended\"");
    assert_eq!(serve(&mut state, at(0), (OK, "", &ended)), "/exchanges/a/end");
    assert!(!opened(&mut state).exchange.is_open());
}

#[test]
fn end_that_is_not_taken() {
    let closed = question("a", r#","ongoing":true"#).replace("\"open\"", "\"ended\"");
    for (status, loss) in [("409 Conflict", Loss::Closed), ("403 Forbidden", Loss::Refused)] {
        let mut state = started(&session(), &Outbox::default());
        open_feed(&mut state, &[question("a", r#","ongoing":true"#)]);
        show(&mut state, "a");
        state.is_name_fresh = true;
        state.outbox = Outbox::default();
        state.take_commands(vec![Command::End("a".into())]);
        serve(&mut state, at(0), (status, "", r#"{"error":"no"}"#));
        if loss == Loss::Closed {
            assert_eq!(serve(&mut state, at(0), (OK, "", &closed)), "/exchanges/a", "only the exchange tells");
        }
        let detail = opened(&mut state);
        assert_eq!(detail.unused.map(|unused| (unused.loss, unused.answer)), Some((loss, None)), "{status}");
        assert_eq!(state.take_report().status.unsent, 0);
    }
}

#[test]
fn feed_tells_news() {
    let mut state = started(&session(), &Outbox::default());
    let generation = open_feed(&mut state, &[question("a", "")]);
    let report = state.take_report();
    assert!(report.status.is_connected && !report.has_notice && report.rows.is_some_and(|rows| rows.len() == 1));
    let new = question("b", "").replace("14:00:00", "14:01:00");
    let events = vec![Event::Changed(Exchange::parse(&new).unwrap().into()), Event::Gone("a".into())];
    assert!(state.take_events(generation, events, at(0)));
    let report = state.take_report();
    assert!(report.has_notice && report.rows.is_some_and(|rows| rows.len() == 1 && rows[0].id == "b"));
    assert_eq!((report.status.waiting, state.take_report().has_notice, state.take_report().rows), (1, false, None));
}

#[test]
fn feed_that_ends_is_opened_after_a_wait() {
    let mut state = started(&session(), &Outbox::default());
    let generation = open_feed(&mut state, &[]);
    state.note_feed_end(generation, None, at(0));
    let report = state.take_report().status;
    assert_eq!((report.is_connected, report.failure), (false, None), "a feed that ends is opened again unremarked");
    let mut now = 0;
    for wait in [1, 2, 4, 8, 16, 32, 60, 60] {
        let FeedStep::Wait(Some(left)) = state.next_feed_step(at(now)) else { panic!("no wait") };
        assert_eq!(left.as_secs(), wait);
        now += wait;
        assert!(matches!(state.next_feed_step(at(now)), FeedStep::Open(_)));
        state.note_feed_end(generation, Some(&Fault::Offline("no network".into())), at(now));
    }
    assert_eq!(state.take_report().status.failure, Some(Cause::NoNetwork));
    state.set_wanted(View::Nothing, false, at(now));
    assert!(matches!(state.next_feed_step(at(now)), FeedStep::Wait(None)) && !state.is_followed(generation));
    assert!(state.is_off(), "a device asleep follows no feed");
    state.set_wanted(View::Nothing, true, at(now));
    assert!(matches!(state.next_feed_step(at(now)), FeedStep::Open(_)), "awake it is opened at once");
}

#[test]
fn feed_of_an_earlier_sign_in_tells_nothing() {
    let mut state = paired();
    let generation = state.generation;
    state.take_commands(vec![Command::Unpair]);
    let event = Event::Changed(exchange("b", "").into());
    assert!(!state.take_events(generation, vec![event], at(0)) && !state.take_opening(generation, Vec::new(), at(0)));
    assert_eq!(state.inbox.all().count(), 0);
}

#[test]
fn renamed_owner_is_asked_for_once() {
    let mut state = started(&session(), &Outbox::default());
    let generation = state.generation;
    assert!(!state.take_feed_answer(generation, &response("308 Permanent Redirect", "Location: /@samuel\r\n", "")));
    state.note_feed_end(generation, None, at(0));
    assert_eq!(serve(&mut state, at(0), ("303 See Other", "Location: /@samuel/exchanges\r\n", "")), "/");
    let FeedStep::Open(following) = state.next_feed_step(at(0)) else { panic!("no feed is followed") };
    assert_eq!(following.request.target.path, "/@samuel/exchanges");
    // Refused under the name the server has just told, a mark is no matter of the name.
    let mut state = paired();
    state.take_commands(vec![Command::Mark { id: "a".into(), is_read: true }]);
    let refusal = ("403 Forbidden", "", r#"{"error":"not yours"}"#);
    let named = ("303 See Other", "Location: /@sam/exchanges\r\n", "");
    let paths = [refusal, named, refusal].map(|answer| serve(&mut state, at(0), answer));
    assert_eq!(paths, ["/@sam/read", "/", "/@sam/read"]);
    settle_files(&mut state);
    assert!(is_waiting(&state.next_step(at(0))));
}

#[test]
fn alarm_fetches_once_and_rests() {
    let mut state = paired();
    state.set_wanted(View::Nothing, false, at(0));
    let Step::Wait { alarm_s, .. } = state.next_step(at(0)) else { panic!("no wait") };
    assert_eq!(alarm_s, Some(at(900).utc_s()), "every fifteen minutes on a new device");
    assert!(!state.take_alarm(at(899)) && state.is_off() && state.take_alarm(at(900)) && !state.is_off());
    assert!(is_waiting(&state.next_step(at(900))), "for the radio");
    assert!(state.grant_radio() && !state.grant_radio());
    let fetch = errand(&mut state, at(901));
    assert_eq!(fetch.requests.len(), LISTS.len());
    let new = question("b", "").replace("14:00:00", "14:01:00");
    state.take_answers(fetch, Ok(lists(&[question("a", ""), new])), at(902));
    settle_files(&mut state);
    assert!(state.is_off() && state.take_report().has_notice);
    let Step::Wait { alarm_s, .. } = state.next_step(at(902)) else { panic!("no wait") };
    assert_eq!(alarm_s, Some(at(1800).utc_s()));
}

#[test]
fn alarm_gives_up() {
    let mut state = paired();
    state.set_wanted(View::Nothing, false, at(0));
    assert!(state.take_alarm(at(900)));
    assert!(matches!(state.next_step(at(945)), Step::Tell) && state.is_off(), "the radio never came");
    assert!(state.take_alarm(at(1800)) && state.grant_radio());
    let fetch = errand(&mut state, at(1800));
    state.take_answers(fetch, Err(Fault::Temporary("no answer".into())), at(1830));
    assert!(state.is_off(), "the next alarm tries again");
}

#[test]
fn no_alarm_without_an_interval_or_a_session() {
    let mut state = paired();
    state.take_commands(vec![Command::SetInterval(Interval::ALL[0])]);
    state.set_wanted(View::Nothing, false, at(0));
    settle_files(&mut state);
    assert!(matches!(state.next_step(at(0)), Step::Wait { alarm_s: None, .. }));
    let mut state = unpaired();
    state.set_wanted(View::Nothing, false, at(0));
    assert!(matches!(state.next_step(at(0)), Step::Wait { alarm_s: None, .. }) && !state.take_alarm(at(9999)));
}

#[test]
fn clock_set_back_moves_the_alarm() {
    let mut state = paired();
    state.set_wanted(View::Nothing, false, at(5000));
    let Step::Wait { alarm_s, .. } = state.next_step(at(100)) else { panic!("no wait") };
    assert_eq!(alarm_s, Some(at(1000).utc_s()));
}

#[test]
fn answer_goes_out_as_the_device_goes_to_sleep() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    state.set_wanted(View::Nothing, false, at(0));
    assert!(!state.is_off() && state.grant_radio());
    assert_eq!(serve(&mut state, at(1), (OK, "", &question("a", r#","replyable":false"#))), "/exchanges/a/reply");
    settle_files(&mut state);
    assert!(state.is_off());
}

#[test]
fn thread_that_ended_holds_no_sleep_off() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    state.set_wanted(View::Nothing, false, at(0));
    state.end_thread();
    assert!(state.is_off());
}

#[test]
fn exchange_that_is_gone() {
    let mut state = paired();
    show(&mut state, "b");
    assert_eq!(state.take_report().opened, Some(Opened::Gone(None)));
    assert_eq!(state.take_report().opened.map(|_| "again".to_string()), None);
}

#[test]
fn end_that_other_changes_reached_first_is_sent_again() {
    let ongoing = question("a", r#","ongoing":true"#);
    let mut state = started(&session(), &Outbox::default());
    open_feed(&mut state, core::slice::from_ref(&ongoing));
    show(&mut state, "a");
    state.outbox = Outbox::default();
    state.take_commands(vec![Command::End("a".into())]);
    serve(&mut state, at(0), ("409 Conflict", "", r#"{"error":"end it again"}"#));
    assert_eq!(serve(&mut state, at(0), (OK, "", &ongoing)), "/exchanges/a");
    let detail = opened(&mut state);
    assert!(detail.is_ending && detail.unused.is_none(), "it goes on, and its end is still to come");
    assert!(is_waiting(&state.next_step(at(0))), "after a wait");
    assert_eq!(serve(&mut state, at(1), (OK, "", &ongoing.replace("\"open\"", "\"ended\""))), "/exchanges/a/end");
}

#[test]
fn owner_named_by_a_domain() {
    let nameless = Session { name: None, is_registered: false, ..session() };
    let mut state = started(&nameless, &Outbox::default());
    serve(&mut state, at(0), ("303 See Other", "Location: /@sam.example.com/exchanges\r\n", ""));
    let registration = serve(&mut state, at(0), ("201 Created", "", "{}"));
    assert!(registration.starts_with("/@sam.example.com/devices/"), "{registration}");
}

const REPLACED: (&str, &str, &str) = ("409 Conflict", "", r#"{"error":"the exchange is replaced"}"#);

#[test]
fn answer_not_taken_shows_whatever_became_of_its_exchange() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    serve(&mut state, at(0), REPLACED);
    let replaced =
        question("a", "").replace("\"open\"", "\"replaced\"").replace("\"replyable\":true", "\"replyable\":false");
    serve(&mut state, at(0), (OK, "", &replaced));
    assert!(state.take_report().rows.is_some_and(|rows| rows.len() == 1 && rows[0].is_unused), "replaced");

    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    let generation = state.generation;
    state.take_events(generation, vec![Event::Gone("a".into())], at(0));
    show(&mut state, "a");
    assert!(!opened(&mut state).can_answer, "gone, it takes nothing more");
    serve(&mut state, at(0), ("410 Gone", "", r#"{"error":"exchange a was deleted"}"#));
    assert!(state.take_report().rows.is_some_and(|rows| rows.len() == 1 && rows[0].is_unused), "gone");
}

#[test]
fn answer_not_taken_is_kept_over_a_restart() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    serve(&mut state, at(0), ("410 Gone", "", r#"{"error":"exchange a was deleted"}"#));
    let mut state = started(&session(), &state.outbox);
    assert_eq!(state.take_report().status.lost, ["a"], "none of the exchanges held tells of it");
    show(&mut state, "a");
    let Some(Opened::Gone(Some(unused))) = state.take_report().opened else { panic!("its words are lost") };
    assert!(unused.loss == Loss::Refused && unused.answer == Some(Answer::Choice("yes".into())));
    open_feed(&mut state, &[question("a", "")]);
    let report = state.take_report();
    assert!(report.status.lost.is_empty() && report.rows.is_some_and(|rows| rows[0].is_unused), "its row does now");
}

#[test]
fn answer_not_taken_is_let_go_of() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    serve(&mut state, at(0), ("410 Gone", "", r#"{"error":"exchange a was deleted"}"#));
    settle_files(&mut state);
    state.take_commands(vec![Command::LetGo("a".into())]);
    assert!(state.take_report().rows.is_some_and(|rows| !rows[0].is_unused));
    let Step::Save(texts) = state.next_step(at(0)) else { panic!("the file still tells of it") };
    assert!(texts[0].1.ends_with(r#""unused":[],"items":[]}"#));
}

#[test]
fn dropped_answers_are_told_after_a_restart() {
    let mut state = State::default();
    state.take_files(Some([None, Some(r#"{"over":true,"dropped":2}"#.into()), None, None, None]));
    let farewell = Farewell { is_over: true, dropped: 2 };
    assert_eq!(state.take_report().status.link, Link::Unpaired(Some(farewell)));
    assert!(is_waiting(&state.next_step(at(0))), "it is no leftover to take away");
    state.set_wanted(View::Pairing, true, at(0));
    state.take_commands(vec![Command::Pair(pairing())]);
    state.take_drawn(Some(DEVICE));
    serve(&mut state, at(0), ("400 Bad Request", "", r#"{"error":"the code has expired"}"#));
    state.set_wanted(View::Nothing, true, at(0));
    assert_eq!(
        state.take_report().status.link,
        Link::Unpaired(Some(farewell)),
        "a pairing that failed changes nothing"
    );
}

#[test]
fn files_not_read_are_not_taken_for_none() {
    for texts in [None, Some([Some("no session".into()), Some("{}".into()), None, None, None])] {
        let mut state = State::default();
        state.take_files(texts);
        assert_eq!(state.take_report().status.link, Link::Unreadable);
        assert!(is_waiting(&state.next_step(at(0))), "what is there stays");
        state.set_wanted(View::Pairing, true, at(0));
        state.take_commands(vec![Command::Pair(pairing())]);
        state.take_drawn(Some(DEVICE));
        serve(&mut state, at(0), (OK, "", r#"{"token":"transom_new"}"#));
        let Step::Save(texts) = state.next_step(at(0)) else { panic!("the sign-in is not kept") };
        assert_eq!(texts.len(), 3, "a pairing begins anew over it");
    }
}

const BROKEN: (&str, &str, &str) = ("500 Internal Server Error", "", r#"{"error":"broken"}"#);

#[test]
fn answer_that_fails_lets_the_others_by() {
    let mut state = started(&session(), &Outbox::default());
    open_feed(&mut state, &[question("a", ""), question("b", "")]);
    state.take_commands(vec![answer("a", 1), answer("b", 1)]);
    assert_eq!(serve(&mut state, at(0), BROKEN), "/exchanges/a/reply");
    assert_eq!(serve(&mut state, at(1), BROKEN), "/exchanges/b/reply");
    assert_eq!(serve(&mut state, at(3), (OK, "", "<html>")), "/exchanges/a/reply", "a page is no better");
    assert_eq!(serve(&mut state, at(7), BROKEN), "/exchanges/b/reply");
    assert_eq!(state.take_report().status.unsent, 2);
}

#[test]
fn answer_that_fails_lets_read_marks_by() {
    let mut state = started(&session(), &Outbox::default());
    open_feed(&mut state, &[question("a", ""), question("b", ""), question("c", "")]);
    let read = |id: &str| Command::Mark { id: id.into(), is_read: true };
    state.take_commands(vec![answer("a", 1), read("b")]);
    let turns = [0, 1, 3, 7, 15].map(|turn| {
        state.take_commands(if turn == 3 { vec![read("c")] } else { vec![] });
        serve(&mut state, at(turn), if turn == 1 { (OK, "", "{}") } else { BROKEN })
    });
    let (reply, marks) = ("/exchanges/a/reply", "/@sam/read");
    assert_eq!(turns, [reply, marks, reply, marks, reply], "and marks that fail let it by");
}

// Sends the device to sleep and lets the alarm ring, the radio granted.
fn alarmed(state: &mut State) -> Now {
    state.set_wanted(View::Nothing, false, at(0));
    let now = at(900);
    assert!(state.take_alarm(now) && state.grant_radio());
    now
}

#[test]
fn alarm_fetches_before_it_sends() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    settle_files_before_asking(&mut state);
    let now = alarmed(&mut state);
    let fetch = errand(&mut state, now);
    assert_eq!(fetch.requests.len(), LISTS.len());
    let (status, headers, body) = BROKEN;
    state.take_answers(fetch, Ok(vec![response(status, headers, body)]), now);
    assert!(!state.is_off(), "lists that fail keep no answer back");
    let later = Now { up_ms: now.up_ms + MILLIS_PER_SECOND, ..now };
    assert_eq!(serve(&mut state, later, BROKEN), "/exchanges/a/reply");
    assert!(state.is_off(), "the next alarm tries again");
}

#[test]
fn disk_that_takes_nothing_keeps_no_fetch_back() {
    let mut state = paired();
    state.dirty[NOTICES] = true;
    let now = alarmed(&mut state);
    let Step::Save(_) = state.next_step(now) else { panic!("nothing is written") };
    state.note_saved(&[NOTICES], now);
    assert!(matches!(state.next_step(now), Step::Ask(errand) if errand.requests.len() == LISTS.len()));
}

#[test]
fn thread_that_ended_holds_no_later_sleep_off() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    state.end_thread();
    state.set_wanted(View::Nothing, false, at(1));
    assert!(state.is_off());
}

#[test]
fn feed_that_closes_at_once_is_left_alone_longer() {
    let mut state = started(&session(), &Outbox::default());
    let wait = |state: &State, now: Now| match state.next_feed_step(now) {
        FeedStep::Wait(wait) => wait.map(|wait| wait.as_secs()),
        FeedStep::Open(_) => None,
    };
    let generation = open_feed(&mut state, &[]);
    state.note_feed_end(generation, None, at(0));
    assert_eq!(wait(&state, at(0)), Some(1));
    state.take_opening(generation, [vec![response(OK, "", "{}")], lists(&[])].concat(), at(1));
    state.note_feed_end(generation, None, at(1));
    assert_eq!(wait(&state, at(1)), Some(2), "it stood for no time");
    state.take_opening(generation, [vec![response(OK, "", "{}")], lists(&[])].concat(), at(3));
    state.note_feed_end(generation, None, at(63));
    assert_eq!(wait(&state, at(63)), Some(1), "this one stood for a minute");
}

#[test]
fn new_name_is_asked_for_once_a_message_goes_to_it() {
    let mut state = paired();
    let generation = state.generation;
    let to_other = question("b", "").replace("@sam", "@samuel");
    let told = |text: &str| vec![Event::Changed(Exchange::parse(text).unwrap().into())];
    state.take_events(generation, told(&to_other), at(0));
    settle_files_before_asking(&mut state);
    serve(&mut state, at(0), ("303 See Other", "Location: /@samuel/exchanges\r\n", ""));
    assert_eq!(state.me(), "@samuel");
    state.take_events(generation, told(&question("c", "")), at(0));
    serve(&mut state, at(0), ("303 See Other", "Location: /@samuel/exchanges\r\n", ""));
    state.take_events(generation, told(&question("d", "")), at(0));
    settle_files(&mut state);
    assert!(is_waiting(&peek(&mut state, at(0))), "the same name is not asked about twice");
}

#[test]
fn answer_goes_to_the_revision_shown() {
    let mut state = paired();
    let generation = state.generation;
    let revised = Event::Changed(Exchange::parse(&question("a", r#","revision":2"#)).unwrap().into());
    state.take_events(generation, vec![revised], at(0));
    state.take_commands(vec![answer("a", 1)]);
    let sent = errand(&mut state, at(0)).requests.remove(0);
    assert_eq!(sent.body, br#"{"choice":"yes","text":null,"revision":1}"#, "the one the owner read, not the latest");
}

#[test]
fn answers_of_an_earlier_sign_in_are_not_taken() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    let earlier = errand(&mut state, at(0));
    state.take_commands(vec![Command::Unpair, Command::Pair(pairing())]);
    state.note_forgotten(true, at(0));
    settle_files_before_asking(&mut state);
    let _sign_out = errand(&mut state, at(0));
    state.take_drawn(Some(DEVICE));
    serve(&mut state, at(0), (OK, "", r#"{"token":"transom_new"}"#));
    let (status, headers, body) = OVER;
    state.take_answers(earlier, Ok(vec![response(status, headers, body)]), at(0));
    assert_eq!(state.take_report().status.link, Link::Pairing, "the new sign-in is not over");
}

#[test]
fn request_under_way_holds_the_sleep_off() {
    let mut state = paired();
    let now = alarmed(&mut state);
    let fetch = errand(&mut state, now);
    state.window = None;
    assert!(!state.is_off());
    state.take_answers(fetch, Ok(lists(&[])), now);
    assert!(state.is_off());
}

#[test]
fn page_settles_no_mark_and_no_end() {
    let mut state = started(&session(), &Outbox::default());
    open_feed(&mut state, &[question("a", r#","ongoing":true"#)]);
    state.take_commands(vec![Command::End("a".into())]);
    serve(&mut state, at(0), (OK, "", "<html>Sign in to the wifi</html>"));
    assert!(state.outbox.is_ending("a"));
    let mut state = paired();
    show(&mut state, "a");
    serve(&mut state, at(0), (OK, "", "<html>Sign in to the wifi</html>"));
    assert_eq!(state.outbox.mark_of("a"), Some(true));
}

#[test]
fn exchange_answered_is_read() {
    let mut state = paired();
    state.take_commands(vec![answer("a", 1)]);
    serve(&mut state, at(0), (OK, "", &question("a", r#","revision":2"#)));
    assert!(state.take_report().rows.is_some_and(|rows| !rows[0].is_unread), "though its copy says otherwise");
}

#[test]
fn radio_is_granted_anew_for_each_sleep_and_alarm() {
    let mut state = paired();
    let now = alarmed(&mut state);
    assert!(state.take_alarm(Now { utc_ms: now.utc_ms + 900 * MILLIS_PER_SECOND, ..now }));
    assert!(matches!(state.next_step(now), Step::Wait { limit: Some(_), .. }), "the last alarm's grant is spent");
    state.set_wanted(View::Nothing, true, now);
    state.take_commands(vec![answer("a", 1)]);
    settle_files_before_asking(&mut state);
    state.set_wanted(View::Nothing, false, now);
    assert!(matches!(state.next_step(now), Step::Wait { limit: Some(_), .. }), "so is that of the last sleep");
}

#[test]
fn unpaired_device_has_nothing_to_do() {
    let mut state = State::default();
    state.take_files(Some([None, None, None, None, None]));
    for is_awake in [true, false, true] {
        state.set_wanted(View::Nothing, is_awake, at(0));
        assert!(matches!(state.next_step(at(0)), Step::Wait { alarm_s: None, limit: None }), "no file and no time");
        assert!(matches!(state.next_feed_step(at(0)), FeedStep::Wait(None)) && state.is_off(), "no network");
        assert!(!state.take_alarm(at(90_000)));
    }
}

#[test]
fn half_a_pairing_gives_way_to_a_new_code() {
    let mut state = unpaired();
    state.take_commands(vec![Command::Pair(pairing())]);
    serve(&mut state, at(0), (OK, "", r#"{"token":"transom_t0ken"}"#));
    serve(&mut state, at(0), BROKEN);
    assert_eq!(state.take_report().status.link, Link::Failed(Cause::NoAnswer));
    state.take_commands(vec![Command::Pair(pairing())]);
    assert_eq!(state.take_report().status.link, Link::Pairing);
    assert!(matches!(state.next_step(at(0)), Step::Forget));
    state.note_forgotten(true, at(0));
    assert_eq!(serve(&mut state, at(0), BROKEN), "/logout", "the server is told once of the one let go");
    assert_eq!(serve(&mut state, at(0), (OK, "", r#"{"token":"transom_t1ken"}"#)), "/login/app");
    assert_eq!(serve(&mut state, at(0), ("303 See Other", "Location: /@sam/exchanges\r\n", "")), "/");
}

#[test]
fn message_marked_unread_does_not_sound_again() {
    let mut state = started(&session(), &Outbox::default());
    let generation = open_feed(&mut state, &[question("a", "")]);
    let sounds = [("false", 1), ("true", 1), ("false", 1), ("true", 1), ("false", 2)].map(|(is_read, revision)| {
        let fields = format!(r#""read":{is_read},"revision":{revision},"alerted":{revision},"alerted_at":"2026-10-16T14:01:00Z","updated":"2026-10-16T14:01:00Z""#);
        state.take_events(generation, vec![Event::Changed(exchange("b", &format!(r#""state":"open","question":true,{fields}"#)).into())], at(0));
        state.take_report().has_notice
    });
    assert_eq!(sounds, [true, false, false, false, true], "but one that changed does");
}

const PICTURED: &str = r#"{"exchanges":[
    {"id":"a","from":"@deployer","from_picture":"https://transom.example.com/@deployer/picture?v=2","to":"@sam","read":true,"updated":"2026-10-16T14:00:00Z"},
    {"id":"b","from":"@sam","from_picture":"/@sam/picture?v=1","to":"@alex","to_picture":"/@alex/picture?v=1","updated":"2026-10-16T14:01:00Z"},
    {"id":"c","from":"@crawler","from_picture":"https://elsewhere.example.com/me.png","to":"@sam","read":true,"updated":"2026-10-16T14:02:00Z"}]}"#;

// A paired device whose live feed is open, and whose inbox is as `list` tells it.
fn pictured(list: &str) -> State {
    let mut state = paired();
    settle_files(&mut state);
    let FeedStep::Open(following) = state.next_feed_step(at(0)) else { panic!("no feed is followed") };
    let none = || response(OK, "", r#"{"exchanges":[]}"#);
    let opening = vec![response("201 Created", "", "{}"), response(OK, "", list), none(), none()];
    assert!(state.take_opening(following.generation, opening, at(0)));
    state
}

// Has every picture that is asked for come to the same, and tells their paths.
fn fetch_pictures(state: &mut State, outcome: &Outcome) -> Vec<String> {
    let mut paths = Vec::new();
    while let Some(errand) = state.next_picture() {
        paths.push(errand.request.target.path.clone());
        state.take_picture(errand, outcome.clone());
    }
    paths
}

fn portrait() -> Portrait {
    let pixels: Vec<u32> = (0..64).map(|at| if at % 8 < 4 { 0xFF00_0000 } else { 0xFFFF_FFFF }).collect();
    Portrait::from_pixels(&pixels, 8).unwrap()
}

#[test]
fn pictures_come_from_the_server_alone() {
    let mut state = pictured(PICTURED);
    assert!(state.begin_pictures());
    assert!(!state.begin_pictures(), "one thread is at it");
    let paths = fetch_pictures(&mut state, &Outcome::Read(Some(portrait())));
    assert_eq!(paths, ["/@alex/picture?v=1", "/@deployer/picture?v=2"], "whom the owner wrote to, not the owner");
    assert!(!state.begin_pictures(), "each is fetched once");
    let rows = state.take_report().rows.unwrap();
    let drawn: Vec<(&str, bool)> = rows.iter().map(|row| (row.id.as_str(), row.picture.is_some())).collect();
    assert_eq!(drawn, [("c", false), ("b", true), ("a", true)]);
}

#[test]
fn pictures_are_kept_until_the_sign_in_ends() {
    let mut state = pictured(PICTURED);
    fetch_pictures(&mut state, &Outcome::Read(Some(portrait())));
    let Step::Save(files) = state.next_step(at(0)) else { panic!("nothing is written") };
    let [(PICTURES, text)] = &files[..] else { panic!("other files are written") };
    let mut later = State::default();
    later.take_files(Some([Some(session().to_text()), None, None, None, Some(text.clone())]));
    assert_eq!(later.pictures.to_text(), *text);
    later.take_commands(vec![Command::Unpair]);
    assert_eq!(later.pictures.to_text(), Pictures::default().to_text());
}

#[test]
fn pictures_are_fetched_by_a_device_awake_alone() {
    let mut state = pictured(PICTURED);
    let errand = state.next_picture().unwrap();
    state.set_wanted(View::Nothing, false, at(0));
    assert!(!state.begin_pictures());
    assert!(!state.take_picture(errand, Outcome::Lost));
    state.set_wanted(View::Nothing, true, at(1));
    assert_eq!(state.next_picture().unwrap().address, "/@alex/picture?v=1", "a sleep is no fault of the picture's");
}

#[test]
fn picture_of_an_earlier_sign_in_is_let_go_of() {
    let mut state = pictured(PICTURED);
    let errand = state.next_picture().unwrap();
    state.take_commands(vec![Command::Unpair]);
    assert!(!state.take_picture(errand, Outcome::Read(Some(portrait()))));
    assert_eq!(state.pictures.to_text(), Pictures::default().to_text());
}

#[test]
fn picture_is_read_once_the_disk_knows_of_it() {
    let mut state = pictured(PICTURED);
    let errand = state.next_picture().unwrap();
    state.begin_reading(&errand);
    assert_eq!(state.can_read(&errand), None);
    let Step::Save(files) = state.next_step(at(0)) else { panic!("nothing is written") };
    assert!(files[0].1.contains("/@alex/picture?v=1 1\n"), "{}", files[0].1);
    assert_eq!(state.can_read(&errand), None, "not before the disk has it");
    state.note_saved(&[], at(0));
    assert_eq!(state.can_read(&errand), Some(true));
}

#[test]
fn picture_the_disk_does_not_know_of_is_not_read() {
    let mut state = pictured(PICTURED);
    let errand = state.next_picture().unwrap();
    state.begin_reading(&errand);
    let Step::Save(_) = state.next_step(at(0)) else { panic!("nothing is written") };
    state.note_saved(&[PICTURES], at(0));
    assert_eq!(state.can_read(&errand), Some(false));
    state.begin_reading(&errand);
    state.take_commands(vec![Command::Unpair]);
    assert_eq!(state.can_read(&errand), Some(false), "nor one of a sign-in that is over");
}
