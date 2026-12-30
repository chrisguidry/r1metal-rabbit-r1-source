use super::*;
use crate::base::pixel::PixelFormat;
use crate::domain::asked::Reply;
use crate::domain::cause::Cause;
use crate::domain::transom::drafts::{Draft as Said, Kept, Report as SaidReport};
use crate::domain::transom::feed::Feed;
use crate::domain::transom::message::Message;
use crate::domain::transom::robot::Opening;
use crate::domain::transom::screens::{Report, Sent};
use crate::domain::transom::service::Response;
use crate::domain::transom::state::{FeedStep, Now, State, Step};
use crate::input::Event;
use crate::openai::fault::Fault;
use crate::ui::item::Item;
use crate::ui::screen::transom::words::home_word;
use crate::ui::textroom::talk::{TalkForm, TalkStyle};
use alloc::vec;

const SESSION: &str = r#"{"server":"https://transom.example.com","token":"transom_t0ken","device":"r1-1","name":"sam","registered":true}"#;
const LOST: &str = r#"{"session":"https://transom.example.com r1-1","unused":[{"loss":"refused","id":"old","kind":"text","text":"The blue one","revision":0}],"items":[]}"#;
// A message that was not taken, and one on its way.
const POSTED: &str = r#"{"session":"https://transom.example.com r1-1","unused":[],"refused":[{"id":"r1","kind":"message","to":"@kay","name":"Kay","text":"Lunch?","question":true}],"items":[{"id":"s1","kind":"message","to":"@ops","text":"The oven is off","question":false}]}"#;
const ANSWERED: &str = r#"{"id":"m1","from":"@sam","to":"@kay","to_name":"Kay","state":"replied","question":true,"read":false,"updated":"2026-10-16T14:05:00Z","message":{"summary":"Lunch?"},"reply":{"by":"@kay","by_name":"Kay","at":"2026-10-16T14:05:00Z","text":"At **one**, or:\n\n- two\n- three"}}"#;
const CODE: &[u8] = b"transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=c0de&verifier=ver1-f_ier";
// More detents than any page here has.
const FAR: usize = 40;
const CLICK_NS: u64 = 50_000_000;
// Long enough to have read what just showed.
const READ_NS: u64 = 2_000_000_000;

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
        state.take_files(Some([session.map(String::from), outbox.map(String::from), None, None, None]));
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
        let contacts = response("200 OK", "", CONTACTS);
        let opening = vec![response("201 Created", "", "{}"), list(exchanges), list(&[]), list(&[]), contacts];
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
        // As far as it goes stands for the last stop before the new message's.
        if detents == FAR && self.ui.transom.open.chosen == Some(Stop::New) {
            self.act(Event::Wheel(1), CLICK_NS);
        }
    }

    fn click(&mut self) {
        self.act(Event::PttDown, CLICK_NS);
        self.act(Event::PttUp, CLICK_NS);
    }

    fn click_once_read(&mut self) {
        self.now_ns += READ_NS;
        self.click();
    }

    fn hold(&mut self) {
        self.act(Event::PttDown, CLICK_NS);
        self.act(Event::PttUp, HOLD_TO_TALK_NS);
    }

    // Holds the button and says the words, which come back written down.
    fn dictate(&mut self, words: &str) {
        self.hold();
        self.say(Phase::Idle, Some(words), None);
    }

    // Raises the keys and types the words.
    fn type_words(&mut self, words: &str) {
        self.touch_robot();
        self.ui.transom.keys.set_text(words);
    }

    fn touch_robot(&mut self) {
        self.ui.toggle_exchange_keys(self.now_ns);
        self.serve();
    }

    fn swipe(&mut self) {
        if !self.ui.drop_answer() {
            self.ui.go_back(self.now_ns);
        }
        self.serve();
    }

    // An alarm that rings over the page and is let go of, as its window does.
    fn ring(&mut self) {
        self.ui.leave_screen();
        self.ui.screen = Some(Screen::Ring);
        self.serve();
        self.ui.screen = Some(Screen::Transom(TransomPage::Exchange));
        self.serve();
    }

    fn sleep(&mut self) {
        self.ui.fall_asleep(self.now_ns);
        self.serve();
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

    // The page's stops as they read, those chosen marked, but for the new message's under every exchange.
    fn stops(&self) -> Vec<String> {
        let open = &self.ui.transom.open;
        let blocks = self.ui.transom.blocks.iter().filter(|block| block.span.stop != Stop::New);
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
    owner.dictate("At noon");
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
    owner.dictate("At noon");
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
    owner.click();
    assert!(owner.asked.is_empty(), "the wheel took the first click back, and two at once are one");
    owner.click_once_read();
    assert_eq!(owner.asked, [Command::End("a".into())]);
}

#[test]
fn draft_is_to_the_message_it_was_said_to() {
    for (revision, stop, word) in [(1, "> At noon", CLICK_TO_SEND), (2, "At noon", CHANGED)] {
        let mut owner = Owner::before("");
        owner.hold();
        owner.swipe();
        owner.tell("exchange", &question("a", &format!(r#""revision":{revision},"#)));
        owner.click();
        assert_eq!(owner.ui.transom.open.id, "a");
        owner.click();
        owner.say(Phase::Idle, Some("At noon"), None);
        assert_eq!((owner.stops()[2].as_str(), owner.word().as_str()), (stop, word));
        assert_eq!(owner.tells("the message changed"), revision == 2);
    }
}

#[test]
fn draft_is_chosen_as_it_comes() {
    let mut owner = Owner::before("");
    owner.dictate("At noon");
    assert!(owner.bids.contains(&Bid::Send) && owner.sent().is_empty(), "a hold is said, and answers nothing");
    assert_eq!(
        (owner.stops(), owner.word()),
        (vec!["Yes".into(), "No".into(), "> At noon".into()], CLICK_TO_SEND.into())
    );
    owner.click();
    assert!(owner.sent().is_empty(), "nobody has read it yet");
    owner.click_once_read();
    assert_eq!(owner.sent(), [("a", 1, "At noon")]);
}

#[test]
fn draft_that_comes_late_takes_no_click() {
    let mut owner = Owner::before("");
    owner.hold();
    owner.act(Event::PttDown, CLICK_NS);
    owner.say(Phase::Idle, Some("At noon"), None);
    owner.act(Event::PttUp, CLICK_NS);
    assert!(owner.sent().is_empty(), "the button went down before it showed");
    let mut owner = Owner::before("");
    owner.hold();
    owner.turn(1);
    owner.say(Phase::Idle, Some("At noon"), None);
    owner.click();
    assert_eq!(owner.sent(), [("a", 1, "yes")], "the choice stood on is the owner's");
}

#[test]
fn swipe_lets_go_of_the_draft() {
    let mut owner = Owner::before("");
    assert!(!owner.ui.drop_answer(), "without one it goes back");
    owner.dictate("At noon");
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
fn recording_is_tried_again_only_once_it_failed() {
    let mut owner = Owner::before("");
    owner.hold();
    owner.say(Phase::Writing, None, Some("a"));
    assert_eq!(owner.stops(), ["Yes", "No"]);
    owner.swipe();
    owner.ui.open_exchange("a".into());
    owner.serve();
    assert_eq!(owner.stops(), ["Yes", "No"], "it is still written down");
    owner.say(Phase::Failed(Cause::NoNetwork), None, Some("a"));
    assert_eq!(owner.stops(), ["Yes", "No", "> Try again"]);
    owner.click();
    owner.click();
    owner.say(Phase::Writing, None, Some("a"));
    owner.click();
    let retries = owner.bids.iter().filter(|bid| **bid == Bid::Job(Chore::Retry));
    assert_eq!(retries.count(), 1, "each is paid for");
    owner.dictate("At noon");
    owner.click();
    assert!(owner.sent().is_empty(), "the click was for the writing");
    assert_eq!(owner.stops(), ["Yes", "No", "> At noon"]);
}

#[test]
fn new_words_under_a_chosen_draft_are_not_sent() {
    let mut owner = Owner::before("");
    owner.dictate("At noon");
    owner.hold();
    owner.turn(FAR);
    assert_eq!(owner.stops(), ["Yes", "No", "> At noon"]);
    owner.say(Phase::Idle, Some("At one"), None);
    assert_eq!(owner.stops(), ["Yes", "No", "At one"]);
    owner.click_once_read();
    assert!(owner.sent().is_empty());
}

#[test]
fn alarm_lets_go_of_the_choice() {
    let mut owner = Owner::before("");
    owner.turn(1);
    owner.ring();
    assert_eq!(owner.stops(), ["Yes", "No"]);
    owner.click();
    assert!(owner.sent().is_empty());
}

#[test]
fn typed_words_are_kept_whatever_ends_the_typing() {
    let ends: [fn(&mut Owner); 4] = [Owner::swipe, Owner::touch_robot, Owner::ring, Owner::sleep];
    for (at, end) in ends.into_iter().enumerate() {
        let mut owner = Owner::before("");
        owner.dictate("At noon");
        owner.type_words("or at one");
        end(&mut owner);
        let drafts: Vec<&str> = owner.ui.transom.drafts.iter().map(|draft| draft.words.as_str()).collect();
        assert_eq!((drafts, owner.ui.transom.is_typing), (vec!["At noon\nor at one"], false), "{at}");
        assert!(owner.sent().is_empty());
    }
}

#[test]
fn words_typed_over_a_change_go_out_the_next_time() {
    let mut owner = Owner::before("");
    owner.type_words("At noon");
    owner.tell("exchange", &question("a", r#""revision":2,"#));
    owner.ui.send_typed_answer(owner.now_ns);
    owner.serve();
    assert_eq!((owner.sent(), owner.stops()), (vec![], vec!["Yes".into(), "No".into(), "At noon".into()]));
    owner.type_words("At one");
    owner.ui.send_typed_answer(owner.now_ns);
    owner.serve();
    assert_eq!(owner.sent(), [("a", 2, "At one")]);
}

#[test]
fn hold_with_the_keys_up_sends_nothing() {
    let mut owner = Owner::before("");
    owner.type_words("At no");
    owner.hold();
    assert!(owner.sent().is_empty() && owner.ui.transom.is_typing);
    owner.click();
    assert_eq!(owner.sent(), [("a", 1, "At no")], "a click is the done key");
}

#[test]
fn draft_too_late_to_send_is_let_go_of() {
    let mut owner = Owner::before("");
    owner.dictate("At noon");
    let over = question("a", r#""revision":2,"#).replace("\"open\"", "\"expired\"").replace("true", "false");
    owner.tell("exchange", &over);
    assert!(owner.tells("At noon") && owner.tells(LATE_NOTE));
    assert!(owner.ui.drop_answer() && !owner.tells("At noon"));
    assert!(!owner.ui.drop_answer(), "then it goes back");
}

#[test]
fn choice_taller_than_the_room_is_read_on() {
    let label = r#""label":"Yes""#;
    let tall = question("a", "").replace(label, &format!(r#"{label},"description":"{}""#, "word ".repeat(400)));
    let mut owner = Owner::paired(None, &[tall]);
    owner.click();
    owner.turn(4);
    let before = (owner.stops(), owner.ui.transom.room.at);
    owner.tell("exchange", &question("b", ""));
    assert_eq!((owner.stops(), owner.ui.transom.room.at), before);
}

#[test]
fn page_takes_any_text() {
    let choices: Vec<String> = (0..20).map(|at| format!(r#"{{"id":"c{at}","label":"\u200b"}}"#)).collect();
    let two = r#"{"id":"yes","label":"Yes"},{"id":"no","label":"No"}"#;
    for body in ["\\u202e\\u200b", "\\n\\n\\n", &"x".repeat(60_000), &"\u{1F355}".repeat(5_000), "| a | b |\\n|--|"] {
        let odd = question("a", "").replace(two, &choices.join(","));
        let odd = odd.replace(r#""summary":"Deploy?""#, &format!(r#""summary":"\u200b","body":"{body}""#));
        let mut owner = Owner::paired(None, &[odd]);
        owner.click();
        owner.turn(FAR);
        owner.ui.ready_exchange();
        owner.act(Event::Wheel(1), CLICK_NS);
        owner.ui.ready_exchange();
        assert_eq!(owner.stops().len(), 20);
    }
}

#[test]
fn unpairing_ends_what_is_being_said() {
    let mut owner = Owner::before("");
    owner.act(Event::PttDown, CLICK_NS);
    owner.state.take_commands(vec![Command::Unpair]);
    owner.serve();
    owner.serve();
    assert!(owner.ui.is_pairing_shown() && !owner.ui.transom.voice.is_talking);
    owner.act(Event::PttUp, HOLD_TO_TALK_NS);
    assert!(owner.bids.contains(&Bid::Drop) && !owner.bids.contains(&Bid::Send) && owner.sent().is_empty());
}

#[test]
fn recording_for_another_exchange_is_not_talked_over() {
    let mut owner = Owner::before("");
    owner.say(Phase::Failed(Cause::NoNetwork), None, Some("b"));
    owner.say(Phase::Idle, None, Some("b"));
    assert_eq!((owner.stops()[2].as_str(), owner.word().as_str()), (FORGET, RECORDING_WAITS));
    owner.hold();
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
    let line = owner.ui.transom_item(1).expect("a line of its own");
    assert_eq!((line.name.as_ref(), line.word.as_str()), ("1 LOST ANSWER", "ITS MESSAGE IS GONE"));
    owner.turn(1);
    owner.click();
    assert!(owner.tells("The blue one") && owner.tells("your answer was not taken"));
    owner.turn(1);
    assert_eq!((owner.stops(), owner.word()), (vec!["> Let go of it".into()], CLICK_TO_LET_GO.into()));
    owner.click();
    assert_eq!(owner.asked, [Command::LetGo("old".into())]);
    owner.ui.go_back_to_inbox();
    assert_eq!(owner.ui.transom_item(1).map(|item| item.name), Some("SETTINGS".into()));
}

#[test]
fn message_of_a_sender_not_allowed_yet_is_held() {
    let held = question("a", "").replace(r#""replyable":true,"waiting":true"#, r#""replyable":false,"waiting":false"#);
    let standing = |state: &str| held.replace(r#""state":"open""#, &format!(r#""state":"{state}""#));
    for (state, mark, line) in [
        ("pending", "NOT ALLOWED YET", "held until you allow @deployer"),
        ("declined", "DECLINED", "you did not allow @deployer"),
    ] {
        let mut owner = Owner::paired(None, &[standing(state)]);
        let item = owner.ui.transom_item(1).expect("a line of its own");
        assert!(item.name == "Deploy?" && item.word.starts_with(&format!("{mark} \u{B7} @deployer")));
        assert_eq!(home_word(&owner.ui.transom.status), "NONE WAITING", "its sender is what is asked about");
        owner.click();
        assert_eq!((owner.stops(), owner.word().as_str()), (vec![], mark));
        assert!(owner.tells(line), "{state}");
    }
    let mut owner = Owner::paired(None, &[standing("pending")]);
    owner.click();
    owner.tell("exchange", &question("a", ""));
    assert_eq!((owner.stops().len(), owner.word().as_str()), (2, "HOLD TO TALK"), "allowed, it takes an answer");
}

#[test]
fn line_chosen_stays_the_exchange_it_was() {
    let mut owner = Owner::paired(None, &[question("a", ""), question("b", "").replace("14:00:00", "13:00:00")]);
    owner.turn(1);
    owner.tell("exchange", &question("c", "").replace("14:00:00", "15:00:00"));
    let transom = &owner.ui.transom;
    assert_eq!((transom.rows.len(), transom.rows[transom.grid.selection - 1].id.as_str()), (3, "b"));
}

#[test]
fn line_of_lost_answers_stays_chosen() {
    let mut owner = Owner::paired(Some(LOST), &[question("b", "")]);
    owner.turn(1);
    owner.tell("exchange", &question("c", ""));
    let chosen = owner.ui.transom_item(owner.ui.transom.grid.selection);
    assert_eq!(chosen.map(|item| item.name), Some("1 LOST ANSWER".into()));
}

#[test]
fn unpairing_takes_two_clicks() {
    let mut owner = Owner::paired(None, &[]);
    owner.turn(1);
    owner.click();
    owner.turn(3);
    owner.click();
    assert!(
        owner.asked.is_empty() && owner.ui.transom_item(3).is_some_and(|item| item.word == "CLICK AGAIN TO UNPAIR")
    );
    owner.click();
    assert!(owner.asked.is_empty(), "two clicks at once are one");
    owner.click_once_read();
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
    owner.state.take_files(Some([Some(SESSION.into()), None, None, None, None]));
    owner.serve();
    let told = [1, 2].map(|line| owner.ui.paired_item(line).map(|item| item.word));
    assert_eq!(told, [Some("transom.example.com".into()), Some("@sam".into())]);
}

#[test]
fn window_asks_again_where_a_pairing_is_not_finished() {
    let half = SESSION.replace(r#","name":"sam","registered":true"#, "");
    let mut owner = Owner::new(Some(&half), None);
    owner.ui.open_transom();
    owner.serve();
    let Step::Ask(errand) = owner.state.next_step(now()) else { panic!("the server is not asked for a name") };
    owner.state.take_answers(errand, Err(Fault::Offline("no network".into())), now());
    owner.serve();
    assert_eq!(owner.ui.key_item(0).map(|item| item.name), Some("SCAN QR CODE".into()));
    owner.click();
    let _ = owner.ui.take_scan(CODE, 0);
    owner.serve();
    assert!(matches!(&owner.asked[..], [Command::Pair(_)]));
}

#[test]
fn faces_are_drawn_for_an_inbox_that_shows() {
    let mut owner = Owner::new(Some(SESSION), None);
    owner.follow(&[question("a", "")]);
    owner.serve();
    assert!(!owner.ui.transom.rows.is_empty() && owner.ui.transom.faces.is_empty());
    owner.ui.open_transom();
    assert_eq!(owner.ui.transom.faces.len(), 4, "the row's, and those of the lines over and under it");
}

const CONTACTS: &str = r#"{"contacts":[{"name":"kay","kind":"individual","display_name":"Kay"},{"name":"ops","kind":"group","display_name":null}]}"#;

// An owner before the page of a new message to Kay, chosen from the contacts.
fn writing() -> Owner {
    let mut owner = Owner::paired(None, &[question("a", "")]);
    owner.act(Event::Wheel(1), CLICK_NS);
    owner.click();
    assert_eq!(owner.ui.transom_item(1).map(|item| item.word), Some("GROUP".into()));
    owner.click();
    assert_eq!(owner.ui.transom.open.id, "@kay");
    owner
}

impl Owner {
    // The messages sent, each with whether it asks.
    fn posted(&self) -> Vec<(&str, &str, bool)> {
        let posted = self.asked.iter().filter_map(|command| match command {
            Command::Send { message, .. } => {
                Some((message.to.handle.as_str(), message.text.as_str(), message.is_question))
            }
            _ => None,
        });
        posted.collect()
    }

    // The message is written to the disk and sent, and the server answers so.
    fn post(&mut self, status: &str, body: &str) {
        self.post_with(status, "", body);
    }

    fn post_with(&mut self, status: &str, headers: &str, body: &str) {
        loop {
            match self.state.next_step(now()) {
                Step::Draw => self.state.take_drawn(Some([7; 16])),
                Step::Save(_) => self.state.note_saved(&[], now()),
                Step::Ask(errand) => {
                    let is_message = errand.requests[0].target.path == "/@kay";
                    let answer =
                        if is_message { response(status, headers, body) } else { response("200 OK", "", "{}") };
                    self.state.take_answers(errand, Ok(vec![answer]), now());
                    if is_message {
                        break;
                    }
                }
                _ => panic!("no message is sent"),
            }
            self.serve();
        }
        // The first shows what became of it, the second the exchange that opened for it.
        self.serve();
        self.serve();
    }

    fn say_to(&mut self, id: &str, words: &str) {
        self.hold();
        let draft = Some(Said { exchange: id.into(), words: words.into() });
        let _ = self.ui.take_transom_draft(SaidReport { phase: Phase::Idle, draft, kept: None }, self.now_ns);
        self.serve();
    }
}

#[test]
fn message_shows_whole_before_a_click_sends_it() {
    let mut owner = writing();
    assert_eq!((owner.stops(), owner.word()), (vec!["It asks for an answer".into()], "HOLD TO TALK".into()));
    owner.say_to("@kay", "Lunch at won?");
    assert!(owner.tells("Lunch at won?") && owner.stops()[0] == "> Ask Kay" && owner.word() == CLICK_TO_SEND);
    owner.click();
    assert!(owner.posted().is_empty(), "nobody has read it yet");
    owner.say_to("@kay", "Lunch at one?");
    assert!(owner.tells("Lunch at one?") && !owner.tells("at won"), "said again, it takes the place of the first");
    owner.click_once_read();
    assert_eq!(owner.posted(), [("@kay", "Lunch at one?", true)]);
    assert_eq!((owner.stops(), owner.word()), (vec![], "NOT SENT YET".into()));
    owner.click();
    owner.click();
    assert_eq!(owner.posted().len(), 1);
}

#[test]
fn message_told_and_changed_by_the_keys() {
    let mut owner = writing();
    owner.say_to("@kay", "The oven is of");
    owner.turn(1);
    owner.click();
    assert_eq!(owner.stops()[..2], ["Tell Kay", "> It only tells"]);
    owner.turn(1);
    owner.click();
    assert_eq!((owner.ui.transom.is_typing, owner.ui.transom.keys.text()), (true, "The oven is of"));
    owner.ui.transom.keys.set_text("The oven is off");
    owner.ui.send_typed_answer(owner.now_ns);
    owner.serve();
    assert!(owner.posted().is_empty() && owner.tells("The oven is off"), "what was typed is read first");
    owner.click_once_read();
    assert_eq!(owner.posted(), [("@kay", "The oven is off", false)]);
}

#[test]
fn lines_of_a_message_outlast_the_keys() {
    let mut owner = writing();
    owner.say_to("@kay", "Two things:\n\nthe ice and the cake");
    for (typed, told) in [(None, "Two things:\n\nthe ice and the cake"), (Some("One thing"), "One thing")] {
        owner.ui.toggle_exchange_keys(owner.now_ns);
        assert_eq!(owner.ui.transom.keys.text(), "Two things: the ice and the cake", "the keys know no line's end");
        typed.iter().for_each(|typed| owner.ui.transom.keys.set_text(typed));
        owner.ui.toggle_exchange_keys(owner.now_ns);
        assert_eq!(owner.ui.composed_words(), Some(told));
    }
}

#[test]
fn long_message_is_read_before_it_can_be_sent() {
    let mut owner = writing();
    owner.say_to("@kay", &"word ".repeat(400));
    assert_eq!((owner.ui.transom.open.chosen, owner.ui.transom.room.at), (None, 0));
    owner.click_once_read();
    assert!(owner.posted().is_empty());
}

#[test]
fn message_taken_opens_its_exchange() {
    let mut owner = writing();
    owner.say_to("@kay", "Lunch?");
    owner.click_once_read();
    let made = r#"{"id":"m1","from":"@sam","to":"@kay","to_name":"Kay","state":"pending","question":true,"updated":"2026-10-16T14:05:00Z","message":{"summary":"Lunch?"}}"#;
    owner.post("201 Created", made);
    assert_eq!(owner.ui.transom.open.id, "m1");
    assert!(owner.tells("held until @kay"), "a message held for consent says so");
    assert!(owner.ui.transom.messages.is_empty());
}

#[test]
fn message_refused_stands_to_be_changed_or_let_go_of() {
    let mut owner = writing();
    owner.say_to("@kay", "Lunch?");
    owner.click_once_read();
    owner.post("400 Bad Request", r#"{"error":"no"}"#);
    assert!(owner.tells("Lunch?") && owner.tells("the server did not take it"));
    assert_eq!((owner.stops().len(), owner.word().as_str()), (4, "NOT TAKEN"));
    owner.ui.go_back_to_inbox();
    owner.serve();
    let line = owner.ui.transom_item(1).expect("a line of its own");
    assert_eq!((line.name.as_ref(), line.word.as_str()), ("Lunch?", "NOT TAKEN \u{B7} to @kay"));
    owner.click();
    let key = owner.ui.transom.open.id.clone();
    owner.say_to(&key, "Supper?");
    owner.click_once_read();
    assert_eq!(owner.posted().last(), Some(&("@kay", "Supper?", true)));
    owner.post("400 Bad Request", r#"{"error":"no"}"#);
    owner.turn(FAR);
    assert_eq!(owner.stops().last().map(String::as_str), Some("> Let go of it"));
    owner.click();
    owner.serve();
    assert!(owner.state.take_report().status.posted.is_empty() && !owner.tells("Supper?"));
}

#[test]
fn new_message_to_whom_an_exchange_is_with() {
    let mut owner = Owner::before("");
    (0..FAR).for_each(|_| owner.act(Event::Wheel(-1), CLICK_NS));
    assert_eq!(owner.word(), CLICK_TO_WRITE);
    owner.click();
    assert_eq!(owner.ui.transom.open.id, "@deployer");
    let asked = question("a", "").replace("@deployer", "@transom");
    let mut owner = Owner::paired(None, &[asked]);
    owner.click();
    assert!(owner.ui.transom.blocks.iter().all(|block| block.span.stop != Stop::New), "nobody reads what goes there");
}

#[test]
fn drafts_of_the_robots_wait_for_a_click() {
    let mut owner = Owner::paired(None, &[question("a", "")]);
    let to = Party { handle: "@kay".into(), name: Some("Kay".into()), picture: None };
    let message = Message { to, text: "Lunch at one?".into(), is_question: false };
    let _ = owner.ui.open_transom_draft(Opening::Message(message), owner.now_ns);
    owner.serve();
    assert!(owner.tells("Lunch at one?") && owner.stops()[0] == "> Tell Kay");
    owner.click();
    assert!(owner.asked.iter().all(|command| !matches!(command, Command::Send { .. })), "nobody has read it yet");
    for (revision, answer, stops, sent) in [
        (1, Answer::Text("At noon".into()), ["Yes", "No", "> At noon"].as_slice(), Some("At noon")),
        (1, Answer::Choice("no".into()), &["Yes", "> No", "At noon"], Some("no")),
        (9, Answer::Text("At one".into()), &["Yes", "No", "At one"], None),
    ] {
        owner.ui.go_back_to_inbox();
        owner.serve();
        let _ = owner.ui.open_transom_draft(Opening::Answer { id: "a".into(), revision, answer }, owner.now_ns);
        owner.serve();
        assert_eq!(owner.stops(), stops);
        owner.click();
        assert!(owner.sent().is_empty());
        if sent == Some("no") {
            continue;
        }
        assert_eq!(owner.word() == CLICK_TO_SEND, sent.is_some());
    }
    assert!(owner.tells("the message changed"), "it was drafted to another");
}

fn drafted(handle: &str, text: &str) -> Opening {
    let to = Party { handle: handle.into(), ..Party::default() };
    Opening::Message(Message { to, text: text.into(), is_question: true })
}

fn answered(answer: Answer) -> Opening {
    Opening::Answer { id: "a".into(), revision: 1, answer }
}

impl Owner {
    // Opens what the robot drafted.
    fn draft(&mut self, opening: Opening) {
        let _ = self.ui.open_transom_draft(opening, self.now_ns);
        self.serve();
    }
}

#[test]
fn long_answer_of_the_robots_is_read_before_it_can_be_sent() {
    let summary = r#""summary":"Deploy?""#;
    let long = question("a", "").replace(summary, &format!(r#"{summary},"body":"{}""#, "word ".repeat(600)));
    for (exchange, answer) in
        [(question("a", ""), Answer::Text("word ".repeat(400))), (long, Answer::Choice("yes".into()))]
    {
        let mut owner = Owner::paired(None, &[exchange]);
        owner.draft(answered(answer));
        assert_eq!((owner.ui.transom.open.chosen, owner.ui.transom.room.at), (None, 0));
        owner.click_once_read();
        assert!(owner.sent().is_empty());
        owner.turn(2 * FAR);
        owner.turn(FAR);
        owner.click_once_read();
        assert_eq!(owner.sent().len(), 1, "read to its end, a click sends it");
    }
}

#[test]
fn draft_taller_than_the_room_takes_no_click_before_its_end_shows() {
    let mut owner = Owner::before("");
    owner.dictate(&"word ".repeat(400));
    assert_eq!(owner.ui.transom.open.chosen, Some(Stop::Draft));
    owner.click_once_read();
    assert_eq!((owner.sent().len(), owner.word().as_str()), (0, "TURN TO READ ON"));
    owner.turn(FAR);
    owner.click_once_read();
    assert_eq!(owner.sent().len(), 1);
}

#[test]
fn message_of_a_body_alone_goes_by_its_first_line() {
    let body = r##""body":"\n## The oven is *off*\n\nI looked twice.""##;
    let mut owner = Owner::paired(None, &[question("a", "").replace(r#""summary":"Deploy?""#, body)]);
    assert_eq!(owner.ui.transom_item(1).expect("its line").name, "The oven is off");
    owner.click();
    let told = owner.ui.transom.lines.iter().filter(|line| format!("{line:?}").contains("The oven")).count();
    assert!(told == 1 && owner.tells("I looked twice.") && !owner.tells("without words"), "{told}");
}

#[test]
fn drafts_of_the_robots_leave_the_owners_words() {
    let told = |owner: &Owner, opening| {
        owner.ui.keep_owners_words(Reply { told: "drafted".into(), found: Some(opening) }).told != "drafted"
    };
    let mut owner = writing();
    assert!(!told(&owner, drafted("@kay", "Supper?")), "nothing stands there yet");
    owner.draft(drafted("@kay", "Dinner?"));
    assert!(!told(&owner, drafted("@kay", "Supper?")), "a draft of the robot's gives way to another");
    owner.say_to("@kay", "Lunch at one?");
    assert!(told(&owner, drafted("@kay", "Supper?")) && !told(&owner, drafted("@ops", "Supper?")));
    owner.draft(drafted("@kay", "Supper?"));
    assert!(owner.tells("Lunch at one?") && !owner.tells("Supper?"));
    let mut owner = Owner::before("");
    owner.type_words("At noon");
    for answer in [Answer::Text("At one".into()), Answer::Choice("no".into())] {
        assert!(told(&owner, answered(answer.clone())));
        owner.draft(answered(answer));
        assert_eq!(owner.stops(), ["Yes", "No", "At noon"]);
    }
}

#[test]
fn robots_words_changed_by_the_owner_are_theirs() {
    let mut owner = Owner::paired(None, &[question("a", "")]);
    owner.draft(drafted("@kay", "Lunch at one?"));
    owner.touch_robot();
    owner.ui.transom.keys.set_text("Lunch at two?");
    owner.touch_robot();
    owner.draft(drafted("@kay", "Supper?"));
    assert_eq!(owner.ui.composed_words(), Some("Lunch at two?"));
}

#[test]
fn message_to_check_is_as_bright_as_one_to_read() {
    let mut owner = writing();
    owner.say_to("@kay", "Lunch at won?");
    let (width, height, line) = (480, 564, Rect::new(0, 0, 480, 564));
    let form = owner.ui.talk_form();
    let bright = form.kit.format.pack(form.kit.roles.content);
    let said = owner.ui.transom.lines.iter().find(|line| format!("{line:?}").contains("Lunch at won?"));
    let mut said = said.expect("the words stand on the page").clone();
    said.top = 0;
    for style in [TalkStyle::Log, TalkStyle::Sides, TalkStyle::Cards, TalkStyle::Named] {
        let mut pixels = vec![0; width * height];
        let mut surface = Surface::new(&mut pixels, 480, 564, width, form.kit.format).unwrap();
        TalkForm { style, ..form }.paint(&mut surface, (core::slice::from_ref(&said), "", &[]), line, 0, 0);
        assert!(pixels.contains(&bright), "{style:?}");
    }
}

#[test]
fn renamed_recipient_is_told_by_name() {
    let mut owner = writing();
    owner.say_to("@kay", "Lunch?");
    owner.click_once_read();
    owner.post_with("308 Permanent Redirect", "Location: /@kaye\r\n", "{}");
    assert!(owner.tells("Lunch?") && owner.tells("not sent: @kay goes by the name @kaye"));
}

#[test]
fn renamed_recipient_is_written_to_by_a_click_alone() {
    let mut owner = writing();
    owner.say_to("@kay", "Lunch?");
    owner.click_once_read();
    owner.post_with("308 Permanent Redirect", "Location: /@kaye\r\n", "{}");
    assert!(owner.tells("new message to @kaye") && owner.stops()[0] == "Ask @kaye", "{:?}", owner.stops());
    owner.click_once_read();
    assert_eq!(owner.posted(), [("@kay", "Lunch?", true)], "nothing is chosen, and nothing goes out");
    owner.turn(1);
    owner.click_once_read();
    assert_eq!(owner.posted()[1..], [("@kaye", "Lunch?", true)]);
    let Some(Command::Send { refused, .. }) = owner.asked.last() else { panic!("no message is sent") };
    assert!(refused.is_some(), "it takes the place of the first, under a key of its own");
}

#[test]
fn messages_that_wait_show_before_the_server_is_reached() {
    let mut owner = Owner::new(Some(SESSION), Some(POSTED));
    owner.ui.open_transom();
    owner.serve();
    let word = |owner: &Owner, line| owner.ui.transom_item(line).map(|item| item.word).unwrap_or_default();
    assert_eq!([1, 2].map(|line| word(&owner, line)), ["NOT TAKEN \u{B7} to @kay", "NOT SENT YET \u{B7} to @ops"]);
    assert_eq!(word(&owner, 0), "ASK OR TELL SOMEONE");
    owner.ui.transom.grid.choose(0);
    owner.click();
    assert_eq!(
        [0, 1].map(|line| owner.ui.transom_item(line).map(|item| item.name)),
        [Some("@ops".into()), Some("Kay".into())]
    );
    let mut owner = Owner::new(Some(SESSION), None);
    owner.ui.open_transom();
    owner.serve();
    assert_eq!(word(&owner, 0), "SERVER NOT REACHED YET");
    assert_eq!(home_word(&owner.ui.transom.status), "NOT REACHED YET");
}

#[test]
fn answers_to_the_owner_stand_beside_what_waits() {
    let note = question("note", r#""read":false,"#).replace(r#""waiting":true"#, r#""waiting":false"#);
    let note = note.replace("T14:00", "T15:00");
    let mut owner = Owner::paired(None, &[note, ANSWERED.into(), question("a", "")]);
    let ids = |owner: &Owner| owner.ui.transom.rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&owner), ["a", "m1", "note"]);
    assert_eq!(home_word(&owner.ui.transom.status), "1 WAITS, 1 ANSWER");
    let mut greeting = String::new();
    owner.ui.write_greeting(&mut greeting);
    assert!(greeting.contains("An answer came."), "{greeting}");
    owner.ui.transom.grid.choose(2);
    owner.click();
    owner.serve();
    assert_eq!(
        (ids(&owner), home_word(&owner.ui.transom.status)),
        (vec!["a".into(), "note".into(), "m1".into()], "1 WAITING".into())
    );
}

#[test]
fn keys_that_take_no_more_say_so() {
    for (mut owner, word) in [(writing(), "TYPE A MESSAGE"), (Owner::before(""), "TYPE AN ANSWER")] {
        owner.touch_robot();
        owner.ui.transom.keys.set_text(&"x".repeat(499));
        assert_eq!(owner.word(), word);
        owner.ui.transom.keys.set_text(&"x".repeat(500));
        assert_eq!(owner.word(), "NO ROOM FOR MORE");
    }
}

#[test]
fn message_whose_answer_is_too_large_leaves_its_page() {
    let mut owner = writing();
    owner.say_to("@kay", "Lunch?");
    owner.click_once_read();
    let Some(Command::Send { message, .. }) = owner.asked.last().cloned() else { panic!("no message is sent") };
    let sent = Sent { message, exchange: None };
    let _ = owner.ui.take_transom_report(Report { sent: vec![sent], ..owner.state.take_report() }, owner.now_ns);
    assert!(owner.ui.screen == Some(Screen::Transom(TransomPage::Inbox)) && owner.ui.transom.messages.is_empty());
}

#[test]
fn messages_not_sent_stand_in_the_inbox() {
    let mut owner = Owner::paired(None, &[question("a", "")]);
    owner.draft(drafted("@kay", "Lunch at one?\nI pay."));
    owner.draft(drafted("@ops", "The oven is off."));
    owner.draft(answered(Answer::Text("At noon".into())));
    owner.ui.go_back_to_inbox();
    owner.serve();
    let lines = [1, 2, 3].map(|at| owner.ui.transom_item(at).map(|item| (item.name, item.word)));
    let line = |name: &str, word: &str| Some((name.into(), word.into()));
    assert_eq!(lines[0], line("Lunch at one?", "DRAFT \u{B7} to @kay"));
    assert_eq!(lines[1], line("The oven is off.", "DRAFT \u{B7} to @ops"));
    assert!(lines[2].as_ref().is_some_and(|line| line.1.starts_with("DRAFT \u{B7} @deployer")), "{lines:?}");
    owner.ui.transom.grid.choose(2);
    owner.click();
    assert!(owner.ui.transom.open.id == "@ops" && owner.tells("The oven is off."));
}

#[test]
fn robots_answer_stands_on_the_exchange_that_shows() {
    let mut owner = Owner::before("");
    owner.draft(answered(Answer::Text("At noon".into())));
    assert_eq!(
        (owner.stops(), owner.word()),
        (vec!["Yes".into(), "No".into(), "> At noon".into()], CLICK_TO_SEND.into())
    );
}

#[test]
fn answer_to_the_owner_shows_as_markdown_and_is_read() {
    let mut owner = Owner::paired(None, &[ANSWERED.into()]);
    let word = owner.ui.transom_item(1).expect("a line of its own").word;
    assert!(word.starts_with("ANSWERED \u{B7} NEW \u{B7} to @kay"), "{word}");
    owner.click();
    assert!(owner.tells("Kay answered") && owner.tells("three") && !owner.tells("**"));
    let word = owner.ui.transom.rows[0].is_unread;
    assert!(!word, "opened, it is read");
}

#[test]
fn unpairing_lets_go_of_what_was_written() {
    let mut owner = writing();
    owner.say_to("@kay", "Lunch?");
    owner.state.take_commands(vec![Command::Unpair]);
    owner.serve();
    owner.serve();
    assert!(owner.ui.transom.messages.is_empty() && owner.ui.transom.contacts.is_empty());
}
