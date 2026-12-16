use super::message::{ANSWERS, CLASS_IN, FLAGS_AT, QR, TYPE_PTR, add_name, count, is_name, record_at, skip_questions};
use crate::base::bytes::be16;
use alloc::vec::Vec;
use core::net::Ipv4Addr;
use core::time::Duration;

/// The group Multicast DNS is asked and answered in over IPv4 (RFC 6762, 3).
pub const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// Its port.
pub const PORT: u16 = 5353;
/// How long the answers to a question are waited for: the shorter end of the two or three seconds a one-shot question is given (RFC 6762, 5.1), past the 120 ms a responder may hold back its answer of a record many share (6).
pub const WAIT: Duration = Duration::from_secs(2);
// The top bit of a question's class: an answer by unicast is asked for (RFC 6762, 5.4).
const UNICAST_RESPONSE: u16 = 0x8000;

// The question for the instances of a service on the link, the service's name and its `local` domain, as one that asks once from the port of Multicast DNS; none for what is no name.
pub(crate) fn to_service_question(service: &str) -> Option<Vec<u8>> {
    // Number nought, no flags, one question, no records.
    let mut message = alloc::vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    add_name(&mut message, service)?;
    message.extend(TYPE_PTR.to_be_bytes());
    message.extend((CLASS_IN | UNICAST_RESPONSE).to_be_bytes());
    Some(message)
}

// True for an answer that tells an instance of the service: an answer among whose records one points from the service's name to an instance.
pub(crate) fn is_service_answer(message: &[u8], service: &str) -> bool {
    let (Some(flags), Some(answers)) = (be16(message, FLAGS_AT), count(message, ANSWERS)) else {
        return false;
    };
    let Some(mut at) = skip_questions(message).filter(|_| flags & QR != 0) else {
        return false;
    };
    for _ in 0..answers {
        let Some(record) = record_at(message, at) else {
            return false;
        };
        if record.kind == TYPE_PTR && is_name(message, at, service) {
            return true;
        }
        at = record.end;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::message::HEAD;
    use super::*;

    const SERVICE: &str = "_hue._tcp.local";
    // The instance a pointer leads to: its own label, then a pointer back to the service's name.
    const INSTANCE: &[u8] = b"\x11Hue Bridge 4A1B2C\xC0\x0C";

    // An answer as a responder sends one: no question, and the pointer from the service to its instance.
    fn answer(flags: u16, kind: u16) -> Vec<u8> {
        let mut message = alloc::vec![0, 0];
        message.extend(flags.to_be_bytes());
        message.extend([0, 0, 0, 1, 0, 0, 0, 0]);
        add_name(&mut message, SERVICE).unwrap();
        message.extend(kind.to_be_bytes());
        message.extend(CLASS_IN.to_be_bytes());
        message.extend(120u32.to_be_bytes());
        message.extend((INSTANCE.len() as u16).to_be_bytes());
        message.extend(INSTANCE);
        message
    }

    #[test]
    fn service_question() {
        let question = to_service_question(SERVICE).unwrap();
        assert_eq!(question[..HEAD], [0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0], "number nought, no flags, one question");
        assert_eq!(
            &question[HEAD..],
            b"\x04_hue\x04_tcp\x05local\x00\x00\x0C\x80\x01",
            "the service by its labels, a pointer's kind, of the internet, an answer by unicast asked for"
        );
        assert_eq!(to_service_question("a..b"), None);
    }

    #[test]
    fn service_answers() {
        assert!(is_service_answer(&answer(0x8400, TYPE_PTR), SERVICE), "a responder's answer, with authority");
        assert!(
            is_service_answer(&answer(0x8400, TYPE_PTR), "_HUE._tcp.local."),
            "a name whatever its case, the root written or not"
        );
        assert!(!is_service_answer(&answer(0x0000, TYPE_PTR), SERVICE), "a question is no answer");
        assert!(!is_service_answer(&answer(0x8400, 16), SERVICE), "a record of text is no pointer");
        assert!(!is_service_answer(&answer(0x8400, TYPE_PTR), "_hap._tcp.local"), "another service's");
        let mut echoed = to_service_question(SERVICE).unwrap();
        echoed[2] = 0x84;
        echoed[7] = 1;
        echoed.extend([0xC0, 12, 0, 12, 0, 1, 0, 0, 0, 10, 0, 2, 0xC0, 12]);
        assert!(
            is_service_answer(&echoed, SERVICE),
            "an answer that repeats the question names the service by a pointer"
        );
        let full = answer(0x8400, TYPE_PTR);
        for length in 0..full.len() - INSTANCE.len() {
            assert!(!is_service_answer(&full[..length], SERVICE), "{length} bytes: no whole head of a record");
        }
        let mut round = full.clone();
        round[HEAD..HEAD + 2].copy_from_slice(&[0xC0, HEAD as u8]);
        assert!(!is_service_answer(&round, SERVICE), "a pointer to itself leads nowhere");
    }
}
