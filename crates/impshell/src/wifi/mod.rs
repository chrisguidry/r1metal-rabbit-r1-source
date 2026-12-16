mod address;
mod association;
mod iface;
mod nl80211;
pub mod radio;
mod reach;
mod scan;

use crate::sync::Mailbox;
use r1_funcore::wifi::radio::Intake;
use radio::State;

struct Preempt<'a> {
    mailbox: &'a Mailbox<State>,
    intake: Intake,
}

impl Preempt<'_> {
    fn is_pending(&self) -> bool {
        self.mailbox.board.lock().has_more(self.intake)
    }

    fn should_yield(&self) -> bool {
        self.mailbox.take(|state| state.has_more(self.intake))
    }
}
