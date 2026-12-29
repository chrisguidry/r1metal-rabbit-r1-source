//! DeepInfra's services, asked in OpenAI's formats: their addresses, and what is their own.

pub mod catalog;
pub mod choices;
pub mod failure;
pub mod heard;
pub mod image;
pub mod names;
pub mod price;
pub mod speech;
pub mod text;
pub mod transcript;
pub mod turn;

use super::refusal::Refusal;
use crate::codec::http::NOT_FOUND;

pub(super) const HOST: &str = "api.deepinfra.com";
/// Where a key proves itself: with no key, too, the list of the models comes.
pub(super) const ADDRESS_CHECK: &str = "https://api.deepinfra.com/v1/models";
/// Where the conversation and everything written is asked for.
pub const ADDRESS_RESPONSES: &str = "https://api.deepinfra.com/v1/responses";
pub const ADDRESS_TRANSCRIPTIONS: &str = "https://api.deepinfra.com/v1/audio/transcriptions";
/// Where a picture is drawn of words alone.
const ADDRESS_DRAWINGS: &str = "https://api.deepinfra.com/v1/images/generations";
/// Where a photo is redrawn.
const ADDRESS_REDRAWINGS: &str = "https://api.deepinfra.com/v1/images/edits";
pub const ADDRESS_SPEECH: &str = "https://api.deepinfra.com/v1/audio/speech";
/// The public list of the models and their prices, which takes no key.
pub const ADDRESS_CATALOG: &str = "https://api.deepinfra.com/models/list";
const NO_MODEL_CODE: &str = "model_not_found";

/// True where the service has no model of the name asked for.
pub fn is_model_gone(status: u16, refusal: &Refusal) -> bool {
    status == NOT_FOUND && refusal.code == NO_MODEL_CODE
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::http::Target;

    #[test]
    fn model_not_found_is_gone() {
        let refusal = |code: &str| Refusal { code: code.into(), message: "x".into() };
        assert!(is_model_gone(404, &refusal("model_not_found")));
        assert!(!is_model_gone(404, &refusal("")), "an address that is none");
        assert!(!is_model_gone(400, &refusal("model_not_found")));
    }

    #[test]
    fn every_address_at_its_host() {
        for address in [
            ADDRESS_CHECK,
            ADDRESS_RESPONSES,
            ADDRESS_TRANSCRIPTIONS,
            ADDRESS_DRAWINGS,
            ADDRESS_REDRAWINGS,
            ADDRESS_SPEECH,
            ADDRESS_CATALOG,
        ] {
            assert_eq!(Target::parse(address).map(|target| target.host).as_deref(), Some(HOST), "{address}");
        }
    }
}
