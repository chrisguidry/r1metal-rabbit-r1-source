use super::*;
use crate::base::pixel::PixelFormat;
use crate::domain::cause::Cause;
use crate::domain::transom::drafts::{Draft as Said, Kept, Report as SaidReport};
use crate::domain::transom::feed::Feed;
use crate::domain::transom::service::Response;
use crate::domain::transom::state::{FeedStep, Now, State, Step};
use crate::input::Event;
use crate::openai::fault::Fault;
use crate::ui::item::Item;
use crate::ui::screen::transom::words::home_word;
use alloc::vec;

const SESSION: &str = r#"{"server":"https://transom.example.com","token":"transom_t0ken","device":"r1-1","name":"sam","registered":true}"#;
const LOST: &str = r#"{"session":"https://transom.example.com r1-1","unused":[{"loss":"refused","id":"old","kind":"text","text":"The blue one","revision":0}],"items":[]}"#;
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
fn message_of_a_sender_not_allowed_yet_is_held() {
    let held = question("a", "").replace(r#""replyable":true,"waiting":true"#, r#""replyable":false,"waiting":false"#);
    let standing = |state: &str| held.replace(r#""state":"open""#, &format!(r#""state":"{state}""#));
    for (state, mark, line) in [
        ("pending", "NOT ALLOWED YET", "held until you allow @deployer"),
        ("declined", "DECLINED", "you did not allow @deployer"),
    ] {
        let mut owner = Owner::paired(None, &[standing(state)]);
        let item = owner.ui.transom_item(0).expect("a line of its own");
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
    assert_eq!((transom.rows.len(), transom.rows[transom.grid.selection].id.as_str()), (3, "b"));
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
    assert_eq!(owner.ui.transom.faces.len(), 3, "the row's, and those of the lines under it");
}
