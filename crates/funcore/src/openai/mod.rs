//! Requests to OpenAI's services and their answers.

pub mod account;
pub mod aloud;
pub mod background;
pub mod brave;
pub mod chat;
pub mod deepinfra;
pub mod fault;
pub mod image;
pub mod key;
pub mod ledger;
pub mod live;
pub mod models;
pub(crate) mod money;
pub(crate) mod output;
pub mod page;
pub mod provider;
pub mod refusal;
pub mod request;
mod sse;
pub(crate) mod tokens;
pub mod transcript;
pub(crate) mod voice;
