//! A transom server of made-up exchanges for the renders: the state the device's threads keep, fed with what a server would answer, and nothing the owner does ever sent.

use super::{SAMPLE_TIME, Ui};
use r1_funcore::domain::cause::Cause;
use r1_funcore::domain::chat::tools::Act as ChatAct;
use r1_funcore::domain::transom::drafts::{Draft, Kept, Report as DraftReport};
use r1_funcore::domain::transom::feed::Feed;
use r1_funcore::domain::transom::pictures::Outcome;
use r1_funcore::domain::transom::robot::Question;
use r1_funcore::domain::transom::service::Response;
use r1_funcore::domain::transom::state::{FeedStep, Now, State, Step};
use r1_funcore::domain::voice::Phase;
use r1_funcore::gfx::portrait::Portrait;
use r1_funcore::input::Event;
use std::ops::Range;

const SESSION: &str = r#"{"server":"https://transom.example.com","token":"transom_t0ken","device":"r1-1","name":"sam","registered":true}"#;
/// The code of the page that pairs a device, and that of the page for a phone's browser.
pub const CODE: &str = "transom-pair:1?server=https%3A%2F%2Ftransom.example.com&code=c0de&verifier=ver1-f_ier";
pub const PHONE_CODE: &str = "https://transom.example.com/login/app?code=c0de";

