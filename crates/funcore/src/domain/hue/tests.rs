use super::lights::samples::ANSWERS;
use super::*;
use alloc::vec;

const ID: &str = "001788fffe4a1b2c";
const KEPT: &str = "id 001788fffe4a1b2c\naddress 192.0.2.20\nkey a4e08834-0893\n";

fn address(last: u8) -> IpAddr {
    IpAddr::from([192, 0, 2, last])
}

fn answered(body: &str) -> Option<Outcome> {
    Some(Outcome::Answered { status: OK, body: body.into(), is_reusable: true })
}

fn reach(last: u8) -> Step {
    Step::Reach(address(last), Errand::target(address(last), "/"))
}

#[test]
fn bridge_file_round_trip() {
    let bridge = Bridge::parse(KEPT).expect("a bridge");
    assert_eq!(bridge.to_text(), KEPT);
    assert_eq!(
        alloc::format!("{bridge:?}"),
        "Bridge { id: \"001788fffe4a1b2c\", address: 192.0.2.20 }",
        "the key is told by no log"
    );
    for broken in
        ["", "id x\naddress 192.0.2.20\n", "id x\naddress nowhere\nkey k\n", "id \naddress 192.0.2.20\nkey k\n"]
    {
        assert_eq!(Bridge::parse(broken), None, "{broken:?}");
    }
    assert!(
        bridge.is_named(Some("001788FFFE4A1B2C"))
            && !bridge.is_named(Some("001788fffe000000"))
            && !bridge.is_named(None),
        "its certificate names it whatever the case"
    );
}

