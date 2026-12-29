use super::deepinfra::speech::SpeechStream;
use super::{Account, Session};
use crate::wifi::radio::{Hold, NetworkDown};
use r1_funcore::base::language::Language;
use r1_funcore::openai::aloud;
use r1_funcore::openai::deepinfra::speech::Manner;
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::ledger::Kind;
use r1_funcore::openai::models::reader::{ADDRESS, TIMEOUT};
use r1_funcore::openai::provider::{Job, Provider};
use std::io;
use std::os::fd::RawFd;

/// A reader's session: the realtime model's voice for passage after passage of one task, which its messages are made with.
pub type ReadingSession = Session<String>;

impl ReadingSession {
    /// Opens a session in the stay `down` and makes it a reader's of `task`: a passage can be asked for once the service says so.
    pub fn open(account: &Account, down: &NetworkDown, task: &str) -> Result<ReadingSession, Fault> {
        Session::reach(account, ADDRESS, down, TIMEOUT, task.into())?
            .begin(&aloud::session_update(task), aloud::SESSION_UPDATED)
    }

    #[cfg(test)]
    pub fn with_socket(socket: crate::net::websocket::Socket, task: &str) -> ReadingSession {
        Session { socket, context: task.into() }
    }

    /// Asks for a passage by its number in the text.
    pub fn ask(&mut self, passage: usize, words: &str) -> io::Result<()> {
        self.send(&aloud::response_create(passage, &self.context, words))
    }

    /// Asks the service to stop the passage on its way, by its response's name.
    pub fn stop(&mut self, response: &str) -> io::Result<()> {
        self.send(&aloud::response_cancel(response))
    }
}

/// What a reading's passages go over: a session of OpenAI's or DeepInfra's connections, one for each.
pub enum Voice {
    OpenAi(ReadingSession),
    DeepInfra(Box<SpeechStream>),
}

impl Voice {
    /// Opens what the provider reads a passage of `task` over in the stay `down`; DeepInfra's voices take no task but the tone it names, and the language the text is known to be in.
    pub fn open(
        account: &Account,
        provider: Provider,
        down: &NetworkDown,
        (task, language): (&str, Option<Language>),
    ) -> Result<Voice, Fault> {
        match provider {
            Provider::OpenAi => ReadingSession::open(account, down, task).map(Voice::OpenAi),
            Provider::DeepInfra => SpeechStream::open(account, down, Manner::new(task, language))
                .map(|stream| Voice::DeepInfra(Box::new(stream))),
        }
    }

    #[cfg(test)]
    pub fn to_server(
        account: &Account,
        target: &r1_funcore::codec::http::Target,
        key: &str,
        down: &NetworkDown,
    ) -> Voice {
        Voice::DeepInfra(Box::new(SpeechStream::to_server(account, target, key, down)))
    }

    /// Readable when the service may have sent something.
    pub fn fd(&self) -> RawFd {
        match self {
            Voice::OpenAi(session) => session.fd(),
            Voice::DeepInfra(stream) => stream.fd(),
        }
    }

    /// True where something has been taken from the socket that waits to be read: a session is read until nothing does.
    pub fn is_pending(&mut self) -> bool {
        match self {
            Voice::OpenAi(_) => false,
            Voice::DeepInfra(stream) => stream.is_pending(),
        }
    }

    /// Ends it, and with it what is on its way.
    pub fn close(self) {
        match self {
            Voice::OpenAi(session) => session.close(),
            Voice::DeepInfra(stream) => stream.close(),
        }
    }

    /// Makes ready for the next passage; true where that took a connection, and so its time.
    pub fn renew(&mut self) -> io::Result<bool> {
        match self {
            Voice::OpenAi(_) => Ok(false),
            Voice::DeepInfra(stream) => stream.renew(),
        }
    }
}

/// The provider whose voice reads what the owner has read aloud now.
pub fn provider(account: &Account) -> Provider {
    account.provider_of(Job::Speech)
}

/// Holds the network for a reading in the provider's voice, once its key is known to be stored; the clock need not be asked again for a stay that is not the reading's first.
pub fn hold(account: &Account, provider: Provider, is_repeat: bool) -> Result<Hold, Fault> {
    // The quiet hold asks for the key of the provider selected now.
    if is_repeat && self::provider(account) == provider {
        account.hold_quietly()
    } else {
        account.hold_for(provider.key())
    }
}

/// Books a reading of that kind, all its passages together, at `micros` millionths of a dollar.
pub fn book_reading(account: &Account, kind: Kind, micros: u64) {
    account.add(|ledger, year, month| {
        ledger.add_reading(year, month, kind, micros);
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use r1_funcore::openai::account::Terms;
    use r1_funcore::openai::provider::KeyKind;

    #[test]
    fn no_key_no_session() {
        let account = crate::openai::tests::unusable();
        assert!(matches!(
            ReadingSession::open(&account, &crate::wifi::radio::tests::up(), aloud::TASK),
            Err(Fault::Temporary(_))
        ));
        book_reading(&account, Kind::NewsReading, 0);
    }

    #[test]
    fn voice_of_one_provider() {
        let root = crate::storage::scratch("voice");
        let account = Account::new(
            crate::storage::Data::with_root(&root),
            crate::wifi::radio::tests::without_networks().online(),
        );
        assert_eq!(provider(&account), Provider::OpenAi);
        account.set_terms(Terms { provider: Provider::DeepInfra, ..Terms::default() });
        assert_eq!(provider(&account), Provider::DeepInfra);
        let down = crate::wifi::radio::tests::up();
        for (provider, key) in [(Provider::OpenAi, KeyKind::OpenAi), (Provider::DeepInfra, KeyKind::DeepInfra)] {
            let missing = Some(Fault::NoKey(key));
            let faults = [
                Voice::open(&account, provider, &down, (aloud::TASK, None)).err(),
                hold(&account, provider, false).err(),
                hold(&account, provider, true).err(),
            ];
            assert_eq!(faults, [missing.clone(), missing.clone(), missing], "whatever is selected by then");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
