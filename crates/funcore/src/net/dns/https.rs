// DNS over HTTPS (RFC 8484): a question as a request, and what its answer is held to.

use super::RESOLVER_NAME;
use crate::base::code::base64url;
use crate::codec::http::{GET, PORT, SUCCESSFUL, Target, write_request};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const PATH: &str = "/dns-query?dns=";
const MEDIA_TYPE: &str = "application/dns-message";
// The longest DNS message: a stream tells its length in two bytes (RFC 1035, 4.2.2).
const MESSAGE_BYTES: usize = u16::MAX as usize;
const TOO_LONG: &str = "the resolver's answer is longer than a DNS message";

// A GET may go behind another before that one's answer comes (RFC 9112, 9.3.2), so the questions of an asking travel together.
pub(super) fn to_request(question: &[u8]) -> Option<Vec<u8>> {
    let path = format!("{PATH}{}", base64url(question));
    let target = Target { host: RESOLVER_NAME.into(), port: PORT, path };
    write_request(GET, &target, &[("Accept", MEDIA_TYPE)], &[])
}

/// Why an answer of that status carries no DNS message: only a successful one does (RFC 8484, 4.2.1).
pub fn check_status(status: u16) -> Result<(), String> {
    if SUCCESSFUL.contains(&status) { Ok(()) } else { Err(format!("the resolver answered {status} over HTTPS")) }
}

/// Why a body of that many bytes is no DNS message.
pub const fn check_size(bytes: usize) -> Result<(), &'static str> {
    if bytes > MESSAGE_BYTES { Err(TOO_LONG) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::super::message::{TYPE_A, question};
    use super::*;
    use crate::base::code::unbase64_unpadded;

    #[test]
    fn question_as_get() {
        let message = question(0, "example.org", TYPE_A).unwrap();
        let request = String::from_utf8(to_request(&message).unwrap()).unwrap();
        let (line, headers) = request.split_once("\r\n").unwrap();
        assert_eq!(
            headers, "Host: one.one.one.one\r\nAccept: application/dns-message\r\n\r\n",
            "asked of the name the certificate is for, with nothing behind its head"
        );
        let coded = line.strip_prefix("GET /dns-query?dns=").and_then(|rest| rest.strip_suffix(" HTTP/1.1")).unwrap();
        assert!(!coded.contains(['+', '/', '=']), "in the alphabet of URLs, unpadded: {coded}");
        assert_eq!(
            unbase64_unpadded(&coded.replace('-', "+").replace('_', "/")),
            Some(message),
            "the question's message whole, padded to its block as on a stream"
        );
    }

    #[test]
    fn answer_checks() {
        assert_eq!([check_status(200), check_status(204)], [Ok(()), Ok(())]);
        assert_eq!(
            [check_status(403), check_status(503)].map(|result| result.err()),
            [Some("the resolver answered 403 over HTTPS".into()), Some("the resolver answered 503 over HTTPS".into())],
            "an answer that failed carries none"
        );
        assert_eq!(
            (check_size(0), check_size(65535), check_size(65536)),
            (Ok(()), Ok(()), Err(TOO_LONG)),
            "as long as the longest message, and no longer"
        );
    }
}
