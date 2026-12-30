//! The requests the R1 makes of a transom server, and what its answers come to.

use super::exchange::{Answer, Exchange, Reply, parse_list, to_reply};
use super::message::{Contact, Message, parse_contacts};
use super::pairing::Pairing;
use super::session::Session;
use crate::base::json::{escape, is_object, text_at, unescape, value_at};
use crate::codec::http::{
    CLIENT_ERRORS, CONFLICT, FORBIDDEN, GET, Head, OK, POST, PUT, REQUEST_TIMEOUT, SUCCESSFUL, TOO_MANY_REQUESTS,
    Target, UNAUTHORIZED, USER_AGENT,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

const DELETE: &str = "DELETE";
const JSON: &str = "application/json";
const EVENTS: &str = "text/event-stream";
const PICTURES: &str = "image/webp, image/png, image/jpeg";
const SEE_OTHER: u16 = 303;
const PERMANENT_REDIRECT: u16 = 308;
// The challenge of a session that is over; a proxy before the server has one of its own.
const CHALLENGE: &str = "www-authenticate";
const REALM: &str = r#"Bearer realm="transom""#;
// The most of an answer's body that is taken, of one exchange and of a list.
const MAX_VIEW: usize = 1 << 20;
const MAX_LIST: usize = 8 << 20;
const MAX_PICTURE: usize = 256 << 10;
// Why an answer is not read to its end.
const TOO_LARGE: &str = "an answer larger than one of transom's is";
// What the R1 is called in the owner's list of devices.
const DEVICE_NAME: &str = "rabbit r1";
// The key a message is known by however often it is sent.
const MESSAGE_KEY: &str = "Idempotency-Key";
const MAX_WORD: usize = 512;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 253;
// The lists read when the feed opens and when the alarm fetches: what may wait on the owner, what goes on, and what came last.
pub(super) const LISTS: [&str; 3] =
    ["question=true&state=open&limit=100", "ongoing=true&state=open&limit=100", "limit=50"];

// An id of an exchange or a device, which goes into a request's path as it is.
pub(super) fn is_id(text: &str) -> bool {
    (1..=MAX_ID).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

// A person's name on the server, which goes into a path as well: a word, or a domain's name.
pub(super) fn is_name(text: &str) -> bool {
    text.len() <= MAX_NAME && text.split('.').all(is_id)
}

// A code, a verifier or a token: one word of printable letters, which breaks out of no header.
pub(super) fn is_plain_word(text: &str) -> bool {
    (1..=MAX_WORD).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_graphic())
}

/// A request of the server, on whatever connection, and the most of its answer's body that is taken.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: &'static str,
    pub target: Target,
    headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    most: usize,
}

// Its token, its path and its body are told by no log.
impl core::fmt::Debug for Request {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Request").field("method", &self.method).finish_non_exhaustive()
    }
}

impl Request {
    fn new(method: &'static str, server: &Target, path: String, token: Option<&str>) -> Request {
        let token = token.map(|token| ("Authorization", format!("Bearer {token}")));
        let headers = [("Accept", JSON.into()), ("User-Agent", USER_AGENT.into())].into_iter().chain(token).collect();
        Request { method, target: Target { path, ..server.clone() }, headers, body: Vec::new(), most: MAX_VIEW }
    }

    fn of(session: &Session, method: &'static str, path: String) -> Request {
        Request::new(method, &session.server, path, Some(&session.token))
    }

    fn with_body(mut self, body: String) -> Request {
        self.headers.push(("Content-Type", JSON.into()));
        self.body = body.into_bytes();
        self
    }

    fn accepting(mut self, kinds: &str) -> Request {
        self.headers.iter_mut().filter(|(name, _)| *name == "Accept").for_each(|(_, value)| *value = kinds.into());
        self
    }

    /// The headers as a request is written with them.
    pub fn headers(&self) -> Vec<(&str, &str)> {
        self.headers.iter().map(|(name, value)| (*name, value.as_str())).collect()
    }

