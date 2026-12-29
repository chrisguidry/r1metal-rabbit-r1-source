//! The requests the R1 makes of a transom server, and what its answers come to.

use super::exchange::{Answer, Exchange, Reply, parse_list, to_reply};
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
const SEE_OTHER: u16 = 303;
const PERMANENT_REDIRECT: u16 = 308;
// The challenge of a session that is over; a proxy before the server has one of its own.
const CHALLENGE: &str = "www-authenticate";
const REALM: &str = r#"Bearer realm="transom""#;
// The most of an answer's body that is taken, of one exchange and of a list.
const MAX_VIEW: usize = 1 << 20;
const MAX_LIST: usize = 8 << 20;
// Why an answer is not read to its end.
const TOO_LARGE: &str = "an answer larger than one of transom's is";
// What the R1 is called in the owner's list of devices.
const DEVICE_NAME: &str = "rabbit r1";
const MAX_WORD: usize = 512;
const MAX_ID: usize = 64;
// The lists read when the feed opens and when the alarm fetches: what may wait on the owner, what goes on, and what came last.
pub(super) const LISTS: [&str; 3] =
    ["question=true&state=open&limit=100", "ongoing=true&state=open&limit=100", "limit=50"];

// An id of an exchange or a device, which goes into a request's path as it is.
pub(super) fn is_id(text: &str) -> bool {
    (1..=MAX_ID).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

// A person's name on the server, which goes into a path as well.
pub(super) fn is_name(text: &str) -> bool {
    is_id(text)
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

    /// The headers as a request is written with them.
    pub fn headers(&self) -> Vec<(&str, &str)> {
        self.headers.iter().map(|(name, value)| (*name, value.as_str())).collect()
    }

    /// Refuses an answer's body that grew past the most taken, by its length so far.
    pub const fn check_size(&self, bytes: usize) -> Result<(), &'static str> {
        if bytes > self.most { Err(TOO_LARGE) } else { Ok(()) }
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
        let mut request = Request::of(session, GET, format!("/{}/exchanges", session.handle()));
        for (name, value) in &mut request.headers {
            if *name == "Accept" {
                *value = EVENTS.into();
            }
        }
        request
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

/// What a request came to.
#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    status: u16,
    is_over: bool,
    location: Option<String>,
    is_events: bool,
    body: String,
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
            body: String::from_utf8_lossy(body).into_owned(),
        }
    }

    /// The server's word on what was asked. A refusal is the server's own only as it writes its refusals: a proxy before a server that is away says something else.
    pub(super) fn verdict(&self) -> Verdict {
        let is_own = || is_object(&self.body) && text_at(&self.body, &["error"]).is_some();
        match self.status {
            status if SUCCESSFUL.contains(&status) => Verdict::Done,
            UNAUTHORIZED if self.is_over => Verdict::SessionOver,
            PERMANENT_REDIRECT => Verdict::Renamed,
            UNAUTHORIZED | REQUEST_TIMEOUT | TOO_MANY_REQUESTS => Verdict::Later,
            FORBIDDEN if is_own() => Verdict::Renamed,
            CONFLICT if is_own() => Verdict::Conflict,
            status if CLIENT_ERRORS.contains(&status) && is_own() => Verdict::Refused,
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
        let token = Some(&self.body).filter(|body| self.status == OK && is_object(body))?;
        text_at(token, &["token"]).map(unescape).filter(|token| is_plain_word(token))
    }

    // The owner's name, from the address the server sends the asker on to: the inbox's.
    pub(super) fn name(&self) -> Option<String> {
        let location = self.location.as_deref().filter(|_| self.status == SEE_OTHER)?;
        let path = Target::parse(location).map_or_else(|| location.to_string(), |target| target.path);
        let name = path.strip_prefix("/@")?.split(['/', '?']).next()?;
        is_name(name).then(|| name.into())
    }

    /// The exchanges of a list.
    pub(super) fn list(&self) -> Option<Vec<Exchange>> {
        parse_list(&self.body).filter(|_| self.status == OK)
    }

    pub(super) fn exchange(&self) -> Option<Exchange> {
        Exchange::parse(&self.body).filter(|_| self.status == OK)
    }

    // The reply that came before the one refused.
    pub(super) fn first_reply(&self) -> Option<Reply> {
        Some(&self.body).filter(|body| is_object(body)).and_then(|body| value_at(body, &["reply"])).and_then(to_reply)
    }

    // True where the body is the server's own, which a proxy's page is not.
    pub(super) fn is_document(&self) -> bool {
        is_object(&self.body)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::domain::transom::session::tests::session;

    pub(in super::super) fn response(status: &str, headers: &str, body: &str) -> Response {
        let head = format!("HTTP/1.1 {status}\r\n{headers}\r\n");
        let (head, _) = Head::parse(head.as_bytes()).unwrap().unwrap();
        Response::new(&head, body.as_bytes())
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
        assert_eq!(response("200 OK", "", r#"{"exchanges":[{"id":"a"}]}"#).list().map(|list| list.len()), Some(1));
        let lost = response("409 Conflict", "", r#"{"error":"no","reply":{"by":"@alex","choice":"yes"}}"#);
        assert_eq!(lost.first_reply().map(|reply| reply.by.handle), Some("@alex".into()));
        assert_eq!(response("409 Conflict", "", r#"{"error":"no"}"#).first_reply(), None);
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
