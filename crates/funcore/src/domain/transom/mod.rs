//! transom on the R1: the questions and messages agents and people send the owner, and what the owner answers.

pub mod drafts;
pub mod exchange;
pub mod feed;
mod inbox;
pub(crate) mod message;
mod notices;
mod outbox;
pub mod pairing;
pub mod pictures;
pub mod robot;
pub mod screens;
pub mod service;
mod session;
pub(crate) mod settings;
pub mod state;
mod time;

/// transom's directory, under the data partition's private directory.
pub const DIRECTORY: &str = ".r1metal/transom";
/// The names of transom's threads: the one that sends and fetches, and the one that follows the live feed.
pub const THREADS: [&str; 2] = ["transom", "transom feed"];
/// The name of the thread that fetches the senders' pictures, which is there while some lack.
pub const PICTURE_THREAD: &str = "transom faces";
/// The names of the threads that listen to an answer said and have it written down.
pub const DICTATION_THREADS: [&str; 2] = ["transom ear", "transom words"];
