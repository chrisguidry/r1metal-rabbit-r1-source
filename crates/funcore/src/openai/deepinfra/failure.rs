//! A request to DeepInfra that came to nothing, and what is done about it: asked once more, asked of the default model, or given up.

use super::choices::{Chosen, Slot};
use super::is_model_gone;
use crate::codec::http::SERVER_ERROR;
use crate::openai::fault::Fault;
use crate::openai::refusal::parse_refusal_bytes;
use alloc::format;
use alloc::string::String;

/// Why a request came to nothing.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Failure {
    // The service has no model of the name asked for.
    Gone(Fault),
    // The service failed by itself, as it does now and then: the same question at once may be answered.
    Passing(Fault),
    // The same question at once would come to the same.
    Lasting(Fault),
}

impl Failure {
    /// What an answer of that status and `body` tells, which holds nothing of what was asked for.
    pub(crate) fn from_answer(status: u16, body: &[u8]) -> Failure {
        let refusal = parse_refusal_bytes(body);
        let is_gone = refusal.as_ref().is_some_and(|refusal| is_model_gone(status, refusal));
        let fault = refusal.map_or_else(
            || Fault::Temporary(format!("status {status}, nothing of what was asked for in the answer")),
            |refusal| Fault::from_refusal(Some(status), &refusal),
        );
        match status {
            _ if is_gone => Failure::Gone(fault),
            SERVER_ERROR.. => Failure::Passing(fault),
            _ => Failure::Lasting(fault),
        }
    }
}

/// True where the default can take the place of the slot's model of that name, once the service has it no more: not where it is the default itself.
pub(crate) fn has_stand_in(slot: Slot, name: &str) -> bool {
    Chosen::standard(slot).name != name
}

/// What follows a failure.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Next {
    // The same is asked again, and why.
    Again(String),
    // The model is let go of, and the same is asked of the one in its place.
    Withdraw,
    GiveUp(Fault),
}

/// The second chances of one piece of work for a slot: one for a failure in passing, and one for a model that is gone where another can take its place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Chances {
    slot: Slot,
    is_repeated: bool,
    is_withdrawn: bool,
}

impl Chances {
    /// Every chance there is, for the work of `slot`.
    pub const fn new(slot: Slot) -> Chances {
        Chances { slot, is_repeated: false, is_withdrawn: false }
    }

    /// What follows the failure of the model of that name, which takes the chance it has.
    pub fn take(&mut self, name: &str, failure: Failure) -> Next {
        match failure {
            Failure::Passing(fault) if !core::mem::replace(&mut self.is_repeated, true) => {
                Next::Again(format!("deepinfra: asked once more: {fault}"))
            }
            Failure::Gone(_) if has_stand_in(self.slot, name) && !core::mem::replace(&mut self.is_withdrawn, true) => {
                Next::Withdraw
            }
            Failure::Passing(fault) | Failure::Gone(fault) | Failure::Lasting(fault) => Next::GiveUp(fault),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFERENCE_ERROR: &[u8] = br#"{"detail":"inference error"}"#;
    const NO_MODEL: &[u8] = br#"{"error":{"code":"model_not_found","message":"No such model."}}"#;

    #[test]
    fn failures_by_their_answer() {
        assert!(matches!(Failure::from_answer(500, INFERENCE_ERROR), Failure::Passing(Fault::Temporary(_))));
        assert!(matches!(Failure::from_answer(502, b"<html>"), Failure::Passing(Fault::Temporary(_))));
        assert!(matches!(Failure::from_answer(404, NO_MODEL), Failure::Gone(Fault::Refused(_))));
        assert!(
            matches!(
                Failure::from_answer(429, br#"{"error":{"message":"Slow down."}}"#),
                Failure::Lasting(Fault::Temporary(_))
            ),
            "a service asked too often is not asked again at once"
        );
        let key = br#"{"error":{"code":"invalid_api_key","message":"Wrong key Fake0Key"}}"#;
        assert!(
            matches!(Failure::from_answer(401, key), Failure::Lasting(Fault::Refused(reason)) if !reason.contains("Fake0Key"))
        );
        assert!(matches!(Failure::from_answer(200, b"{}"), Failure::Lasting(Fault::Temporary(_))));
    }

    #[test]
    fn each_chance_taken_once() {
        let (passing, gone) = (Failure::from_answer(500, INFERENCE_ERROR), Failure::from_answer(404, NO_MODEL));
        let own = "example/Small-1";
        let mut chances = Chances::new(Slot::Voice);
        assert_eq!(
            chances.take(own, passing.clone()),
            Next::Again("deepinfra: asked once more: status 500, : inference error".into())
        );
        assert_eq!(chances.take(own, gone.clone()), Next::Withdraw, "the other's chance stands");
        assert!(matches!(chances.take(own, passing), Next::GiveUp(Fault::Temporary(_))));
        assert!(
            matches!(chances.take(own, gone.clone()), Next::GiveUp(Fault::Refused(_))),
            "nor is that one taken twice"
        );
        let standard = Chosen::standard(Slot::Voice).name;
        assert!(
            matches!(Chances::new(Slot::Voice).take(&standard, gone), Next::GiveUp(Fault::Refused(_))),
            "nothing takes the default's place"
        );
        let lasting = Failure::Lasting(Fault::Refused("no".into()));
        assert_eq!(Chances::new(Slot::Voice).take(own, lasting), Next::GiveUp(Fault::Refused("no".into())));
    }
}