#[test]
fn calls_read() {
    assert_eq!(parse_call("pair_hue", r#"{"address":null}"#), Some(Call::Pair(None)));
    assert_eq!(parse_call("pair_hue", r#"{"address":" 192.0.2.20 "}"#), Some(Call::Pair(Some(address(20)))));
    assert_eq!(parse_call("pair_hue", r#"{"address":"the hall"}"#), None, "what is no address is no call");
    assert_eq!(
        (parse_call("unpair_hue", "{}"), parse_call("read_lights", "{}")),
        (Some(Call::Unpair), Some(Call::Read))
    );
    assert_eq!(
        parse_call(
            "set_lights",
            r##"{"target":" Living room ","on":true,"brightness":40,"color":"#FF8800","kelvin":null,"scene":null}"##
        ),
        Some(Call::Set(Change {
            target: "Living room".into(),
            is_on: Some(true),
            brightness: Some(40),
            colour: Some("#FF8800".into()),
            ..Change::default()
        }))
    );
    assert_eq!(
        parse_call(
            "set_lights",
            r#"{"target":" ","on":true,"brightness":null,"color":null,"kelvin":null,"scene":null}"#
        ),
        None,
        "nothing named is no call"
    );
    assert_eq!(parse_call("set_hue", "{}"), None);
    let names: Vec<&str> = FUNCTIONS.iter().filter_map(|function| text_at(function, &["name"])).collect();
    assert_eq!(names, ["pair_hue", "unpair_hue", "read_lights", "set_lights"], "each declaration reads as JSON");
}

#[test]
fn pairing_steps() {
    let mut errand = Errand::new(Call::Pair(None), None);
    assert!(matches!(errand.next(None), Step::Find(question) if question.ends_with(b"\x05local\x00\x00\x0C\x80\x01")));
    let reached = errand.next(Some(Outcome::Found(vec![address(20), address(20)])));
    assert_eq!(reached, reach(20), "one bridge, however often it answered");
    let Step::Ask(request) = errand.next(Some(Outcome::Reached(Some(ID.into())))) else { panic!("no pairing asked") };
    assert_eq!(
        (request.method, request.target.path.as_str(), request.body.as_slice(), request.headers()),
        (POST, "/api", &b"{\"devicetype\":\"r1metal#r1\"}"[..], vec![CONTENT_TYPE]),
        "the pairing carries no key"
    );
    assert_eq!(
        errand.next(answered(r#"[{"success":{"username":"a4e08834-0893"}}]"#)),
        Step::Keep { text: KEPT.into(), line: "hue: paired with the bridge 001788fffe4a1b2c at 192.0.2.20".into() }
    );
    assert_eq!(
        errand.next(Some(Outcome::Done)),
        Step::Answer("Paired with the Hue bridge 001788fffe4a1b2c at 192.0.2.20.".into())
    );

    let mut pressed = Errand::new(Call::Pair(Some(address(9))), Some(KEPT));
    assert_eq!(pressed.next(None), reach(9), "an address given is not sought");
    assert!(matches!(pressed.next(Some(Outcome::Reached(Some(ID.into())))), Step::Ask(_)));
    assert_eq!(
        pressed.next(answered(r#"[{"error":{"type":101,"address":"","description":"link button not pressed"}}]"#)),
        Step::Answer(PRESS.into())
    );

    let found = |senders| {
        let mut errand = Errand::new(Call::Pair(None), None);
        errand.next(None);
        errand.next(Some(Outcome::Found(senders)))
    };
    assert_eq!(
        found(vec![address(20), address(21)]),
        Step::Answer("Several Hue bridges answered, at 192.0.2.20, 192.0.2.21: ask the user which, by the address the Hue app shows, and call pair_hue with it.".into())
    );
    assert_eq!(found(Vec::new()), Step::Answer(NONE_FOUND.into()));
    let mut stranger = Errand::new(Call::Pair(Some(address(9))), None);
    stranger.next(None);
    assert_eq!(
        stranger.next(Some(Outcome::Reached(None))),
        Step::Answer("What answered at 192.0.2.9 is no Hue bridge.".into()),
        "a certificate no root of Signify's holds names nothing"
    );
}

#[test]
fn unpairing_steps() {
    assert_eq!(Errand::new(Call::Unpair, None).next(None), Step::Answer(NONE_TO_FORGET.into()));
    let mut errand = Errand::new(Call::Unpair, Some(KEPT));
    assert_eq!(errand.next(None), Step::Forget(UNPAIRED_LINE));
    assert_eq!(errand.next(Some(Outcome::Done)), Step::Answer(UNPAIRED.into()));
    assert_eq!(Errand::new(Call::Read, None).next(None), Step::Answer(NOT_PAIRED.into()), "nothing to read unpaired");
}

#[test]
fn reading_steps() {
    let mut errand = Errand::new(Call::Read, Some(KEPT));
    assert_eq!(errand.next(None), reach(20));
    let mut outcome = Some(Outcome::Reached(Some(ID.to_ascii_uppercase())));
    for (kind, body) in ANSWERS {
        let Step::Ask(request) = errand.next(outcome.take()) else { panic!("no read of {kind:?}") };
        assert_eq!(
            (request.method, request.target.path.clone(), request.headers()),
            (GET, alloc::format!("/clip/v2/resource/{}", kind.to_path()), vec![(KEY_HEADER, "a4e08834-0893")]),
            "each kind over one connection, under the key"
        );
        outcome = answered(body);
    }
    assert!(matches!(errand.next(outcome), Step::Answer(readout) if readout.starts_with("Rooms:\n- Living room: on")));
    let mut setting =
        Errand::new(Call::Set(Change { target: "Desk".into(), is_on: Some(false), ..Change::default() }), Some(KEPT));
    setting.next(None);
    let mut outcome = Some(Outcome::Reached(Some(ID.into())));
    for (_, body) in &ANSWERS[..4] {
        assert!(matches!(setting.next(outcome.take()), Step::Ask(request) if request.method == GET), "no scenes read");
        outcome = answered(body);
    }
    let Step::Ask(request) = setting.next(outcome) else { panic!("no change asked") };
    assert_eq!(
        (request.method, request.target.path.as_str(), request.body.as_slice()),
        (PUT, "/clip/v2/resource/light/l2", &b"{\"on\":{\"on\":false}}"[..])
    );
    assert_eq!(
        setting.next(answered("{\"errors\":[],\"data\":[]}")),
        Step::Answer("Done: the light Desk is set.".into())
    );
}

#[test]
fn moved_and_refused() {
    let mut errand = Errand::new(Call::Read, Some(KEPT));
    errand.next(None);
    assert!(
        matches!(errand.next(Some(Outcome::Failed("no route".into()))), Step::Find(_)),
        "sought where it does not answer"
    );
    assert_eq!(
        errand.next(Some(Outcome::Found(vec![address(20), address(30), address(31)]))),
        reach(30),
        "where it did not answer is not tried again"
    );
    assert_eq!(
        errand.next(Some(Outcome::Reached(Some("001788fffe000000".into())))),
        reach(31),
        "another bridge is passed over"
    );
    assert_eq!(
        errand.next(Some(Outcome::Reached(Some(ID.into())))),
        Step::Keep {
            text: "id 001788fffe4a1b2c\naddress 192.0.2.31\nkey a4e08834-0893\n".into(),
            line: "hue: the bridge 001788fffe4a1b2c answers at 192.0.2.31 now".into()
        }
    );
    let Step::Ask(request) = errand.next(Some(Outcome::Done)) else { panic!("no read") };
    assert_eq!(request.target.host, "192.0.2.31");
    let closed = Some(Outcome::Answered { status: OK, body: ANSWERS[0].1.into(), is_reusable: false });
    assert_eq!(errand.next(closed), reach(31), "a connection the bridge closes is made anew");
    assert!(matches!(errand.next(Some(Outcome::Reached(Some(ID.into())))), Step::Ask(_)));
    let refused = Some(Outcome::Answered { status: FORBIDDEN, body: Vec::new(), is_reusable: true });
    assert_eq!(errand.next(refused), Step::Answer(KEY_REFUSED.into()));

    let mut lost = Errand::new(Call::Read, Some(KEPT));
    lost.next(None);
    lost.next(Some(Outcome::Failed("no route".into())));
    assert_eq!(
        lost.next(Some(Outcome::Found(Vec::new()))),
        Step::Answer("The paired Hue bridge did not answer at 192.0.2.20, nor was it found on the device's network: the device reaches it over the WiFi the bridge is on alone.".into())
    );
}

#[test]
fn certificate_names() {
    assert_eq!(ROOTS.map(crate::net::tls::common_name), [Some("root-bridge"), Some("Hue Root CA 01")]);
}

#[test]
fn bridge_answers_on_the_link() {
    let mut answer = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    answer.extend(b"\x04_hue\x04_tcp\x05local\x00\x00\x0C\x00\x01\x00\x00\x00\x78\x00\x02\xC0\x0C");
    assert!(is_answer(&answer));
    answer[14] = b'H';
    assert!(is_answer(&answer), "whatever its case");
    answer[15] = b'a';
    assert!(!is_answer(&answer), "another service's");
}

#[test]
fn refusals_told() {
    assert_eq!(
        to_refusal(429, r#"{"errors":[{"description":"too many requests"}],"data":[]}"#),
        "The bridge refused it: too many requests (status 429)."
    );
    assert_eq!(
        to_refusal(OK, r#"[{"error":{"type":7,"address":"/","description":"invalid value"}}]"#),
        "The bridge refused it: invalid value (status 200)."
    );
    assert_eq!(to_refusal(503, "<html>"), "The bridge refused it with status 503.");
}