const DEPLOY: &str = r#""id":"deploy","from":"@deployer","from_name":"Deploy Agent","from_picture":"/@deployer/picture?v=1","to":"@sam","state":"open","question":true,"replyable":true,"waiting":true,"read":true,"updated":"2026-10-08T22:38:00Z","expires":"2026-10-08T23:30:00Z","message":{"urgency":"high","summary":"Deploy version 4.2 of the website now?","body":"The build **passed**, and two migrations wait:\n\n- `orders` gets an index\n- `carts` loses a column nobody reads\n\nThe deploy takes about four minutes.","prompt":"Shall I go on?","choices":[{"id":"yes","label":"Deploy now","description":"Readers see the new pages at once"},{"id":"later","label":"Wait until morning"},{"id":"no","label":"Do not deploy"}],"link":[{"href":"https://ci.example.com/7","title":"Build 7"}]}"#;
const DEPLOY_ANEW: &str = r#""id":"deploy","from":"@deployer","from_name":"Deploy Agent","from_picture":"/@deployer/picture?v=1","to":"@sam","state":"open","question":true,"replyable":true,"waiting":true,"read":true,"revision":2,"updated":"2026-10-08T22:40:00Z","expires":"2026-10-08T23:30:00Z","message":{"urgency":"high","summary":"Deploy version 4.3 of the website now?","body":"A fix went in since I asked: this is **4.3**.","prompt":"Shall I go on?","choices":[{"id":"yes","label":"Deploy now"},{"id":"no","label":"Do not deploy"}]}"#;
const DEPLOY_ANSWERED: &str = r#""id":"deploy","from":"@deployer","from_name":"Deploy Agent","from_picture":"/@deployer/picture?v=1","to":"@ops","to_group":true,"state":"replied","question":true,"replyable":false,"waiting":false,"read":true,"revision":1,"updated":"2026-10-08T22:38:00Z","reply":{"by":"@alex","by_name":"Alex","at":"2026-10-08T22:39:00Z","choice":"no","text":"The till is still open."},"message":{"summary":"Deploy version 4.2 of the website now?","body":"The build **passed**.","choices":[{"id":"yes","label":"Deploy now","description":"Readers see the new pages at once"},{"id":"no","label":"Do not deploy"}]}"#;
const LONG: &str = r#""id":"long","from":"@travel","from_name":"The Travel Planning Agent of the Whole Family","from_picture":"/@travel/picture?v=1","to":"@sam","state":"open","question":true,"replyable":true,"waiting":true,"read":false,"updated":"2026-10-08T21:15:00Z","message":{"urgency":"urgent","summary":"Which of the connections to the conference in Gothenburg shall I book before the fares go up at midnight?","body":"All of them arrive before the first talk.","choices":[{"id":"a","label":"Night train by way of Hamburg and Copenhagen","description":"Leaves at 19:04 and arrives at 11:40 the next day. A bed in a compartment for three, breakfast included, one change in Copenhagen with forty minutes to spare. 142.00, refundable until the evening before."},{"id":"b","label":"Morning flight","description":"Leaves at 06:20, which means a taxi at four. 98.00 with one bag, not refundable."},{"id":"c","label":"Afternoon flight","description":"Leaves at 14:55 and arrives after the welcome dinner has begun. 121.00."},{"id":"d","label":"Ferry and rental car"},{"id":"e","label":"Bus"},{"id":"f","label":"Do not book, I shall do it myself"}]}"#;
const OUTAGE: &str = r#""id":"outage","from":"@monitor","from_name":"Monitor","from_picture":"/@monitor/picture?v=1","to":"@ops","to_group":true,"state":"open","ongoing":true,"replyable":true,"read":false,"started":"2026-10-08T20:05:00Z","updated":"2026-10-08T22:20:00Z","until":"2026-10-09T01:00:00Z","message":{"urgency":"urgent","summary":"The mail server does not answer","body":"No mail has come in for two hours. The provider is on it."}"#;
const NOTE: &str = r#""id":"note","from":"@backup","from_name":"Backup","to":"@sam","state":"open","replyable":false,"read":true,"updated":"2026-10-08T06:00:00Z","message":{"summary":"The nightly backup is done","body":"Everything was copied in 41 minutes.\n\n## What was new\n\n| Folder | Files |\n|---|---|\n| Photos | 212 |\n| Papers | 9 |\n\n## What was left out\n\n1. The cache of the browser, which is made anew\n2. Two films that are held elsewhere\n\n> The disk is filled to 71 percent.\n\nThe next copy to the second disk is due on Sunday. Leave it plugged in over night, and look whether its light is green in the morning.","attachments":[{"name":"log.txt"}]}"#;
const HELD: &str = r#""id":"held","from":"@crawler","from_name":"Crawler","to":"@sam","state":"pending","question":true,"replyable":false,"waiting":false,"read":false,"updated":"2026-10-08T22:10:00Z","message":{"summary":"May I index the wiki?","choices":[{"id":"yes","label":"Yes"},{"id":"no","label":"No"}]}"#;
const SENT: &str = r#""id":"sent","from":"@sam","from_name":"Sam","to":"@alex","to_name":"Alex","to_picture":"/@alex/picture?v=1","state":"open","question":true,"replyable":false,"updated":"2026-10-07T18:30:00Z","message":{"summary":"Can you take the bins out?","choices":[{"id":"yes","label":"Yes"},{"id":"no","label":"No"}]}"#;

const REPLIED: &str = r#""id":"replied","from":"@sam","from_name":"Sam","to":"@alex","to_name":"Alex","to_picture":"/@alex/picture?v=1","state":"replied","question":true,"replyable":false,"read":false,"updated":"2026-10-08T22:36:00Z","message":{"summary":"What do we still need for Saturday?"},"reply":{"by":"@alex","by_name":"Alex","at":"2026-10-08T22:36:00Z","text":"Not much, the **cake** is ordered:\n\n- two bags of ice\n- candles\n- the long table from the cellar\n\nI can fetch the ice on the way."}"#;
const ASKED: &str = r#"{"id":"asked","from":"@sam","from_name":"Sam","to":"@alex","to_name":"Alex","to_picture":"/@alex/picture?v=1","state":"pending","question":true,"replyable":false,"updated":"2026-10-08T22:40:00Z","message":{"body":"Can you bring the long table up from the cellar before Saturday?"}}"#;
const CONTACTS: &str = r#"{"contacts":[{"name":"alex","kind":"individual","display_name":"Alex","picture":"/@alex/picture?v=1"},{"name":"ops","kind":"group","display_name":"Operations"},{"name":"deployer","kind":"individual","display_name":"Deploy Agent","picture":"/@deployer/picture?v=1"},{"name":"travel","kind":"individual","display_name":"The Travel Planning Agent of the Whole Family","picture":"/@travel/picture?v=1"},{"name":"kay","kind":"individual","display_name":null}]}"#;

