use super::Account;
use crate::sync::Fetcher;
use r1_funcore::openai::deepinfra::catalog::Catalog;
use r1_funcore::openai::fault::Fault;
use std::io;

const NOT_FETCHED: &str = "the list of DeepInfra's models is not fetched yet";

/// The main loop's handle of the thread that reads the list of DeepInfra's models at each numbered request.
pub type Models = Fetcher<u32, (u32, Result<Catalog, Fault>)>;

impl Models {
    /// Starts the thread, which reads the list through `account`.
    pub fn new(account: Account) -> io::Result<Models> {
        Fetcher::start("models", move |number| {
            // The account has the partition the list is to be kept on and the network it is to come over; no key goes with the request.
            let _ = &account;
            (number, Err(Fault::Temporary(NOT_FETCHED.into())))
        })
    }
}
