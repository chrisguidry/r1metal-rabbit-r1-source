//! The session the R1 has with a transom server, as its file keeps it.

use super::pairing::to_server;
use super::screens::Account;
use super::service::{is_id, is_name, is_plain_word};
use crate::base::code::hex;
use crate::base::json::{escape, is_object, text_at, unescape, value_at};
use crate::codec::http::{SCHEME, Target};
use alloc::format;
use alloc::string::String;

/// The bytes a device's id is made of.
pub(super) const DEVICE_BYTES: usize = 16;

/// A sign-in to one server as one person.
#[derive(Clone, PartialEq, Eq)]
pub struct Session {
    // The server, at its root.
    pub(super) server: Target,
    // What every request says who it is of by.
    pub(super) token: String,
    // The owner's name there, without its `@`; none until the server told it.
    pub(super) name: Option<String>,
    // The id the R1 registers under, made anew for each pairing: what is queued for one session is never sent in another.
    pub(super) device: String,
    // True once the server holds the device, which the session's life hangs on.
    pub(super) is_registered: bool,
}

// The token signs in as the owner, and the server and the name tell who they are.
impl core::fmt::Debug for Session {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Session").field("is_named", &self.name.is_some()).finish_non_exhaustive()
    }
}

impl Session {
    pub(super) fn new(server: Target, token: String, device: [u8; DEVICE_BYTES]) -> Session {
        Session { server, token, name: None, device: format!("r1-{}", hex(&device)), is_registered: false }
    }

    pub(super) fn parse(text: &str) -> Option<Session> {
        if !is_object(text) {
            return None;
        }
        let field = |name: &str| text_at(text, &[name]).map(unescape);
        let server = field("server").and_then(|address| to_server(&address))?;
        let token = field("token").filter(|token| is_plain_word(token))?;
        let device = field("device").filter(|device| is_id(device))?;
        let is_registered = value_at(text, &["registered"]) == Some("true");
        Some(Session { server, token, name: field("name").filter(|name| is_name(name)), device, is_registered })
    }

    pub(super) fn to_text(&self) -> String {
        let name = self.name.as_ref().map(|name| format!(r#","name":"{}""#, escape(name))).unwrap_or_default();
        let (server, token, device) = (escape(&self.server.to_origin()), escape(&self.token), escape(&self.device));
        let is_registered = self.is_registered;
        format!(r#"{{"server":"{server}","token":"{token}","device":"{device}"{name},"registered":{is_registered}}}"#)
    }

    pub(super) const fn is_paired(&self) -> bool {
        self.name.is_some() && self.is_registered
    }

    // The owner's name as paths and exchanges write it.
    pub(super) fn handle(&self) -> String {
        format!("@{}", self.name.as_deref().unwrap_or_default())
    }

    // None until the server has told the owner's name and holds the device: before that it ends the session by itself.
    pub(super) fn to_account(&self) -> Option<Account> {
        let host = self.server.to_origin().trim_start_matches(SCHEME).into();
        self.is_paired().then(|| Account { host, handle: self.handle() })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in super::super) fn session() -> Session {
        let session =
            Session::new(to_server("https://transom.example.com").unwrap(), "transom_t0ken".into(), [7; DEVICE_BYTES]);
        Session { name: Some("sam".into()), is_registered: true, ..session }
    }

    #[test]
    fn session_reads_back() {
        for session in [session(), Session { name: None, is_registered: false, ..session() }] {
            assert_eq!(Session::parse(&session.to_text()), Some(session));
        }
        assert_eq!(session().device, "r1-07070707070707070707070707070707");
    }

    #[test]
    fn unreadable_session_is_none() {
        let text = session().to_text();
        assert_eq!((Session::parse(""), Session::parse(&text[..text.len() - 1])), (None, None), "a file cut short");
        for (field, other) in [("transom_t0ken", "a\\nb"), ("https:", "http:"), ("r1-07", "r1/07"), ("server", "x")] {
            assert_eq!(Session::parse(&text.replacen(field, other, 1)), None, "{other}");
        }
    }

    #[test]
    fn account_for_the_screens() {
        let account = session().to_account().unwrap();
        assert_eq!((account.host.as_str(), account.handle.as_str()), ("transom.example.com", "@sam"));
        assert_eq!(format!("{account:?}"), "Account { .. }");
        assert_eq!(Session { name: None, ..session() }.to_account(), None);
        assert_eq!(Session { is_registered: false, ..session() }.to_account(), None, "the server may end it yet");
    }

    #[test]
    fn debug_hides_session() {
        assert_eq!(format!("{:?}", session()), "Session { is_named: true, .. }");
    }
}