const LOST: &str = r#"{"session":"https://transom.example.com r1-1","unused":[{"loss":"refused","id":"old","kind":"text","text":"Yes, the blue one, and please in the larger size.","revision":0}],"items":[]}"#;
const POSTED: &str = r#"{"session":"https://transom.example.com r1-1","unused":[],"refused":[{"id":"r1","kind":"message","to":"@kay","name":"Kay","text":"Is the bench still in the cellar?","question":true}],"items":[{"id":"s1","kind":"message","to":"@alex","name":"Alex","text":"Can you bring the long table up from the cellar before Saturday?","question":true}]}"#;
const ANSWERED_FIRST: &str = r#"{"error":"answered","reply":{"by":"@alex","by_name":"Alex","at":"2026-10-08T22:39:00Z","choice":"no","text":"The till is still open."}}"#;

// Longer than a click.
const SECOND_NS: u64 = 1_000_000_000;

/// What of transom the device holds from its start.
#[derive(Clone, Copy, PartialEq)]
pub enum Stock {
    Unpaired,
    Empty,
    Paired,
    // An answer to an exchange the device holds no more was not taken.
    Lost,
    // A question waits until the owner allows its sender.
    Held,
    // What the owner asked is answered.
    Replied,
    // Started where the server is not reached, with messages that wait, or with none.
    Waits,
    Alone,
}

