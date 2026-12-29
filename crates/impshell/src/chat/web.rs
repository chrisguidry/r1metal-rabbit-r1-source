use super::Robot;
use crate::log;
use crate::openai::brave;
use crate::voiced::Shared;
use crate::wifi::radio::NetworkDown;
use r1_funcore::domain::chat::reply::{to_search_answer, to_search_entries};
use r1_funcore::domain::voice::Phase;

impl Shared<Robot> {
    // Searches the web for the model over the turn's stay, writes the day's entries of the search, and returns the model's answer.
    pub(super) fn search_web(&self, query: &str, down: &NetworkDown) -> String {
        self.set_phase(Phase::Searching);
        let found = brave::search(&self.account, down, query)
            .inspect_err(|fault| log!("chat: the web is not searched: {fault}"));
        let entries = found.iter().flat_map(|found| to_search_entries(query, found));
        entries.for_each(|(kind, text)| self.write_entry(kind, &text));
        to_search_answer(found)
    }
}