    /// Refuses an answer's body that grew past the most taken, by its length so far.
    pub const fn check_size(&self, bytes: usize) -> Result<(), &'static str> {
        if bytes > self.most { Err(TOO_LARGE) } else { Ok(()) }
    }

    /// True where the head of an answer tells that the server did what was asked, whatever its body goes on to say.
    pub fn is_done_by(&self, head: &Head) -> bool {
        self.method != GET && SUCCESSFUL.contains(&head.status)
    }

    // Trades a pairing code for a session: the first try spends the code, whatever comes of it.
    pub(super) fn redeem(pairing: &Pairing) -> Request {
        let body = format!(r#"{{"code":"{}","verifier":"{}"}}"#, escape(&pairing.code), escape(&pairing.verifier));
        Request::new(POST, &pairing.server, "/login/app".into(), None).with_body(body)
    }

    // Asks for the owner's name, which the server tells by where it sends the asker on to.
    pub(super) fn name(session: &Session) -> Request {
        Request::of(session, GET, "/".into())
    }

    pub(super) fn sign_out(session: &Session) -> Request {
        Request::of(session, POST, "/logout".into())
    }

    pub(super) fn exchange(session: &Session, id: &str) -> Request {
        Request::of(session, GET, format!("/exchanges/{id}"))
    }

    pub(super) fn reply(session: &Session, id: &str, revision: u64, answer: &Answer) -> Request {
        let (choice, text) = match answer {
            Answer::Choice(key) => (format!("\"{}\"", escape(key)), "null".into()),
            Answer::Text(text) => ("null".into(), format!("\"{}\"", escape(text))),
        };
        Request::of(session, PUT, format!("/exchanges/{id}/reply"))
            .with_body(format!(r#"{{"choice":{choice},"text":{text},"revision":{revision}}}"#))
    }

    // Sends a message, which the server takes once under its key. One that asks has a prompt of no words: it offers no choice and says all in its text.
    pub(super) fn send(session: &Session, key: &str, message: &Message) -> Request {
        let prompt = if message.is_question { ",\"prompt\":\"\"" } else { "" };
        let mut request = Request::of(session, POST, format!("/{}", message.to.handle))
            .with_body(format!(r#"{{"body":"{}"{prompt}}}"#, escape(&message.text)));
        request.headers.push((MESSAGE_KEY, key.into()));
        request
    }

    // Reads whom the owner can write to.
    pub(super) fn contacts(session: &Session) -> Request {
        Request { most: MAX_LIST, ..Request::of(session, GET, format!("/{}/contacts", session.handle())) }
    }

    pub(super) fn end(session: &Session, id: &str) -> Request {
        Request::of(session, POST, format!("/exchanges/{id}/end"))
    }

    pub(super) fn mark_unread(session: &Session, id: &str) -> Request {
        Request::of(session, DELETE, format!("/exchanges/{id}/{}", session.handle()))
    }

    pub(super) fn mark_read<'a>(session: &Session, ids: impl Iterator<Item = &'a str>) -> Request {
        let ids: Vec<String> = ids.map(|id| format!("\"{}\"", escape(id))).collect();
        Request::of(session, POST, format!("/{}/read", session.handle()))
            .with_body(format!(r#"{{"exchanges":[{}]}}"#, ids.join(",")))
    }

    /// Follows the live feed.
    pub(super) fn feed(session: &Session) -> Request {
        Request::of(session, GET, format!("/{}/exchanges", session.handle())).accepting(EVENTS)
    }

    /// Reads the picture at an address; none where that is not the server's own, which alone is shown the session.
    pub(super) fn picture(session: &Session, address: &str) -> Option<Request> {
        let is_path = address.starts_with('/') && !address.starts_with("//");
        let address = if is_path { format!("{}{address}", session.server.to_origin()) } else { address.into() };
        let target = Target::parse(&address).filter(|target| target.is_same_server(&session.server))?;
        Some(Request { most: MAX_PICTURE, ..Request::of(session, GET, target.path).accepting(PICTURES) })
    }

    /// Reads the lists the inbox is made of.
    pub(super) fn lists(session: &Session) -> [Request; 3] {
        LISTS.map(|filter| {
            let request = Request::of(session, GET, format!("/{}/exchanges?{filter}", session.handle()));
            Request { most: MAX_LIST, ..request }
        })
    }

    /// Puts the R1 among the owner's devices, which the feed it holds open wakes.
    pub(super) fn register(session: &Session) -> Request {
        Request::of(session, PUT, format!("/{}/devices/{}", session.handle(), session.device))
            .with_body(format!(r#"{{"name":"{DEVICE_NAME}","wake":{{"connection":true}}}}"#))
    }
}

/// What a request came to. Its body is read as it comes, so that nothing waits on the state while a long list is.
#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    status: u16,
    is_over: bool,
    location: Option<String>,
    is_events: bool,
    // Its body was too large to read.
    is_unread: bool,
    body: Body,
}

// What the body of an answer holds of what the server's own ones do.
#[derive(Clone, PartialEq, Eq, Default)]
struct Body {
    // True where it is the server's own, which a proxy's page is not.
    is_document: bool,
    // True where it says why the server did not do what was asked.
    has_error: bool,
    token: Option<String>,
    list: Option<Vec<Exchange>>,
    contacts: Option<Vec<Contact>>,
    exchange: Option<Exchange>,
    reply: Option<Reply>,
}

impl Body {
    fn parse(body: &str) -> Body {
        if !is_object(body) {
            return Body::default();
        }
        Body {
            is_document: true,
            has_error: text_at(body, &["error"]).is_some(),
            token: text_at(body, &["token"]).map(unescape).filter(|token| is_plain_word(token)),
            list: parse_list(body),
            contacts: parse_contacts(body),
            exchange: Exchange::parse(body),
            reply: value_at(body, &["reply"]).and_then(to_reply),
        }
    }
}

impl core::fmt::Debug for Response {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Response").field("status", &self.status).finish_non_exhaustive()
    }
}

/// What a response says of what was asked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Verdict {
    Done,
    // The server takes the session's token no more.
    SessionOver,
    // Asking again later may come to something else.
    Later,
    // The owner may go by another name now, which the path does not name.
    Renamed,
    Conflict,
    Refused,
}

impl Response {
    pub fn new(head: &Head, body: &[u8]) -> Response {
        let challenge = head.header_values(CHALLENGE).any(|challenge| challenge.starts_with(REALM));
        Response {
            status: head.status,
            is_over: head.status == UNAUTHORIZED && challenge,
            location: head.header("location").map(String::from),
            is_events: head.header("content-type").is_some_and(|kind| kind.starts_with(EVENTS)),
            is_unread: false,
            body: Body::parse(&String::from_utf8_lossy(body)),
        }
    }

    /// An answer whose body is too large to read, by its head alone.
    pub fn unread(head: &Head) -> Response {
        Response { is_unread: true, ..Response::new(head, &[]) }
    }

    /// Reads an answer that is there whole, its head and its body, as none came over a network.
    pub fn from_bytes(bytes: &[u8]) -> Option<Response> {
        let (head, length) = Head::parse(bytes).ok()??;
        Some(Response::new(&head, &bytes[length..]))
    }

    /// The server's word on what was asked. A refusal is the server's own only as it writes its refusals: a proxy before a server that is away says something else.
    pub(super) fn verdict(&self) -> Verdict {
        let is_own = self.body.has_error;
        match self.status {
            status if SUCCESSFUL.contains(&status) => Verdict::Done,
            UNAUTHORIZED if self.is_over => Verdict::SessionOver,
            PERMANENT_REDIRECT => Verdict::Renamed,
            UNAUTHORIZED | REQUEST_TIMEOUT | TOO_MANY_REQUESTS => Verdict::Later,
            FORBIDDEN if is_own => Verdict::Renamed,
            CONFLICT if is_own => Verdict::Conflict,
            status if CLIENT_ERRORS.contains(&status) && is_own => Verdict::Refused,
            _ => Verdict::Later,
        }
    }

    /// True where the next request of the same go is worth making: nothing here says that it comes to the same.
    pub fn goes_on(&self) -> bool {
        matches!(self.verdict(), Verdict::Done | Verdict::Conflict | Verdict::Refused)
    }

    /// True for a feed that has begun: events come behind its head, where any other answer has a body to read whole.
    pub fn is_feed(&self) -> bool {
        self.is_events && self.status == OK
    }

    /// The log line of an answer that is not what was asked for, which tells nothing of what it says.
    pub fn to_log_line(&self) -> Option<String> {
        (self.verdict() != Verdict::Done).then(|| format!("transom: the server answers with status {}", self.status))
    }

    // The session's token.
    pub(super) fn token(&self) -> Option<String> {
        self.body.token.clone().filter(|_| self.status == OK)
    }

    // The owner's name, from the address the server sends the asker on to: the inbox's.
    pub(super) fn name(&self) -> Option<String> {
        self.location.as_deref().filter(|_| self.status == SEE_OTHER).and_then(name_in)
    }

    // The handle whom the request was to goes by now, empty where the server does not tell it; none where they go by the same.
    pub(super) fn moved(&self) -> Option<String> {
        let location = (self.status == PERMANENT_REDIRECT).then(|| self.location.as_deref().and_then(name_in))?;
        Some(location.map(|name| format!("@{name}")).unwrap_or_default())
    }

    /// The exchanges of a list.
    pub(super) fn into_list(self) -> Option<Vec<Exchange>> {
        self.body.list.filter(|_| self.status == OK)
    }

    // Whom the owner can write to; none of a server that does not tell.
    pub(super) fn into_contacts(self) -> Option<Vec<Contact>> {
        self.body.contacts.filter(|_| self.status == OK)
    }

    pub(super) fn exchange(&self) -> Option<Exchange> {
        self.body.exchange.clone().filter(|_| SUCCESSFUL.contains(&self.status))
    }

    // The reply that came before the one refused.
    pub(super) fn first_reply(&self) -> Option<Reply> {
        self.body.reply.clone()
    }

    pub(super) fn is_document(&self) -> bool {
        self.body.is_document
    }

    // True where the server did what was asked and its body tells nothing of it, being too large to read.
    pub(super) const fn is_unread(&self) -> bool {
        self.is_unread
    }
}

// The name an address of the server's is of.
fn name_in(location: &str) -> Option<String> {
    let path = Target::parse(location).map_or_else(|| location.to_string(), |target| target.path);
    let name = path.strip_prefix("/@")?.split(['/', '?']).next()?;
    is_name(name).then(|| name.into())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::domain::transom::message::tests::message;
    use crate::domain::transom::session::tests::session;

    pub(in super::super) fn response(status: &str, headers: &str, body: &str) -> Response {
        Response::from_bytes(format!("HTTP/1.1 {status}\r\n{headers}\r\n{body}").as_bytes()).unwrap()
    }

    fn text(request: &Request) -> (&'static str, String, &str) {
        (request.method, request.target.path.clone(), core::str::from_utf8(&request.body).unwrap())
    }

    #[test]
    fn requests_written() {
        let pairing = Pairing::parse("transom-pair:1?server=https://transom.example.com&code=c%22&verifier=v").unwrap();
        let session = session();
        let table = [
            (Request::redeem(&pairing), (POST, "/login/app", r#"{"code":"c\"","verifier":"v"}"#)),
            (Request::name(&session), (GET, "/", "")),
            (Request::sign_out(&session), (POST, "/logout", "")),
            (Request::exchange(&session, "a"), (GET, "/exchanges/a", "")),
            (
                Request::reply(&session, "a", 3, &Answer::Choice("yes".into())),
                (PUT, "/exchanges/a/reply", r#"{"choice":"yes","text":null,"revision":3}"#),
            ),
            (
                Request::reply(&session, "a", 1, &Answer::Text("a \"b\"\n".into())),
                (PUT, "/exchanges/a/reply", r#"{"choice":null,"text":"a \"b\"\n","revision":1}"#),
            ),
            (
                Request::send(&session, "k3y", &message("@kay", "Lunch \"now\"?\n", true)),
                (POST, "/@kay", "{\"body\":\"Lunch \\\"now\\\"?\\n\",\"prompt\":\"\"}"),
            ),
            (Request::send(&session, "k3y", &message("@ops", "Done.", false)), (POST, "/@ops", r#"{"body":"Done."}"#)),
            (Request::contacts(&session), (GET, "/@sam/contacts", "")),
            (Request::end(&session, "a"), (POST, "/exchanges/a/end", "")),
            (Request::mark_unread(&session, "a"), (DELETE, "/exchanges/a/@sam", "")),
            (Request::mark_read(&session, ["a", "b"].into_iter()), (POST, "/@sam/read", r#"{"exchanges":["a","b"]}"#)),
            (Request::feed(&session), (GET, "/@sam/exchanges", "")),
            (
                Request::register(&session),
                (
                    PUT,
                    "/@sam/devices/r1-07070707070707070707070707070707",
                    r#"{"name":"rabbit r1","wake":{"connection":true}}"#,
                ),
            ),
        ];
        for (request, (method, path, body)) in table {
            assert_eq!(text(&request), (method, path.to_string(), body));
        }
        assert_eq!(
            Request::lists(&session).map(|request| request.target.path),
            [
                "/@sam/exchanges?question=true&state=open&limit=100",
                "/@sam/exchanges?ongoing=true&state=open&limit=100",
                "/@sam/exchanges?limit=50"
            ]
        );
    }

    #[test]
    fn request_headers() {
        let session = session();
        let feed = Request::feed(&session);
        assert_eq!(
            feed.headers(),
            [("Accept", EVENTS), ("User-Agent", USER_AGENT), ("Authorization", "Bearer transom_t0ken")],
            "one Accept alone"
        );
        let reply = Request::reply(&session, "a", 1, &Answer::Choice("b".into()));
        assert!(reply.headers().contains(&("Accept", JSON)) && reply.headers().contains(&("Content-Type", JSON)));
        let sent = Request::send(&session, "k3y", &message("@kay", "Lunch?", true));
        assert!(sent.headers().contains(&("Idempotency-Key", "k3y")));
        let pairing = Pairing::parse("transom-pair:1?server=https://transom.example.com&code=c&verifier=v").unwrap();
        assert!(!Request::redeem(&pairing).headers().iter().any(|(name, _)| *name == "Authorization"));
        assert_eq!(format!("{feed:?}"), "Request { method: \"GET\", .. }", "its token and its path are not told");
        assert_eq!((feed.check_size(MAX_VIEW), feed.check_size(MAX_VIEW + 1)), (Ok(()), Err(TOO_LARGE)));
    }

    #[test]
    fn verdicts() {
        let own = r#"{"error":"no","code":"x"}"#;
        let challenge = "WWW-Authenticate: Bearer realm=\"transom\", error=\"invalid_token\"\r\n";
        let table = [
            ("200 OK", "", "", Verdict::Done),
            ("201 Created", "", "", Verdict::Done),
            ("204 No Content", "", "", Verdict::Done),
            ("401 Unauthorized", challenge, own, Verdict::SessionOver),
            ("401 Unauthorized", "WWW-Authenticate: Bearer realm=\"proxy\"\r\n", own, Verdict::Later),
            ("401 Unauthorized", "", own, Verdict::Later),
            ("403 Forbidden", challenge, own, Verdict::Renamed),
            ("403 Forbidden", "", "<html>", Verdict::Later),
            ("308 Permanent Redirect", "Location: /@new\r\n", "", Verdict::Renamed),
            ("302 Found", "Location: /login\r\n", "", Verdict::Later),
            ("408 Request Timeout", "", own, Verdict::Later),
            ("429 Too Many Requests", "", own, Verdict::Later),
            ("500 Internal Server Error", "", own, Verdict::Later),
            ("503 Service Unavailable", "", own, Verdict::Later),
            ("409 Conflict", "", own, Verdict::Conflict),
            ("400 Bad Request", "", own, Verdict::Refused),
            ("404 Not Found", "", own, Verdict::Refused),
            ("410 Gone", "", own, Verdict::Refused),
            ("404 Not Found", "", "404 page not found", Verdict::Later),
        ];
        for (status, headers, body, verdict) in table {
            let response = response(status, headers, body);
            assert_eq!(response.verdict(), verdict, "{status} {headers} {body}");
            let is_told = matches!(verdict, Verdict::Done | Verdict::Conflict | Verdict::Refused);
            assert_eq!(response.goes_on(), is_told, "{status}");
        }
    }

    #[test]
    fn answers_read() {
        assert_eq!(response("200 OK", "", r#"{"token":"transom_a"}"#).token().as_deref(), Some("transom_a"));
        for body in [r#"{"token":"a b"}"#, r#"{"token":""}"#, r#"{"token":7}"#, "transom_a"] {
            assert_eq!(response("200 OK", "", body).token(), None, "{body}");
        }
        let named = |location: &str| response("303 See Other", &format!("Location: {location}\r\n"), "").name();
        assert_eq!(named("/@sam/exchanges").as_deref(), Some("sam"));
        assert_eq!(named("https://transom.example.com/@sam/exchanges").as_deref(), Some("sam"));
        assert_eq!((named("/login"), named("/@/x"), named("/@a%2F/x")), (None, None, None));
        assert_eq!(response("200 OK", "Location: /@sam/exchanges\r\n", "").name(), None);
        assert_eq!(response("200 OK", "", r#"{"exchanges":[{"id":"a"}]}"#).into_list().map(|list| list.len()), Some(1));
        let lost = response("409 Conflict", "", r#"{"error":"no","reply":{"by":"@alex","choice":"yes"}}"#);
        assert_eq!(lost.first_reply().map(|reply| reply.by.handle), Some("@alex".into()));
        assert_eq!(response("409 Conflict", "", r#"{"error":"no"}"#).first_reply(), None);
        assert!(response("201 Created", "", r#"{"id":"a"}"#).exchange().is_some(), "one that was just made");
        let people = response("200 OK", "", r#"{"contacts":[{"name":"kay"}]}"#).into_contacts();
        assert_eq!(people.map(|people| people.len()), Some(1));
        assert_eq!(response("404 Not Found", "", r#"{"error":"no such path"}"#).into_contacts(), None);
    }

    #[test]
    fn feed_begun() {
        let events = "Content-Type: text/event-stream\r\n";
        assert!(response("200 OK", events, "").is_feed());
        assert!(!response("200 OK", "Content-Type: application/json\r\n", "{}").is_feed());
        assert!(!response("503 Service Unavailable", events, "").is_feed());
        assert_eq!(response("200 OK", "", "").to_log_line(), None);
        assert_eq!(
            response("404 Not Found", "", r#"{"error":"no exchange secret"}"#).to_log_line().as_deref(),
            Some("transom: the server answers with status 404")
        );
        assert_eq!(format!("{:?}", response("200 OK", "", "secret")), "Response { status: 200, .. }");
    }
}
