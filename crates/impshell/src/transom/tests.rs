use super::*;
use crate::net::served::{Connection, head, listen};
use crate::openai::tests::unusable;
use crate::storage::scratch;
use crate::sync::tests::wait_until;
use crate::sys::lock;
use crate::wifi::radio::tests::{there, unanswered};
use r1_funcore::codec::http::Target;
use r1_funcore::domain::transom::drafts::Chore;
use r1_funcore::domain::transom::exchange::Answer;
use r1_funcore::domain::transom::pairing::Pairing;
use r1_funcore::domain::transom::screens::{Link, Opened};
use r1_funcore::domain::transom::{DIRECTORY, state};
use r1_funcore::domain::voice::{Bid, Phase};
use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::Instant;

const QUESTION: &str = r#"{"id":"q1","from":"@deployer","to":"@sam","state":"open","replyable":true,"waiting":true,"read":false,"updated":"2026-10-16T14:00:00Z","message":{"summary":"Deploy?","choices":[{"id":"yes","label":"Yes"}]}}"#;
const NEWS: &str = r#"{"id":"n1","from":"@deployer","to":"@sam","state":"open","read":false,"updated":"2026-10-16T14:05:00Z","message":{"summary":"Deployed"}}"#;

type Requests = Arc<Mutex<Vec<(String, String)>>>;

fn answer(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

// A transom server's answer to the request that begins so.
fn answer_to(line: &str) -> Vec<u8> {
    let json = "Content-Type: application/json\r\n";
    match line {
        "POST /login/app" => answer("200 OK", json, r#"{"token":"transom_t0ken"}"#),
        "GET /" => answer("303 See Other", "Location: /@sam/exchanges\r\n", ""),
        "POST /logout" => b"HTTP/1.1 204 No Content\r\n\r\n".to_vec(),
        "PUT /exchanges/q1/reply" => answer("200 OK", json, &QUESTION.replace("\"open\"", "\"replied\"")),
        line if line.starts_with("PUT /@sam/devices/r1-") => answer("201 Created", json, "{}"),
        "GET /@sam/exchanges?limit=50" => answer("200 OK", json, &format!(r#"{{"exchanges":[{QUESTION}]}}"#)),
        line if line.starts_with("GET /@sam/exchanges?") => answer("200 OK", json, r#"{"exchanges":[]}"#),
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
    let (target, listener) = listen("/");
    let requests = serve(&listener, events);
    let transom = Transom::start(Data::with_root(root), there(20)).unwrap();
    transom.want(View::Inbox, true);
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
    assert_eq!((lines[3].as_str(), lines.len()), ("GET /@sam/exchanges", 8), "the feed is open before the lists");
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
fn answer_reaches_the_server() {
    let root = scratch("transom-answer");
    let (_sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    transom.want(View::Exchange("q1".into()), true);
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
fn answer_goes_out_before_the_device_sleeps() {
    let root = scratch("transom-sleep");
    let (_sender, events) = mpsc::channel();
    let (transom, requests) = paired(&root, events);
    transom.ask(vec![Command::Answer { id: "q1".into(), revision: 1, answer: Answer::Choice("yes".into()) }]);
    transom.want(View::Nothing, false);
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
    assert_eq!(state::FORGOTTEN.map(|name| file(&root, name)), [const { String::new() }; 3]);
    assert!(matches!(transom.latest().status.link, Link::Unpaired(Some(_))));
    clear(&root);
}

#[test]
fn restart_keeps_the_sign_in() {
    let root = scratch("transom-restart");
    let (_sender, events) = mpsc::channel();
    let (first, _requests) = paired(&root, events);
    wait_until(|| file(&root, "session").contains("sam"));
    first.want(View::Nothing, false);
    let second = Transom::start(Data::with_root(&root), unanswered()).unwrap();
    wait_report(&second, |report| matches!(report.status.link, Link::Paired(_)));
    clear(&root);
}

#[test]
fn unusable_partition_leaves_it_unpaired() {
    let transom = Transom::start(Data::unusable(), unanswered()).unwrap();
    wait_report(&transom, |report| report.status.link == Link::Unpaired(None));
    assert!(transom.is_off());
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
    let dictation = Dictation::start(unusable()).unwrap();
    dictation.want_for(&View::Exchange("q1".into()), true);
    let mut state = dictation.shared.board.lock();
    state.hush();
    state.take_recording(Some((vec![1, 2], 3)));
    drop(state);
    dictation.shared.wake_all();
    wait_until(|| matches!(dictation.latest().phase, Phase::Failed(_)));
    assert_eq!(dictation.latest().kept.map(|kept| (kept.exchange, kept.seconds)), Some(("q1".into(), 3)));
    dictation.ask(vec![Bid::Job(Chore::LetGo)]);
    wait_until(|| dictation.latest().kept.is_none());
}
