use super::*;
use crate::net::served::{Connection, head, listen};
use crate::openai::tests::unusable;
use crate::storage::scratch;
use crate::sync::tests::wait_until;
use crate::sys::lock;
use crate::wifi::radio::tests::{next_hold, there, unanswered, up};
use r1_funcore::codec::http::Target;
use r1_funcore::domain::transom::drafts::Chore;
use r1_funcore::domain::transom::exchange::Answer;
use r1_funcore::domain::transom::pairing::Pairing;
use r1_funcore::domain::transom::screens::{Link, Opened};
use r1_funcore::domain::transom::service::Response;
use r1_funcore::domain::transom::state::{FeedStep, Following, PictureErrand};
use r1_funcore::domain::transom::{DIRECTORY, state};
use r1_funcore::domain::voice::{Bid, Phase};
use r1_funcore::net::fetch::to_wait;
use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::Instant;

const QUESTION: &str = r#"{"id":"q1","from":"@deployer","to":"@sam","state":"open","replyable":true,"waiting":true,"read":false,"updated":"2026-10-16T14:00:00Z","message":{"summary":"Deploy?","choices":[{"id":"yes","label":"Yes"}]}}"#;
const PICTURE: &[u8] = include_bytes!("../../../funcore/assets/webp/cup.webp");
const NEWS: &str = r#"{"id":"n1","from":"@deployer","to":"@sam","state":"open","read":false,"updated":"2026-10-16T14:05:00Z","message":{"summary":"Deployed"}}"#;

type Requests = Arc<Mutex<Vec<(String, String)>>>;

fn answer(status: &str, headers: &str, body: &str) -> Vec<u8> {
    answer_bytes(status, headers, body.as_bytes())
}

fn answer_bytes(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let head = format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\n\r\n", body.len());
    [head.as_bytes(), body].concat()
}

