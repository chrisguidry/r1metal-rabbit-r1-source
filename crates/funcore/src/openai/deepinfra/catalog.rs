//! The live list of DeepInfra's models, as the device keeps it.

use super::choices::Chosen;
use alloc::string::String;
use alloc::vec::Vec;

/// The lists a model may stand in, one a kind of work.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ListKind {
    // The conversation and everything written.
    Text,
    Transcription,
    Picture,
    Voice,
}

/// A model on offer; `is_featured` where DeepInfra puts it forward.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Listed {
    pub chosen: Chosen,
    pub is_featured: bool,
}

/// The models on offer, `fetched` in seconds of UTC, and each model withdrawn with the one in its place.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Catalog {
    pub fetched: u64,
    pub listed: Vec<(ListKind, Listed)>,
    pub replaced: Vec<(String, String)>,
}
