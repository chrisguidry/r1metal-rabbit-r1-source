use super::super::chat::{Conversation, TurnRequest};
use crate::log;
use crate::openai::Account;
use crate::sys::lock;
use crate::wifi::radio::NetworkDown;
use r1_funcore::domain::chat::fold;
use r1_funcore::openai::background::Work;
use r1_funcore::openai::chat::answer::{Answer, Event, parse_event};
use r1_funcore::openai::chat::turn::Round;
use r1_funcore::openai::deepinfra::turn::{self, Outcome, SLOT};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::models::Task;
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::parse_target;
use std::time::Instant;

impl Account {
    /// The most bytes of the thread the conversation's provider is sent; none where that provider folds the thread itself.
    pub fn thread_bytes(&self) -> Option<usize> {
        lock(&self.0.state).thread_bytes()
    }

    /// Has the conversation's model sum up those oldest turns of the thread, over the stay `keep` gives, and books it as the conversation's work that counts no turn.
    pub fn sum_up(&self, turns: &str, keep: impl FnMut() -> Result<NetworkDown, Fault>) -> Result<String, Fault> {
        let (start, request) = (Instant::now(), fold::to_request(self.thinking(Task::Chat), turns));
        let work = (Task::Chat, Work::Recollection.entry());
        let text = super::text::write(self, work, request, keep)?;
        log!("{}", text.to_written_line(fold::NAME, start.elapsed().as_millis(), 0));
        Ok(text.text)
    }

    /// True where a key to the web search is stored.
    pub fn has_search_key(&self) -> bool {
        self.check_key_of(KeyKind::Brave).is_ok()
    }
}

impl Conversation {
    // Opens the connection the next turn goes over.
    pub(in crate::openai) fn prepare_deepinfra(&self) {
        let prepared = parse_target(&self.deepinfra)
            .and_then(|target| Ok(self.account.prepare_connection(&target, &self.down)?));
        if let Err(reason) = prepared {
            log!("deepinfra: the conversation's connection is not opened ahead: {reason}");
        }
    }

