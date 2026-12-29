use super::*;
use crate::base::pixel::PixelFormat;
use crate::domain::cause::Cause;
use crate::domain::transom::drafts::{Draft as Said, Kept, Report as SaidReport};
use crate::domain::transom::feed::Feed;
use crate::domain::transom::service::Response;
use crate::domain::transom::state::{FeedStep, Now, State};
use crate::input::Event;
use crate::ui::item::Item;
use alloc::vec;

const SESSION: &str = r#"{"server":"https://transom.example.com","token":"transom_t0ken","device":"r1-1","name":"sam","registered":true}"#;
const LOST: &str = r#"{"session":"https://transom.example.com r1-1","unused":[{"loss":"refused","id":"old","kind":"text","text":"The blue one","revision":0}],"items":[]}"#;
const CODE: &[u8] = b"transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=c0de&verifier=ver1-f_ier";
// More detents than any page here has.
const FAR: usize = 40;
const CLICK_NS: u64 = 50_000_000;

const fn now() -> Now {
    Now { up_ms: 0, utc_ms: 1_792_173_600_000 }
}

fn response(status: &str, headers: &str, body: &str) -> Response {
    Response::from_bytes(format!("HTTP/1.1 {status}\r\n{headers}\r\n{body}").as_bytes()).unwrap()
}

// A question to the owner with two choices, `fields` before what it says.
fn question(id: &str, fields: &str) -> String {
    format!(
        r#"{{"id":"{id}","from":"@deployer","to":"@sam","state":"open","question":true,"replyable":true,"waiting":true,"updated":"2026-10-16T14:00:00Z",{fields}"message":{{"summary":"Deploy?","choices":[{{"id":"yes","label":"Yes"}},{{"id":"no","label":"No"}}]}}}}"#
    )
}