// A transom server's answer to the request that begins so.
fn answer_to(line: &str) -> Vec<u8> {
    let json = "Content-Type: application/json\r\n";
    match line {
        "POST /login/app" => answer("200 OK", json, r#"{"token":"transom_t0ken"}"#),
        "GET /" => answer("303 See Other", "Location: /@sam/exchanges\r\n", ""),
        "POST /logout" => b"HTTP/1.1 204 No Content\r\n\r\n".to_vec(),
        "POST /@deployer" => answer("201 Created", json, &NEWS.replace("\"n1\"", "\"m1\"")),
        "POST /@wordy" => answer("201 Created", json, &format!(r#"{{"id":"m2","body":"{}"}}"#, "x".repeat(2 << 20))),
        "PUT /exchanges/q1/reply" => answer("200 OK", json, &QUESTION.replace("\"open\"", "\"replied\"")),
        line if line.starts_with("PUT /@sam/devices/r1-") => answer("201 Created", json, "{}"),
        "GET /@sam/exchanges?limit=50" => answer("200 OK", json, &format!(r#"{{"exchanges":[{QUESTION}]}}"#)),
        line if line.starts_with("GET /@sam/exchanges?") => answer("200 OK", json, r#"{"exchanges":[]}"#),
        "GET /@drawn/picture?v=1" => answer_bytes("200 OK", "Content-Type: image/webp\r\n", PICTURE),
        "GET /@large/picture?v=1" => answer_bytes("200 OK", "", &vec![0; 300 << 10]),
        "GET /@broken/picture?v=1" => answer_bytes("502 Bad Gateway", "", &vec![0; 300 << 10]),
        "GET /@gone/picture?v=1" => answer("404 Not Found", json, "{}"),
        _ => answer("200 OK", json, "{}"),
    }
}

// Serves transom to every connection; the live feed tells each text of `events` as it is sent, and closes once no more can come.
fn serve(listener: &TcpListener, events: Receiver<String>) -> Requests {
    let (requests, events) = (Requests::default(), Arc::new(Mutex::new(events)));
    let (listener, told) = (listener.try_clone().unwrap(), Arc::clone(&requests));
    thread::spawn(move || {
        loop {
            let (mut connection, told, events) =
                (Connection::accept(&listener), Arc::clone(&told), Arc::clone(&events));
            thread::spawn(move || {
                while let Some((request, body)) = head(&mut connection) {
                    let line = request.split(" HTTP/1.1").next().unwrap().to_owned();
                    lock(&told).push((line.clone(), String::from_utf8(body).unwrap()));
                    if !request.contains("Accept: text/event-stream\r\n") {
                        connection.write_all(&answer_to(&line)).unwrap();
                        continue;
                    }
                    let head = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n: hello\n\n";
                    connection.write_all(head).unwrap();
                    connection.flush().unwrap();
                    lock(&events).iter().for_each(|event| {
                        let _ = connection.write_all(event.as_bytes()).and_then(|()| connection.flush());
                    });
                    return;
                }
            });
        }
    });
    requests
}

fn pairing(server: &Target) -> Command {
    let text = format!("transom-pair:1?server=https://{}:{}&code=c0de&verifier=v", server.host, server.port);
    Command::Pair(Pairing::parse(&text).unwrap())
}

// Takes reports until one is as it is waited for.
fn wait_report(transom: &Transom, mut is_it: impl FnMut(&Report) -> bool) {
    wait_until(|| is_it(&transom.latest()));
}

fn has_asked(requests: &Requests, line: &str) -> bool {
    lock(requests).iter().any(|(asked, _)| asked == line)
}

fn file(root: &Path, name: &str) -> String {
    std::fs::read_to_string(root.join(DIRECTORY).join(name)).unwrap_or_default()
}

// Takes the scratch directory away, into which a thread may still write what the test does not wait for.
fn clear(root: &Path) {
    wait_until(|| std::fs::remove_dir_all(root).is_ok());
}

// A device paired with a server that serves `events` on its feed.
fn paired(root: &Path, events: Receiver<String>) -> (Transom, Requests) {
    paired_through(root, there(20), events)
}

fn paired_through(root: &Path, online: Online, events: Receiver<String>) -> (Transom, Requests) {
    let (target, listener) = listen("/");
    let requests = serve(&listener, events);
    let transom = Transom::new(Data::with_root(root), online).unwrap();
    transom.want(&View::Inbox, true);
    wait_report(&transom, |report| report.status.link == Link::Unpaired(None));
    transom.ask(vec![pairing(&target)]);
    wait_report(&transom, |report| matches!(report.status.link, Link::Paired(_)) && report.status.is_connected);
    (transom, requests)
}

#[test]
fn paired_device_follows_the_feed() {
    let root = scratch("transom-feed");
    let (sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    let lines: Vec<String> = lock(&requests).iter().map(|(line, _)| line.clone()).collect();
    assert_eq!(lines[..2], ["POST /login/app", "GET /"]);
    assert!(lines[2].starts_with("PUT /@sam/devices/r1-"), "registered before all else: {lines:?}");
    assert_eq!((lines[3].as_str(), lines.len()), ("GET /@sam/exchanges", 9), "the feed is open before the lists");
    assert_eq!(lines[8], "GET /@sam/contacts");
    assert_eq!(lock(&requests)[0].1, r#"{"code":"c0de","verifier":"v"}"#);
    assert!(file(&root, "session").contains("transom_t0ken"));

    sender.send(format!("event: exchange\ndata: {NEWS}\n\n")).unwrap();
    let mut rows = Vec::new();
    wait_report(&transom, |report| {
        rows.extend(report.rows.iter().flatten().map(|row| row.id.clone()));
        report.has_notice
    });
    assert!(rows.contains(&"n1".into()));
    drop(sender);
    wait_report(&transom, |report| !report.status.is_connected);
    clear(&root);
}

#[test]
fn pictures_are_fetched_once_and_kept() {
    let root = scratch("transom-pictures");
    let (sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    let news = |id: &str, whose: &str, minute: u32| {
        let news = NEWS.replace("\"n1\"", &format!("\"{id}\"")).replace(":05:", &format!(":{minute}:"));
        let picture = format!("\"to\":\"@sam\",\"from_picture\":\"/@{whose}/picture?v=1\"");
        format!("event: exchange\ndata: {}\n\n", news.replace("\"to\":\"@sam\"", &picture))
    };
    sender
        .send(news("n1", "large", 40) + &news("n2", "gone", 30) + &news("n5", "broken", 25) + &news("n3", "drawn", 20))
        .unwrap();
    wait_until(|| file(&root, "pictures").lines().any(|line| line.len() > 1000));
    let kept = file(&root, "pictures");
    let addresses: Vec<&str> = kept.lines().skip(1).map(|line| line.split(' ').next().unwrap()).collect();
    assert_eq!(
        addresses,
        ["/@drawn/picture?v=1", "/@large/picture?v=1"],
        "what the server did not give is asked again"
    );
    sender.send(news("n4", "drawn", 50)).unwrap();
    wait_report(&transom, |report| report.rows.iter().flatten().any(|row| row.id == "n4"));
    let asked = lock(&requests).iter().filter(|(line, _)| line.contains("/picture")).count();
    assert_eq!(asked, 4);
    transom.ask(vec![Command::Unpair]);
    wait_until(|| !root.join(DIRECTORY).join("pictures").exists());
    clear(&root);
}

#[test]
fn answer_reaches_the_server() {
    let root = scratch("transom-answer");
    let (_sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    transom.want(&View::Exchange("q1".into()), true);
    wait_report(&transom, |report| matches!(&report.opened, Some(Opened::Here(detail)) if detail.can_answer));
    let answer = Command::Answer { id: "q1".into(), revision: 1, answer: Answer::Choice("yes".into()) };
    transom.ask(vec![answer]);
    wait_until(|| has_asked(&requests, "PUT /exchanges/q1/reply") && has_asked(&requests, "POST /@sam/read"));
    let sent = lock(&requests).iter().find(|(line, _)| line.ends_with("/reply")).map(|(_, body)| body.clone());
    assert_eq!(sent.as_deref(), Some(r#"{"choice":"yes","text":null,"revision":1}"#));
    wait_until(|| file(&root, "outbox").ends_with(r#""items":[]}"#));
    clear(&root);
}

#[test]
fn message_reaches_the_server_once() {
    let root = scratch("transom-message");
    let (_sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    let question = Question::Draft { to: "deployer".into(), text: "Is it out?".into(), is_question: true };
    let Some(Opening::Message(message)) = transom.answer_robot(&question).found else { panic!("nothing is drafted") };
    transom.ask(vec![Command::Send { message, refused: None }]);
    wait_report(&transom, |report| report.rows.iter().flatten().any(|row| row.id == "m1"));
    let sent: Vec<String> =
        lock(&requests).iter().filter(|(line, _)| line == "POST /@deployer").map(|(_, body)| body.clone()).collect();
    assert_eq!(sent, [r#"{"body":"Is it out?","prompt":""}"#]);
    wait_until(|| file(&root, "outbox").ends_with(r#""items":[]}"#));
    clear(&root);
}

#[test]
fn message_whose_answer_is_too_large_is_sent_once() {
    let root = scratch("transom-large");
    let (sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    let news = NEWS.replace("@deployer", "@wordy").replace("n1", "w1");
    sender.send(format!("event: exchange\ndata: {news}\n\n")).unwrap();
    wait_report(&transom, |report| report.rows.iter().flatten().any(|row| row.id == "w1"));
    let question = Question::Draft { to: "wordy".into(), text: "Is it out?".into(), is_question: true };
    let Some(Opening::Message(message)) = transom.answer_robot(&question).found else { panic!("nothing is drafted") };
    transom.ask(vec![Command::Send { message, refused: None }]);
    wait_until(|| file(&root, "outbox").ends_with(r#""items":[]}"#) && has_asked(&requests, "POST /@wordy"));
    assert_eq!(lock(&requests).iter().filter(|(line, _)| line == "POST /@wordy").count(), 1);
    clear(&root);
}

#[test]
fn robot_is_answered_without_the_server() {
    let root = scratch("transom-robot");
    let (_sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    let asked = lock(&requests).len();
    let told = transom.answer_robot(&Question::Read(None)).told;
    assert!(told.contains("Waiting on the user:") && told.contains("Deploy?"), "{told}");
    let question = Question::Answer { exchange: "q1".into(), choice: Some("yes".into()), text: None };
    assert!(matches!(transom.answer_robot(&question).found, Some(Opening::Answer { .. })));
    assert_eq!(lock(&requests).len(), asked, "neither asks the server, nor marks or sends anything");
    clear(&root);
}

#[test]
fn answer_goes_out_before_the_device_sleeps() {
    let root = scratch("transom-sleep");
    let (_sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    transom.ask(vec![Command::Answer { id: "q1".into(), revision: 1, answer: Answer::Choice("yes".into()) }]);
    transom.want(&View::Nothing, false);
    transom.shared.tell(State::grant_radio);
    wait_until(|| transom.is_off());
    assert!(has_asked(&requests, "PUT /exchanges/q1/reply"));
    clear(&root);
}

#[test]
fn unpaired_device_forgets_and_signs_out() {
    let root = scratch("transom-unpair");
    let (_sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    transom.ask(vec![Command::Unpair]);
    wait_until(|| has_asked(&requests, "POST /logout"));
    assert_eq!(state::FORGOTTEN.map(|name| file(&root, name)), [const { String::new() }; 4]);
    assert!(matches!(transom.latest().status.link, Link::Unpaired(Some(_))));
    clear(&root);
}

#[test]
fn restart_keeps_the_sign_in() {
    let root = scratch("transom-restart");
    let (_sender, events) = mpsc::channel();
    let (first, _requests) = paired(&root, events);
    wait_until(|| file(&root, "session").contains("sam"));
    first.want(&View::Nothing, false);
    let second = Transom::new(Data::with_root(&root), unanswered()).unwrap();
    second.note_storage();
    wait_report(&second, |report| matches!(report.status.link, Link::Paired(_)));
    clear(&root);
}

#[test]
fn unusable_partition_is_told() {
    let transom = Transom::new(Data::unusable(), unanswered()).unwrap();
    transom.note_storage();
    assert_eq!(transom.latest().status.link, Link::Reading, "nothing runs for a partition that is not there");
    transom.want(&View::Inbox, true);
    wait_report(&transom, |report| report.status.link == Link::Unreadable);
    assert!(transom.is_off());
}

#[test]
fn sign_in_that_does_not_read_is_not_taken_for_none() {
    for (name, link) in [("session", Link::Unreadable), ("outbox", Link::Unreadable), ("notices", Link::Unpaired(None))]
    {
        let root = scratch(&format!("transom-unread-{name}"));
        // A directory stands where the file should, which no read takes for a file that is missing.
        std::fs::create_dir_all(root.join(DIRECTORY).join(name)).unwrap();
        let transom = Transom::new(Data::with_root(&root), unanswered()).unwrap();
        transom.note_storage();
        wait_report(&transom, |report| report.status.link == link);
        clear(&root);
    }
}

#[test]
fn unpaired_device_does_nothing() {
    let (root, online) = (scratch("transom-none"), unanswered());
    let transom = Transom::new(Data::with_root(&root), online.clone()).unwrap();
    transom.note_storage();
    assert_eq!(transom.latest().status.link, Link::Unpaired(None), "home tells that a device is to be paired");
    for is_awake in [true, false, true] {
        transom.want(&View::Nothing, is_awake);
        assert!(transom.is_off());
    }
    assert!(transom.idle.borrow().is_some(), "no thread was started");
    assert!(!transom.want(&View::Nothing, true), "the main loop tells the threads nothing twice");
    assert_eq!(next_hold(&online), 1, "no network is asked for");
    assert!(!root.join(DIRECTORY).exists(), "nothing is written");
    clear(&root);
}

// The files of a device paired with the server at `target`.
fn sign_in(target: &Target) -> [Option<String>; state::FILES.len()] {
    let server = format!("https://{}:{}", target.host, target.port);
    let session =
        format!(r#"{{"server":"{server}","token":"transom_t0ken","device":"r1-1","name":"sam","registered":true}}"#);
    [Some(session), None, None, None, None]
}

// What a feed that is about to be followed is asked by, over a state of its own.
fn following(target: &Target) -> (Arc<Shared>, Following) {
    let shared = Arc::new(Shared::new(State::default()).unwrap());
    shared.board.lock().take_files(Some(sign_in(target)));
    let FeedStep::Open(following) = shared.board.lock().next_feed_step(now()) else { panic!("no feed to follow") };
    (shared, following)
}

// What a device paired with the server at `target` asks for a sender's picture by.
fn picture_errand(target: &Target) -> PictureErrand {
    let (shared, following) = following(target);
    let news = NEWS.replace("\"to\"", "\"from_picture\":\"/@drawn/picture?v=1\",\"to\"");
    let response = |text: String| Response::from_bytes(format!("HTTP/1.1 200 OK\r\n\r\n{text}").as_bytes()).unwrap();
    let list = || response(format!(r#"{{"exchanges":[{news}]}}"#));
    let mut state = shared.board.lock();
    assert!(state.take_opening(following.generation, vec![response("{}".into()), list(), list(), list()], now()));
    state.next_picture().unwrap()
}

#[test]
fn connection_is_kept_for_its_own_server_alone() {
    let mut kept = None;
    let asked = [0, 1].map(|_| {
        let (target, listener) = listen("/");
        let requests = serve(&listener, mpsc::channel().1);
        for _ in 0..2 {
            requests::ask_picture(&picture_errand(&target).request, &mut kept, &up()).unwrap();
        }
        requests
    });
    assert_eq!(asked.map(|requests| lock(&requests).len()), [2, 2], "no server is shown the token of another's");
}

#[test]
fn silent_feed_is_let_go_of() {
    let (target, listener) = listen("/");
    let (_sender, events) = mpsc::channel();
    let requests = serve(&listener, events);
    let (shared, following) = following(&target);
    let start = Instant::now();
    let silence = Duration::from_millis(500);
    assert!(feed::follow_one(&shared, &there(1), &following, silence).is_err());
    assert!(start.elapsed() >= silence && start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    assert!(has_asked(&requests, "GET /@sam/exchanges"));
}

// A server that has ended the session of whoever asks.
fn refuse(listener: TcpListener) {
    thread::spawn(move || {
        loop {
            let mut connection = Connection::accept(&listener);
            while head(&mut connection).is_some() {
                let over = "WWW-Authenticate: Bearer realm=\"transom\", error=\"invalid_token\"\r\n";
                connection.write_all(&answer("401 Unauthorized", over, "{}")).unwrap();
                connection.flush().unwrap();
            }
        }
    });
}

#[test]
fn errand_stops_at_what_ends_it() {
    let (target, listener) = listen("/");
    refuse(listener);
    let (_, following) = following(&target);
    let responses = requests::ask_all(&following.opening, Instant::now(), &up()).unwrap();
    assert_eq!((responses.len(), following.opening.len()), (1, 5), "the others would be refused too");
}

#[test]
fn session_that_ends_on_the_feed_is_forgotten() {
    let root = scratch("transom-over");
    let (target, listener) = listen("/");
    refuse(listener);
    let data = Data::with_root(&root);
    data.put(DIRECTORY, "session", sign_in(&target)[0].as_ref().unwrap().as_bytes()).unwrap();
    let transom = Transom::new(data, there(20)).unwrap();
    transom.note_storage();
    wait_report(&transom, |report| matches!(report.status.link, Link::Unpaired(Some(_))));
    wait_until(|| file(&root, "session").is_empty());
    clear(&root);
}

#[test]
fn network_is_let_go_of_between_errands() {
    let (root, online) = (scratch("transom-hold"), there(500));
    let (_sender, events) = mpsc::channel();
    let (transom, requests) = paired_through(&root, online.clone(), events);
    let mut is_read = false;
    wait_until(|| {
        let (before, count) = (next_hold(&online), lock(&requests).len());
        is_read = !is_read;
        transom.ask(vec![Command::Mark { id: "q1".into(), is_read }]);
        wait_until(|| lock(&requests).len() > count);
        next_hold(&online) > before + 1
    });
    clear(&root);
}

#[test]
fn errand_ends_with_its_time() {
    let (target, listener) = listen("/");
    // A server that is never done with its side of the handshake, and never silent.
    thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        let _ = connection.write_all(&[22, 3, 3, 64, 0]);
        while connection.write_all(&[0]).is_ok() {
            thread::sleep(Duration::from_millis(10));
        }
    });
    let (_, following) = following(&target);
    let given = to_wait(Duration::MAX, Some(Duration::ZERO)).unwrap();
    let start = Instant::now().checked_sub(given - Duration::from_millis(200)).expect("a clock that has run so long");
    let begun = Instant::now();
    assert!(requests::ask_all(&following.opening, start, &up()).is_err());
    assert!(begun.elapsed() < Duration::from_secs(5), "{:?}", begun.elapsed());
}

#[test]
fn join_is_given_up_in_time() {
    let start = Instant::now();
    assert!(matches!(join(&unanswered(), Duration::from_millis(20)), Err(Fault::Offline(_))));
    assert!(start.elapsed() < JOIN_LIMIT, "a radio that does not answer is waited for no longer");
    assert!(join(&there(1), JOIN_LIMIT).is_ok());
}

#[test]
fn answer_said_is_kept_as_it_is_not_written_down() {
    let mut dictation = Dictation::new(unusable());
    assert!(dictation.want_for(&View::Inbox, true).is_none() && dictation.is_off(), "nothing is said to the inbox");
    assert!(dictation.want_for(&View::Exchange("q1".into()), true).is_some());
    let shared = Arc::clone(&dictation.job.as_ref().unwrap().shared);
    let mut state = shared.board.lock();
    state.hush();
    state.take_recording(Some((vec![1, 2], 3)));
    drop(state);
    shared.wake_all();
    wait_until(|| matches!(dictation.latest().phase, Phase::Failed(_)));
    assert_eq!(dictation.latest().kept.map(|kept| (kept.exchange, kept.seconds)), Some(("q1".into(), 3)));
    dictation.ask(vec![Bid::Job(Chore::LetGo)]);
    wait_until(|| dictation.latest().kept.is_none());
}