    // Puts a turn to the model the owner chose, whose answer streams, and books it at that model's price; one the service has no more is let go of, and the default asked.
    pub(in crate::openai) fn ask_deepinfra(
        &self,
        request: TurnRequest<'_>,
        Round { is_first, is_last }: Round,
        mut on_event: impl FnMut(Event),
    ) -> Result<Answer, Fault> {
        let (key, target) = (self.account.paying_to(KeyKind::DeepInfra)?, parse_target(&self.deepinfra)?);
        let start = Instant::now();
        loop {
            let chosen = self.account.chosen(SLOT);
            let body = turn::body(&chosen, self.account.thinking(Task::Chat), request, is_last);
            let mut end = None;
            let answered = key.ask_events(&target, body.as_bytes(), &self.down, |data| match parse_event(data) {
                Event::End(told) => end = Some(told),
                event => on_event(event),
            });
            match turn::to_outcome(&chosen, end, answered.map_err(Fault::from)) {
                Outcome::Answered(answer) => {
                    self.account.add(|ledger, year, month| {
                        answer.add_to_ledger(ledger, year, month, is_first);
                        true
                    });
                    log!("{}", turn::to_turn_line(&answer, &chosen, request.1.len(), start.elapsed().as_millis()));
                    return Ok(answer);
                }
                Outcome::Failed(fault, answer) => {
                    self.account.add(|ledger, year, month| answer.add_failed_to_ledger(ledger, year, month, is_first));
                    log!("{}", turn::to_failed_line(&answer, &chosen));
                    return Err(fault);
                }
                Outcome::ModelGone => self.account.withdraw(SLOT, &chosen.name),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock;
    use crate::net::served::{Connection, head, listen, serve_answers};
    use crate::storage::{Data, scratch};
    use crate::wifi::radio::tests::{up, without_networks};
    use r1_funcore::base::time::Moment;
    use r1_funcore::openai::account::Terms;
    use r1_funcore::openai::chat::request::user_message;
    use r1_funcore::openai::deepinfra::choices::{Choices, Chosen, Traits};
    use r1_funcore::openai::deepinfra::price::{Price, TokenPrice};
    use r1_funcore::openai::ledger::{Entry, Kind, Ledger};
    use r1_funcore::openai::provider::Provider;
    use std::io::Write;
    use std::path::PathBuf;
    use std::thread;

    const DONE: &str = "{\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\"}]}],\"usage\":{\"input_tokens\":1000,\"output_tokens\":100}}}";
    const DELTA: &str = "{\"type\":\"response.output_text.delta\",\"delta\":\"Hi\"}";
    const STREAM_HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";

    const FIRST: Round = Round { is_first: true, is_last: false };

    fn account(name: &str) -> (Account, PathBuf) {
        let root = scratch(name);
        let account = Account::new(Data::with_root(&root), without_networks().online());
        account.set_terms(Terms { provider: Provider::DeepInfra, ..Terms::default() });
        account.write_key(KeyKind::DeepInfra, "Fake0DeepInfraKey_-9").unwrap();
        (account, root)
    }

    fn stream(events: &[&str]) -> Vec<u8> {
        let events: String = events.iter().map(|data| format!("data: {data}\n\n")).collect();
        format!("{STREAM_HEAD}{events}").into_bytes()
    }

    // The ledger of a month in which one turn was paid for.
    fn one_turn(micros: u64) -> Ledger {
        let (now, mut ledger) = (Moment::from_seconds(clock::local()), Ledger::default());
        ledger.add(now.year, now.month, Entry::one(Kind::Chat), micros);
        ledger
    }

    #[test]
    fn deepinfra_turn_streams() {
        let (account, root) = account("deepinfra-turn");
        let (target, requests) = serve_answers("/deepinfra", vec![stream(&[DELTA, DONE])]);
        let mut conversation = Conversation::at(&account, &up(), &target);
        let message = user_message("Hallo", &[]);
        let mut events = Vec::new();
        let answer = conversation.turn(("Be dry.", &[&message], "[]"), FIRST, |event| events.push(event)).unwrap();
        assert_eq!((answer.text().as_str(), events), ("Hi", vec![Event::Text("Hi".into())]));
        let (_, head, body) = &requests.recv().unwrap()[0];
        assert!(head.contains("\r\nAuthorization: Bearer Fake0DeepInfraKey_-9\r\n"), "{head}");
        let chosen = account.chosen(SLOT);
        let thinking = account.thinking(Task::Chat);
        assert_eq!(*body, turn::body(&chosen, thinking, ("Be dry.", &[&message], "[]"), false).into_bytes());
        assert_eq!(account.ledger().unwrap(), one_turn(127), "1,000 tokens in and 100 out at the default's price");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn broken_stream_fails_the_turn() {
        let (account, root) = account("deepinfra-broken");
        let answers = vec![
            stream(&[DELTA]),
            b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\nConnection: close\r\n\r\ndata: {\"ty".to_vec(),
        ];
        let (target, _requests) = serve_answers("/deepinfra", answers);
        let mut conversation = Conversation::at(&account, &up(), &target);
        for _ in 0..2 {
            let result = conversation.turn(("x", &[], "[]"), FIRST, |_| {});
            assert!(matches!(result, Err(Fault::Temporary(_))), "{result:?}");
        }
        assert_eq!(account.ledger().unwrap(), Ledger::default(), "nothing the service counted, nothing booked");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lost_network_ends_the_turn() {
        let (account, root) = account("deepinfra-lost");
        let (target, listener) = listen("/deepinfra");
        let down = up();
        let raised = down.clone();
        let server = thread::spawn(move || {
            let mut connection = Connection::accept(&listener);
            head(&mut connection).unwrap();
            connection.write_all(&stream(&[DELTA])).unwrap();
            connection.flush().unwrap();
            connection
        });
        let mut conversation = Conversation::at(&account, &down, &target);
        // The network goes once the first words are there, while the server holds the stream open.
        let result = conversation.turn(("x", &[], "[]"), FIRST, |_| raised.raise());
        assert!(matches!(result, Err(Fault::Temporary(_))), "{result:?}");
        drop(server.join().unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gone_model_let_go_and_the_default_asked() {
        let (account, root) = account("deepinfra-gone");
        let mut choices = Choices::default();
        let price = Price::Tokens(TokenPrice { input: 1, cached: 1, output: 1 });
        choices
            .choose(SLOT, Chosen { name: "example/Gone-1".into(), price, context: 128_000, traits: Traits::default() });
        account.set_choices(choices);
        let gone = "{\"error\":{\"code\":\"model_not_found\",\"message\":\"No such model.\"}}";
        let gone = format!("HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\n\r\n{gone}", gone.len());
        let (target, requests) = serve_answers("/deepinfra", vec![gone.into_bytes(), stream(&[DELTA, DONE])]);
        let mut conversation = Conversation::at(&account, &up(), &target);
        assert_eq!(conversation.turn(("x", &[], "[]"), FIRST, |_| {}).unwrap().text(), "Hi");
        let models: Vec<bool> = requests
            .recv()
            .unwrap()
            .iter()
            .map(|(_, _, body)| String::from_utf8_lossy(body).contains("example/Gone-1"))
            .collect();
        assert_eq!(models, [true, false]);
        assert_eq!(account.take_withdrawn(), Some((SLOT, "example/Gone-1".into())), "and the owner is told");
        assert_eq!(account.ledger().unwrap(), one_turn(127), "at the price of the one that answered");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_summary_past_the_months_limit() {
        let (account, root) = account("deepinfra-summary-limit");
        account.add(|ledger, year, month| {
            ledger.add(year, month, Entry::one(Kind::Chat), 2_000_000);
            true
        });
        account.set_terms(Terms { provider: Provider::DeepInfra, limit: Some(2), ..Terms::default() });
        assert_eq!(account.sum_up("User: Hallo", || panic!("the network is not held for it")), Err(Fault::Limit));
        assert_eq!(account.ledger().unwrap(), one_turn(2_000_000), "nothing is asked, and nothing booked");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_deepinfra_key_named() {
        let (account, root) = account("deepinfra-no-key");
        account.remove_key(KeyKind::DeepInfra).unwrap();
        account.write_key(KeyKind::OpenAi, "sk-proj-Fake0Key_-9").unwrap();
        let mut conversation = Conversation::new(&account, &up());
        let result = conversation.turn(("x", &[], "[]"), FIRST, |_| {});
        assert_eq!(result, Err(Fault::NoKey(KeyKind::DeepInfra)), "another service's key is no help");
        std::fs::remove_dir_all(root).unwrap();
    }
}
