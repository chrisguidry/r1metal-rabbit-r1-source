use super::tests::{at, errand, open_feed, opened, paired, question, serve, settle_files, show, started};
use super::*;
use crate::codec::http::Head;
use crate::domain::transom::message::tests::message;
use crate::domain::transom::service::tests::response;
use crate::domain::transom::session::tests::session;
use alloc::format;
use alloc::vec;

const KEY: &str = "07070707070707070707070707070707";
const REFUSED: (&str, &str, &str) = ("400 Bad Request", "", r#"{"error":"no"}"#);

fn send(text: &str) -> Command {
    Command::Send { message: message("@kay", text, true), refused: None }
}

// What the owner asked Kay, as the server tells it, with `fields` besides.
fn asked(fields: &str) -> String {
    format!(
        r#"{{"id":"m1","from":"@sam","to":"@kay","state":"open","question":true,"updated":"2026-10-16T14:05:00Z","message":{{"summary":"Lunch?"}}{fields}}}"#
    )
}

fn answered(fields: &str) -> String {
    asked(&format!(
        r#","state":"replied","reply":{{"by":"@kay","at":"2026-10-16T14:06:00Z","text":"At one."}}{fields}"#
    ))
    .replacen(r#""state":"open","#, "", 1)
}

fn change(exchange: &str) -> Vec<Event> {
    vec![Event::Changed(Exchange::parse(exchange).unwrap().into())]
}

#[test]
fn message_is_written_with_its_key_before_it_is_sent() {
    let mut state = paired();
    state.take_commands(vec![send("  Lunch? ")]);
    assert!(state.take_report().status.posted.is_empty(), "without a key it is not shown under one");
    assert!(matches!(state.next_step(at(0)), Step::Draw));
    state.take_drawn(Some([7; DEVICE_BYTES]));
    let Step::Save(files) = state.next_step(at(0)) else { panic!("it is sent before it is written") };
    assert!(files.iter().any(|(place, text)| *place == OUTBOX && text.contains(KEY) && text.contains("Lunch?")));
    state.note_saved(&[], at(0));
    let report = state.take_report();
    assert_eq!(
        report.status.posted.iter().map(|it| (it.key.as_str(), it.is_refused)).collect::<Vec<_>>(),
        [(KEY, false)]
    );
    assert!(report.rows.is_some_and(|rows| rows[0].id == KEY && rows[0].is_unsent && rows[0].is_sent));
    let first = errand(&mut state, at(0));
    let request = first.requests[0].clone();
    assert_eq!(request.target.path, "/@kay");
    state.take_answers(first, Err(Fault::Temporary("the connection broke".into())), at(0));
    let again = errand(&mut state, at(1));
    assert!(again.requests[0] == request, "it is sent again under its key");
    let mut state = started(&session(), &state.outbox);
    let after = errand(&mut state, at(0));
    assert!(after.requests[0] == request, "the same after a restart");
    state.take_answers(after, Ok(vec![response("200 OK", "", &asked(""))]), at(0));
    let report = state.take_report();
    assert!(report.status.posted.is_empty() && report.status.unsent == 0);
    assert_eq!((report.sent.len(), report.sent[0].exchange.as_deref()), (1, Some("m1")));
}

#[test]
fn page_in_place_of_a_reply_keeps_the_message() {
    let mut state = paired();
    state.take_commands(vec![send("Lunch?")]);
    for (seconds, status) in [(0, "200 OK"), (9, "502 Bad Gateway"), (99, "503 Service Unavailable")] {
        assert_eq!(serve(&mut state, at(seconds), (status, "", "<html>")), "/@kay");
        assert_eq!(state.take_report().status.posted.len(), 1, "{status}");
    }
}

#[test]
fn same_words_twice_are_two_messages() {
    let mut state = paired();
    state.take_commands(vec![send("Lunch?"), send("Lunch?")]);
    for key in [7, 8] {
        assert!(matches!(state.next_step(at(0)), Step::Draw));
        state.take_drawn(Some([key; DEVICE_BYTES]));
    }
    assert_eq!(state.outbox.posted().len(), 2);
}

#[test]
fn message_refused_is_kept_until_it_is_replaced_or_let_go_of() {
    let mut state = paired();
    state.take_commands(vec![send("Lunch?")]);
    serve(&mut state, at(0), REFUSED);
    settle_files(&mut state);
    let mut state = started(&session(), &state.outbox);
    let posted = state.take_report().status.posted;
    assert_eq!((posted.len(), posted[0].is_refused, posted[0].message.text.as_str()), (1, true, "Lunch?"));
    state.take_commands(vec![Command::Send { message: message("@kay", "Supper?", true), refused: Some(KEY.into()) }]);
    let errand = errand(&mut state, at(0));
    let posted = state.take_report().status.posted;
    assert_eq!((posted.len(), posted[0].is_refused, posted[0].message.text.as_str()), (1, false, "Supper?"));
    state.take_answers(errand, Ok(vec![response(REFUSED.0, "", REFUSED.2)]), at(0));
    state.take_commands(vec![Command::LetGo(KEY.into())]);
    assert!(state.take_report().status.posted.is_empty());
}

#[test]
fn message_without_a_key_is_told_not_sent() {
    let mut state = paired();
    state.take_commands(vec![send("Lunch?")]);
    assert!(matches!(state.next_step(at(0)), Step::Draw));
    state.take_drawn(None);
    let posted = state.take_report().status.posted;
    assert_eq!((posted.len(), posted[0].is_refused), (1, true));
}

#[test]
fn unpaired_device_sends_no_message() {
    let mut state = State::default();
    state.take_files(Some([None, None, None, None, None]));
    state.take_commands(vec![send("Lunch?")]);
    assert!(state.outbox.posted().is_empty() && !matches!(state.next_step(at(0)), Step::Draw));
    let mut state = paired();
    state.take_commands(vec![send("Lunch?"), Command::Unpair]);
    assert!(state.take_report().status.posted.is_empty());
}

#[test]
fn contacts_come_with_the_feed_or_from_the_inbox() {
    let contacts =
        r#"{"contacts":[{"name":"ops","kind":"group"},{"name":"kay","kind":"individual","display_name":"Kay"}]}"#;
    for (status, body, handles) in [
        ("200 OK", contacts, ["@ops", "@kay"].as_slice()),
        ("404 Not Found", r#"{"error":"nothing here"}"#, &["@deployer"]),
        ("403 Forbidden", r#"{"error":"no"}"#, &["@deployer"]),
        ("200 OK", "<html>", &["@deployer"]),
    ] {
        let mut state = started(&session(), &Outbox::default());
        let FeedStep::Open(following) = state.next_feed_step(at(0)) else { panic!("no feed is followed") };
        assert_eq!(following.opening.last().map(|request| request.target.path.as_str()), Some("/@sam/contacts"));
        let list = |exchanges: &str| response("200 OK", "", &format!(r#"{{"exchanges":[{exchanges}]}}"#));
        let registered = response("201 Created", "", "{}");
        let opening = vec![registered, list(&question("a", "")), list(""), list(""), response(status, "", body)];
        assert!(state.take_opening(following.generation, opening, at(0)), "{status}");
        let told = state.take_report().contacts.expect("they are new");
        assert_eq!(told.iter().map(|contact| contact.party.handle.as_str()).collect::<Vec<_>>(), handles, "{status}");
        assert!(state.take_report().contacts.is_none(), "told once");
    }
}

const KAY: &str = r#"{"contacts":[{"name":"kay","kind":"individual"}]}"#;

// A device whose server tells whom the owner can write to: Kay.
fn knowing_kay(exchanges: &str) -> State {
    let mut state = started(&session(), &Outbox::default());
    let FeedStep::Open(following) = state.next_feed_step(at(0)) else { panic!("no feed is followed") };
    let list = |exchanges: &str| response("200 OK", "", &format!(r#"{{"exchanges":[{exchanges}]}}"#));
    let opening =
        vec![response("201 Created", "", "{}"), list(exchanges), list(""), list(""), response("200 OK", "", KAY)];
    assert!(state.take_opening(following.generation, opening, at(0)));
    settle_files(&mut state);
    state.take_report();
    state
}

#[test]
fn contacts_are_read_again_for_a_stranger_at_most_once_a_minute() {
    let mut state = knowing_kay("");
    let generation = state.generation;
    let _ = state.take_events(generation, change(&asked("")), at(1));
    settle_files(&mut state);
    assert!(matches!(state.next_step(at(99)), Step::Wait { limit: None, .. }), "Kay is known");
    let _ = state.take_events(generation, change(&question("b", "")), at(1));
    settle_files(&mut state);
    let Step::Wait { limit, .. } = state.next_step(at(1)) else { panic!("they were read a second ago") };
    assert_eq!(limit, Some(Duration::from_secs(59)));
    let both = KAY.replace("[", r#"[{"name":"deployer","kind":"individual"},"#);
    assert_eq!(serve(&mut state, at(60), ("200 OK", "", &both)), "/@sam/contacts");
    let handles: Vec<String> =
        state.take_report().contacts.expect("they are new").into_iter().map(|contact| contact.party.handle).collect();
    assert_eq!(handles, ["@deployer", "@kay"]);
    let _ = state.take_events(generation, change(&question("c", "")), at(300));
    settle_files(&mut state);
    assert!(matches!(state.next_step(at(300)), Step::Wait { limit: None, .. }), "who wrote is known now");
}

#[test]
fn contacts_are_read_again_after_an_answer_to_the_server() {
    let invited = question("a", "").replace("@deployer", "@transom");
    let mut state = knowing_kay(&invited);
    let answer = Command::Answer { id: "a".into(), revision: 1, answer: Answer::Choice("yes".into()) };
    state.take_commands(vec![answer]);
    let replied = invited.replace(r#""state":"open""#, r#""state":"replied""#);
    assert_eq!(serve(&mut state, at(90), ("200 OK", "", &replied)), "/exchanges/a/reply");
    settle_files(&mut state);
    let errand = errand(&mut state, at(90));
    assert_eq!(errand.requests[0].target.path, "/@sam/contacts");
    state.take_answers(errand, Err(Fault::Temporary("the connection broke".into())), at(90));
    assert_eq!(state.to_contacts()[0].party.handle, "@kay", "those known stay");
    assert!(state.failure.is_none(), "nothing of the owner's waits for it");
    assert!(matches!(state.next_step(at(91)), Step::Wait { limit: Some(_), .. }));
    state.set_wanted(View::Nothing, false, at(200));
    assert!(matches!(state.next_step(at(200)), Step::Wait { limit: None, .. }), "asleep nothing is read for it");
}

#[test]
fn message_to_a_renamed_recipient_is_refused_at_once() {
    let mut state = knowing_kay("");
    state.take_commands(vec![send("Lunch?")]);
    let moved = ("308 Permanent Redirect", "Location: /@kaye\r\n", "{}");
    assert_eq!(serve(&mut state, at(90), moved), "/@kay");
    let posted = state.take_report().status.posted;
    assert_eq!((posted.len(), posted[0].is_refused, posted[0].moved.as_deref()), (1, true, Some("@kaye")));
    let errand = errand(&mut state, at(90));
    assert_eq!(errand.requests[0].target.path, "/@sam/contacts", "whom there is now is read again");
}

#[test]
fn whom_messages_wait_for_can_be_written_to_after_a_restart() {
    let mut outbox = Outbox::default();
    outbox.refuse("r1".into(), message("@kay", "Lunch?", true), Some("@kaye".into()));
    for handle in ["@ops", "@kaye"] {
        outbox.put(Item { id: handle[1..].into(), deed: Deed::Send(message(handle, "The oven is off", false)) });
    }
    let mut state = started(&session(), &outbox);
    let report = state.take_report();
    assert_eq!(report.rows.map(|rows| rows.len()), Some(3));
    let handles = |state: &State| state.to_contacts().into_iter().map(|it| it.party.handle).collect::<Vec<_>>();
    assert_eq!(handles(&state), ["@kaye", "@ops"], "by the name they go by, whom the last is to first");
    open_feed(&mut state, &[question("a", "")]);
    assert_eq!(
        handles(&state),
        ["@kaye", "@ops", "@deployer"],
        "a server that tells none, with whom the inbox tells of"
    );
}

#[test]
fn answer_too_large_to_read_settles_what_was_sent() {
    let mut state = knowing_kay(&question("a", ""));
    let answer = Command::Answer { id: "a".into(), revision: 1, answer: Answer::Choice("yes".into()) };
    state.take_commands(vec![send("Lunch?"), answer]);
    for (path, status) in [("/@kay", "201 Created"), ("/exchanges/a/reply", "200 OK")] {
        let errand = errand(&mut state, at(0));
        assert_eq!(errand.requests[0].target.path, path);
        let head = format!("HTTP/1.1 {status}\r\n\r\n");
        let (head, _) = Head::parse(head.as_bytes()).unwrap().unwrap();
        assert!(errand.requests[0].is_done_by(&head));
        state.take_answers(errand, Ok(vec![Response::unread(&head)]), at(0));
    }
    let report = state.take_report();
    assert_eq!((report.status.unsent, report.status.posted.len(), report.status.waiting), (0, 0, 0));
    assert_eq!((report.sent.len(), report.sent[0].exchange.as_deref()), (1, None));
    show(&mut state, "a");
    let detail = opened(&mut state);
    assert!(!detail.can_answer && detail.unused.is_none() && detail.exchange.reply.is_some());
}

#[test]
fn answer_to_the_owner_is_news_until_it_is_read() {
    let mut state = paired();
    let generation = state.generation;
    let _ = state.take_events(generation, change(&asked("")), at(0));
    let report = state.take_report();
    assert!(
        !report.has_notice && report.rows.is_some_and(|rows| rows.iter().all(|row| row.id != "m1" || !row.is_unread))
    );
    let _ = state.take_events(generation, change(&answered(r#","read":false"#)), at(0));
    let report = state.take_report();
    assert!(
        report.has_notice && report.rows.is_some_and(|rows| rows.iter().any(|row| row.id == "m1" && row.is_unread))
    );
    let _ = state.take_events(generation, change(&answered(r#","read":false"#)), at(0));
    assert!(!state.take_report().has_notice, "it sounds once");
    show(&mut state, "m1");
    assert!(!opened(&mut state).is_unread);
    assert_eq!(serve(&mut state, at(0), ("200 OK", "", r#"{"read":1}"#)), "/@sam/read");
}

#[test]
fn answers_of_before_are_silent() {
    for fields in ["", r#","read":true"#, r#","read":false"#] {
        let mut state = started(&session(), &Outbox::default());
        let generation = open_feed(&mut state, &[answered(fields)]);
        assert!(!state.take_report().has_notice, "{fields}: it was there before the device looked");
        let _ = state.take_events(generation, change(&answered(fields)), at(0));
        assert!(!state.take_report().has_notice, "{fields}");
    }
}