fn list(exchanges: &[String]) -> Response {
    response("200 OK", "", &format!(r#"{{"exchanges":[{}]}}"#, exchanges.join(",")))
}

// An owner before the screens, over the state the device's threads keep.
struct Owner {
    ui: Ui,
    state: State,
    generation: u64,
    now_ns: u64,
    // All the screens asked of the threads, in its order.
    asked: Vec<Command>,
    bids: Vec<Bid<Chore>>,
}

impl Owner {
    fn new(session: Option<&str>, outbox: Option<&str>) -> Owner {
        let mut state = State::default();
        state.take_files(Some([session.map(String::from), outbox.map(String::from), None, None]));
        let ui = Ui::new(480, 564, PixelFormat::XRGB8888, Vec::new());
        let mut owner = Owner { ui, state, generation: 0, now_ns: 0, asked: Vec::new(), bids: Vec::new() };
        owner.serve();
        owner
    }

    fn paired(outbox: Option<&str>, exchanges: &[String]) -> Owner {
        let mut owner = Owner::new(Some(SESSION), outbox);
        owner.follow(exchanges);
        owner.ui.open_transom();
        owner.serve();
        owner
    }

    // The owner before the page of the only question.
    fn before(fields: &str) -> Owner {
        let mut owner = Owner::paired(None, &[question("a", fields)]);
        owner.click();
        assert_eq!(owner.ui.transom.open.id, "a");
        owner.asked.clear();
        owner
    }

    // Opens the feed on those exchanges.
    fn follow(&mut self, exchanges: &[String]) {
        let FeedStep::Open(following) = self.state.next_feed_step(now()) else { panic!("no feed is followed") };
        self.generation = following.generation;
        let opening = vec![response("201 Created", "", "{}"), list(exchanges), list(&[]), list(&[])];
        self.state.take_opening(following.generation, opening, now());
        self.serve();
    }

    // Gives the threads what the screens ask, and shows the screens what there is.
    fn serve(&mut self) {
        self.state.set_wanted(self.ui.transom_view(), true, now());
        let commands = self.ui.take_transom_commands();
        self.asked.extend(commands.iter().cloned());
        self.state.take_commands(commands);
        self.bids.extend(self.ui.take_transom_bids());
        let _ = self.ui.take_transom_report(self.state.take_report(), self.now_ns);
    }

    fn tell(&mut self, name: &str, data: &str) {
        let events = Feed::default().take(format!("event: {name}\ndata: {data}\n\n").as_bytes()).unwrap();
        self.state.take_events(self.generation, events, now());
        self.serve();
    }

    fn act(&mut self, event: Event, after_ns: u64) {
        self.now_ns += after_ns;
        let _ = self.ui.handle(event, self.now_ns);
        self.serve();
    }

    fn turn(&mut self, detents: usize) {
        (0..detents).for_each(|_| self.act(Event::Wheel(-1), CLICK_NS));
    }

    fn click(&mut self) {
        self.act(Event::PttDown, CLICK_NS);
        self.act(Event::PttUp, CLICK_NS);
    }

    fn say(&mut self, phase: Phase, draft: Option<&str>, kept: Option<&str>) {
        let draft = draft.map(|words| Said { exchange: "a".into(), words: words.into() });
        let kept = kept.map(|id| Kept { exchange: id.into(), seconds: 6 });
        let _ = self.ui.take_transom_draft(SaidReport { phase, draft, kept }, self.now_ns);
        self.serve();
    }

    fn word(&self) -> String {
        let mut word = String::new();
        self.ui.write_exchange_word(self.now_ns, &mut word);
        word
    }

    // The page's stops as they read, those chosen marked.
    fn stops(&self) -> Vec<String> {
        let open = &self.ui.transom.open;
        let blocks = self.ui.transom.blocks.iter();
        let read = blocks.map(|block| {
            format!("{}{}", if open.chosen == Some(block.span.stop) { "> " } else { "" }, block.rows[0].0)
        });
        read.collect()
    }

    // True where a line of the page's text holds the words.
    fn tells(&self, words: &str) -> bool {
        self.ui.transom.lines.iter().any(|line| format!("{line:?}").contains(words))
    }

    // The sent answers' words or keys, each with its exchange and revision.
    fn sent(&self) -> Vec<(&str, u64, &str)> {
        let sent = self.asked.iter().filter_map(|command| match command {
            Command::Answer { id, revision, answer: Answer::Text(words) | Answer::Choice(words) } => {
                Some((id.as_str(), *revision, words.as_str()))
            }
            _ => None,
        });
        sent.collect()
    }

    fn told(&self) -> Item {
        self.ui.farewell_item().expect("a line on the window that pairs")
    }
}

#[test]
fn click_with_nothing_chosen_sends_nothing() {
    let mut owner = Owner::before("");
    assert_eq!((owner.stops(), owner.word()), (vec!["Yes".into(), "No".into()], "HOLD TO TALK".into()));
    owner.click();
    owner.click();
    assert!(owner.sent().is_empty());
}

#[test]
fn choice_sent_once_as_it_was_read() {
    let mut owner = Owner::before(r#""revision":3,"#);
    owner.turn(2);
    assert_eq!((owner.stops(), owner.word()), (vec!["Yes".into(), "> No".into()], "CLICK TO ANSWER".into()));
    owner.click();
    assert_eq!((owner.stops(), owner.word()), (vec![], "NOT SENT YET".into()));
    owner.turn(FAR);
    owner.click();
    assert_eq!(owner.sent(), [("a", 3, "no")]);
}

#[test]
fn changed_message_lets_go_of_the_choice_and_keeps_the_draft() {
    let mut owner = Owner::before("");
    owner.say(Phase::Idle, Some("At noon"), None);
    owner.turn(FAR);
    assert_eq!(owner.stops()[2], "> At noon");
    owner.act(Event::PttDown, CLICK_NS);
    owner.tell("exchange", &question("a", r#""revision":2,"#));
    owner.act(Event::PttUp, CLICK_NS);
    assert!(owner.sent().is_empty(), "the click was for the message before");
    assert_eq!((owner.stops(), owner.word()), (vec!["Yes".into(), "No".into(), "At noon".into()], CHANGED.into()));
    assert!(owner.tells("the message changed"));
    owner.turn(FAR);
    owner.click();
    assert_eq!(owner.sent(), [("a", 2, "At noon")]);
}

#[test]
fn new_messages_move_no_choice_and_lose_no_draft() {
    let mut owner = Owner::before("");
    owner.say(Phase::Idle, Some("At noon"), None);
    owner.act(Event::Wheel(1), CLICK_NS);
    let before = (owner.stops(), owner.ui.transom.room.at);
    assert_eq!(before.0, ["Yes", "> No", "At noon"]);
    owner.tell("exchange", &question("b", ""));
    owner.tell("gone", r#"{"id":"b"}"#);
    assert_eq!((owner.stops(), owner.ui.transom.room.at), before);
}

#[test]
fn end_takes_two_clicks() {
    let mut owner = Owner::before(r#""ongoing":true,"read":true,"#);
    owner.turn(3);
    assert_eq!((owner.stops()[2].as_str(), owner.word().as_str()), ("> End it", CLICK_TO_END));
    owner.click();
    assert_eq!((owner.stops()[2].as_str(), owner.word().as_str()), ("> Click again to end it", CLICK_AGAIN_TO_END));
    owner.act(Event::Wheel(1), CLICK_NS);
    owner.turn(1);
    owner.click();
    assert!(owner.asked.is_empty(), "the wheel took the first click back");
    owner.click();
    assert_eq!(owner.asked, [Command::End("a".into())]);
}

#[test]
fn draft_is_chosen_as_it_comes() {
    let mut owner = Owner::before("");
    owner.act(Event::PttDown, CLICK_NS);
    owner.act(Event::PttUp, HOLD_TO_TALK_NS);
    assert!(owner.bids.contains(&Bid::Send), "a hold is said, and answers nothing");
    owner.say(Phase::Idle, Some("At noon"), None);
    assert_eq!(
        (owner.stops(), owner.word()),
        (vec!["Yes".into(), "No".into(), "> At noon".into()], CLICK_TO_SEND.into())
    );
    owner.click();
    assert_eq!(owner.sent(), [("a", 1, "At noon")]);
}

#[test]
fn draft_that_comes_late_takes_no_click() {
    let mut owner = Owner::before("");
    owner.act(Event::PttDown, CLICK_NS);
    owner.say(Phase::Idle, Some("At noon"), None);
    owner.act(Event::PttUp, CLICK_NS);
    assert!(owner.sent().is_empty(), "the button went down before it showed");
    let mut owner = Owner::before("");
    owner.turn(1);
    owner.say(Phase::Idle, Some("At noon"), None);
    owner.click();
    assert_eq!(owner.sent(), [("a", 1, "yes")], "the choice stood on is the owner's");
}

#[test]
fn swipe_lets_go_of_the_draft() {
    let mut owner = Owner::before("");
    assert!(!owner.ui.drop_answer(), "without one it goes back");
    owner.say(Phase::Idle, Some("At noon"), None);
    assert!(owner.ui.drop_answer() && owner.stops().len() == 2);
    owner.say(Phase::Failed(Cause::NoNetwork), None, Some("a"));
    assert_eq!((owner.stops()[2].as_str(), owner.word().as_str()), ("> Try again", "NO NETWORK"));
    owner.click();
    assert!(owner.bids.contains(&Bid::Job(Chore::Retry)));
    assert!(owner.ui.drop_answer());
    owner.serve();
    assert!(owner.bids.contains(&Bid::Job(Chore::LetGo)));
}

#[test]
fn recording_for_another_exchange_is_not_talked_over() {
    let mut owner = Owner::before("");
    owner.say(Phase::Failed(Cause::NoNetwork), None, Some("b"));
    owner.say(Phase::Idle, None, Some("b"));
    assert_eq!((owner.stops()[2].as_str(), owner.word().as_str()), (FORGET, RECORDING_WAITS));
    owner.act(Event::PttDown, CLICK_NS);
    owner.act(Event::PttUp, HOLD_TO_TALK_NS);
    assert!(!owner.bids.contains(&Bid::Listen));
    owner.turn(FAR);
    owner.click();
    assert!(owner.bids.contains(&Bid::Job(Chore::LetGo)) && owner.sent().is_empty());
    owner.act(Event::PttDown, CLICK_NS);
    assert!(owner.bids.contains(&Bid::Listen), "then a new one may be said");
}

#[test]
fn answer_not_taken_reads_until_it_is_let_go_of() {
    let mut owner = Owner::paired(Some(LOST), &[]);
    let line = owner.ui.transom_item(0).expect("a line of its own");
    assert_eq!((line.name.as_ref(), line.word.as_str()), ("1 LOST ANSWER", "ITS MESSAGE IS GONE"));
    owner.click();
    assert!(owner.tells("The blue one") && owner.tells("your answer was not taken"));
    owner.turn(1);
    assert_eq!((owner.stops(), owner.word()), (vec!["> Let go of it".into()], CLICK_TO_LET_GO.into()));
    owner.click();
    assert_eq!(owner.asked, [Command::LetGo("old".into())]);
    owner.ui.go_back_to_inbox();
    assert_eq!(owner.ui.transom_item(0).map(|item| item.name), Some("SETTINGS".into()));
}

#[test]
fn line_chosen_stays_the_exchange_it_was() {
    let mut owner = Owner::paired(None, &[question("a", ""), question("b", "").replace("14:00:00", "13:00:00")]);
    owner.turn(1);
    owner.tell("exchange", &question("c", "").replace("14:00:00", "15:00:00"));
    let transom = &owner.ui.transom;
    assert_eq!((transom.rows.len(), transom.rows[transom.grid.selection].id.as_str()), (3, "b"));
}

#[test]
fn unpairing_takes_two_clicks() {
    let mut owner = Owner::paired(None, &[]);
    owner.click();
    owner.turn(3);
    owner.click();
    assert!(
        owner.asked.is_empty() && owner.ui.transom_item(3).is_some_and(|item| item.word == "CLICK AGAIN TO UNPAIR")
    );
    owner.click();
    assert_eq!(owner.asked, [Command::Unpair]);
    assert!(owner.ui.is_pairing_shown(), "the window that pairs takes the place of what was the sign-in's");
}

#[test]
fn session_that_ended_tells_what_it_took() {
    let mut owner = Owner::before("");
    owner.turn(1);
    owner.click();
    let over = "WWW-Authenticate: Bearer realm=\"transom\", error=\"invalid_token\"\r\n";
    owner.state.take_feed_answer(owner.generation, &response("401 Unauthorized", over, "{}"));
    owner.serve();
    assert!(owner.ui.is_pairing_shown());
    let item = owner.told();
    assert_eq!((item.name.as_ref(), item.word.as_str()), ("SESSION ENDED", "1 ANSWER LOST"));
}

#[test]
fn window_pairs_and_tells_with_whom() {
    let mut owner = Owner::new(None, None);
    owner.ui.open_transom();
    owner.click();
    let _ = owner.ui.take_scan(b"https://transom.example.com/login/app?code=c0de", 0);
    owner.serve();
    assert!(owner.asked.is_empty(), "a phone's code is not for the R1");
    let _ = owner.ui.take_scan(CODE, 0);
    owner.serve();
    assert!(matches!(&owner.asked[..], [Command::Pair(_)]));
    owner.state = State::default();
    owner.state.take_files(Some([Some(SESSION.into()), None, None, None]));
    owner.serve();
    let told = [1, 2].map(|line| owner.ui.paired_item(line).map(|item| item.word));
    assert_eq!(told, [Some("transom.example.com".into()), Some("@sam".into())]);
}