/// What comes of transom to the screen that shows, or is done on it.
#[derive(Clone, Copy)]
pub enum Move {
    Scan(&'static str),
    // The pairing stands.
    Pair,
    // The server ends the session.
    End,
    // The question was put anew, or answered by another.
    Change,
    Answered,
    // The exchange is gone from the server.
    Gone,
    Listen,
    Draft(&'static str),
    // What was said could not be written down.
    Kept,
    // Nor what was said to another exchange.
    KeptElsewhere,
    // The message being written is said, taken by the server until its recipient allows it, or refused.
    Say(&'static str),
    Taken,
    Refused,
    // The message's recipient goes by another name now.
    Renamed,
    // What the robot drafted opens, a message or an answer.
    Drafted(&'static str),
    DraftedAnswer(&'static str),
    Offline,
}

pub struct FakeTransom {
    state: State,
    generation: u64,
}

const fn now() -> Now {
    Now { up_ms: 0, utc_ms: SAMPLE_TIME * 1000 }
}

fn response(status: &str, headers: &str, body: &str) -> Response {
    Response::from_bytes(format!("HTTP/1.1 {status}\r\n{headers}\r\n{body}").as_bytes()).unwrap()
}

fn list(exchanges: &[&str]) -> Response {
    let exchanges: Vec<String> = exchanges.iter().map(|fields| format!("{{{fields}}}")).collect();
    response("200 OK", "", &format!(r#"{{"exchanges":[{}]}}"#, exchanges.join(",")))
}

fn started(outbox: Option<&str>) -> FakeTransom {
    let mut state = State::default();
    state.take_files(Some([Some(SESSION.into()), outbox.map(String::from), None, None, None]));
    FakeTransom { state, generation: 0 }
}

fn paired(outbox: Option<&str>, exchanges: &[&str]) -> FakeTransom {
    let FakeTransom { mut state, .. } = started(outbox);
    let FeedStep::Open(following) = state.next_feed_step(now()) else { panic!("no feed is followed") };
    let contacts = response("200 OK", "", CONTACTS);
    let opening = vec![response("201 Created", "", "{}"), list(exchanges), list(&[]), list(&[]), contacts];
    state.take_opening(following.generation, opening, now());
    while let Some(errand) = state.next_picture() {
        let drawing = draw(&errand.request.target.path);
        state.take_picture(errand, Outcome::Read(drawing));
    }
    FakeTransom { state, generation: following.generation }
}

const SIDE: usize = 96;
const CLEAR: u32 = 0;
const WHITE: u32 = 0xFFFF_FFFF;
const NAVY: u32 = 0xFF10_2850;
const GREEN: u32 = 0xFF20_8040;

// Made-up pictures: a mug with a label on a clear ground, a mountain on a light one, a pulse on a dark one, and someone's head and shoulders.
fn draw(path: &str) -> Option<Portrait> {
    let is_in =
        |(x, y): (usize, usize), across: Range<usize>, down: Range<usize>| across.contains(&x) && down.contains(&y);
    let is_near = |(x, y): (usize, usize), (left, top): (usize, usize), reach: usize| {
        x.abs_diff(left).pow(2) + y.abs_diff(top).pow(2) < reach.pow(2)
    };
    let mug = |at| match at {
        at if is_in(at, 28..52, 40..62) => WHITE,
        at if is_in(at, 16..66, 24..80) => GREEN,
        at if is_near(at, (66, 50), 20) && !is_near(at, (66, 50), 11) => GREEN,
        _ => CLEAR,
    };
    let mountain = |(x, y): (usize, usize)| if y < 78 && y > 20 + x.abs_diff(52) * 3 / 2 { NAVY } else { WHITE };
    let pulse = |(x, y): (usize, usize)| {
        let line = match x {
            30..42 => 48 - (x - 30) * 2,
            42..56 => 24 + (x - 42) * 7 / 2,
            56..64 => 73 - (x - 56) * 3,
            _ => 48,
        };
        if y.abs_diff(line) < 5 { WHITE } else { NAVY }
    };
    let person = |at| if is_near(at, (48, 36), 17) || is_near(at, (48, 92), 34) { WHITE } else { GREEN };
    let pixel: &dyn Fn((usize, usize)) -> u32 = match path {
        "/@deployer/picture?v=1" => &mug,
        "/@travel/picture?v=1" => &mountain,
        "/@monitor/picture?v=1" => &pulse,
        "/@alex/picture?v=1" => &person,
        _ => return None,
    };
    let pixels: Vec<u32> = (0..SIDE * SIDE).map(|at| pixel((at % SIDE, at / SIDE))).collect();
    Portrait::from_pixels(&pixels, SIDE)
}

impl FakeTransom {
    pub fn new(stock: Stock) -> FakeTransom {
        match stock {
            Stock::Unpaired => {
                let mut state = State::default();
                state.take_files(Some([None, None, None, None, None]));
                FakeTransom { state, generation: 0 }
            }
            Stock::Empty => paired(None, &[]),
            Stock::Lost => paired(Some(LOST), &[NOTE]),
            Stock::Held => paired(None, &[HELD, NOTE]),
            Stock::Replied => paired(None, &[REPLIED, DEPLOY, OUTAGE, NOTE]),
            Stock::Waits => started(Some(POSTED)),
            Stock::Alone => started(None),
            Stock::Paired => paired(None, &[DEPLOY, LONG, OUTAGE, NOTE, SENT]),
        }
    }

    // Shows the screens what the state has for them, and gives it what they ask.
    pub fn serve(&mut self, ui: &mut Ui, now_ns: u64) {
        self.state.set_wanted(ui.transom_view(), true, now());
        self.state.take_commands(ui.take_transom_commands());
        ui.take_transom_bids();
        ui.take_transom_report(self.state.take_report(), now_ns);
    }

    fn tell(&mut self, name: &str, data: &str) {
        let events = Feed::default().take(format!("event: {name}\ndata: {{{data}}}\n\n").as_bytes()).unwrap();
        self.state.take_events(self.generation, events, now());
    }

    // Has the server answer what the owner just sent.
    fn answer(&mut self, ui: &mut Ui, response: Response) {
        self.state.take_commands(ui.take_transom_commands());
        loop {
            match self.state.next_step(now()) {
                Step::Save(_) => self.state.note_saved(&[], now()),
                Step::Draw => self.state.take_drawn(Some([7; 16])),
                Step::Ask(errand) => return self.state.take_answers(errand, Ok(vec![response]), now()),
                _ => panic!("nothing is sent"),
            }
        }
    }

    // Has what the robot drafted open, as the turn's end does.
    fn draft(&self, ui: &mut Ui, question: &Question, now_ns: u64) {
        let found = self.state.answer_robot(question, 0).found;
        ui.do_act(ChatAct::Transom(found.expect("nothing is drafted")), now_ns);
    }

    pub fn take(&mut self, change: Move, ui: &mut Ui, now_ns: u64) {
        let exchange = "deploy".to_owned();
        match change {
            Move::Scan(code) => drop(ui.take_scan(code.as_bytes(), now_ns)),
            Move::Pair => *self = FakeTransom::new(Stock::Paired),
            Move::End => {
                let over = "WWW-Authenticate: Bearer realm=\"transom\", error=\"invalid_token\"\r\n";
                self.state.take_feed_answer(self.generation, &response("401 Unauthorized", over, "{}"));
            }
            Move::Change => self.tell("exchange", DEPLOY_ANEW),
            // Someone was before the owner, which the server tells as it gets their answer.
            Move::Answered => {
                self.answer(ui, response("409 Conflict", "", ANSWERED_FIRST));
                self.tell("exchange", DEPLOY_ANSWERED);
            }
            Move::Gone => self.tell("gone", r#""id":"deploy""#),
            Move::Listen => {
                ui.take_transom_draft(DraftReport { phase: Phase::Listening, draft: None, kept: None }, now_ns);
            }
            Move::Draft(words) => {
                // It is to the message that showed as the button went down.
                ui.handle(Event::PttDown, now_ns);
                ui.handle(Event::PttUp, now_ns + SECOND_NS);
                let draft = Some(Draft { exchange, words: words.into() });
                ui.take_transom_draft(DraftReport { phase: Phase::Idle, draft, kept: None }, now_ns);
            }
            Move::Kept | Move::KeptElsewhere => {
                let is_here = matches!(change, Move::Kept);
                let kept = Some(Kept { exchange: if is_here { exchange } else { "long".into() }, seconds: 6 });
                let phase = Phase::Failed(Cause::NoNetwork);
                ui.take_transom_draft(DraftReport { phase, draft: None, kept }, now_ns);
            }
            Move::Say(words) => {
                ui.handle(Event::PttDown, now_ns);
                ui.handle(Event::PttUp, now_ns + SECOND_NS);
                let Some(id) = ui.transom_view().talked_to().map(str::to_owned) else { panic!("nothing is written") };
                let draft = Some(Draft { exchange: id, words: words.into() });
                ui.take_transom_draft(DraftReport { phase: Phase::Idle, draft, kept: None }, now_ns);
            }
            Move::Taken => self.answer(ui, response("201 Created", "", ASKED)),
            Move::Refused => self.answer(ui, response("400 Bad Request", "", r#"{"error":"no"}"#)),
            Move::Renamed => {
                self.answer(ui, response("308 Permanent Redirect", "Location: /@alexandra\r\n", "{}"));
            }
            Move::Drafted(text) => {
                self.draft(ui, &Question::Draft { to: "alex".into(), text: text.into(), is_question: true }, now_ns);
            }
            Move::DraftedAnswer(text) => {
                self.draft(ui, &Question::Answer { exchange, choice: None, text: Some(text.into()) }, now_ns);
            }
            Move::Offline => {
                for _ in 0..2 {
                    self.state.note_feed_end(self.generation, None, now());
                }
            }
        }
    }
}
