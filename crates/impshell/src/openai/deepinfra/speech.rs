use crate::net::tls::Stream;
use crate::net::{http, web};
use crate::openai::Account;
use crate::openai::request::Key;
use crate::wifi::radio::NetworkDown;
use r1_funcore::codec::http::{POST, READ_BYTES, Target};
use r1_funcore::net::tls::Purpose;
use r1_funcore::openai::deepinfra::choices::Slot;
use r1_funcore::openai::deepinfra::speech::{self, Answer, Manner, Piece, SOUND};
use r1_funcore::openai::deepinfra::{ADDRESS_SPEECH, is_model_gone};
use r1_funcore::openai::fault::Fault;
use r1_funcore::openai::models::reader::TIMEOUT;
use r1_funcore::openai::provider::KeyKind;
use r1_funcore::openai::request::{JSON, headers_under, parse_target};
use std::io::{self, Read};
use std::os::fd::RawFd;

/// The connections of one stay that passages are asked for over, their sound read as it comes: each has its own, which the service closes behind it.
pub struct SpeechStream {
    key: Key,
    target: Target,
    down: NetworkDown,
    // None from a passage's end to the next passage.
    stream: Option<Stream>,
    answer: Answer,
    buffer: Vec<u8>,
    // The model asked for the passage.
    model: String,
    manner: Manner,
}

impl SpeechStream {
    /// Connects in the stay `down`, for an account that may pay for a passage, of a text spoken in that manner.
    pub fn open(account: &Account, down: &NetworkDown, manner: Manner) -> Result<SpeechStream, Fault> {
        let speech = SpeechStream::reach(account.paying_to(KeyKind::DeepInfra)?, parse_target(ADDRESS_SPEECH)?, down)?;
        Ok(SpeechStream { manner, ..speech })
    }

    fn reach(key: Key, target: Target, down: &NetworkDown) -> Result<SpeechStream, Fault> {
        let (answer, buffer, model) = (Answer::default(), vec![0; READ_BYTES], String::new());
        let (down, manner) = (down.clone(), Manner::default());
        let mut speech = SpeechStream { key, target, down, stream: None, answer, buffer, model, manner };
        speech.renew()?;
        Ok(speech)
    }

    /// Connects for the next passage where no connection stands; true where it had to.
    pub fn renew(&mut self) -> io::Result<bool> {
        if self.stream.is_some() {
            return Ok(false);
        }
        let mut stream = web::reach(&self.target, Purpose::Http, &self.down)?;
        stream.set_timeout(TIMEOUT);
        (self.stream, self.answer) = (Some(stream), Answer::default());
        Ok(true)
    }

    #[cfg(test)]
    pub fn to_server(account: &Account, target: &Target, key: &str, down: &NetworkDown) -> SpeechStream {
        let credential = r1_funcore::openai::key::to_credential(KeyKind::DeepInfra, key);
        let key = Key { kind: KeyKind::DeepInfra, credential, account: account.clone() };
        SpeechStream::reach(key, target.clone(), down).unwrap()
    }

    /// Asks for a passage of the owner's voice model over the connection `renew` made, which ends where that fails; what it costs in millionths of a dollar.
    pub fn ask(&mut self, words: &str) -> io::Result<u64> {
        let chosen = self.key.account.chosen(Slot::Voice);
        let headers = headers_under(self.key.kind, &self.key.credential, SOUND, Some(JSON), false);
        let input = self.manner.input(&chosen, words);
        let body = speech::body(&chosen, &self.manner, &input);
        let mut stream = self.stream.take().ok_or(io::ErrorKind::NotConnected)?;
        http::send(&mut stream, POST, &self.target, &headers, body.as_bytes())?;
        self.stream = Some(stream);
        let micros = speech::micros(&chosen, &input);
        (self.answer, self.model) = (Answer::awaited(words), chosen.name);
        Ok(micros)
    }

    /// The next piece of what came, without waiting for the network; none while nothing has.
    pub fn read(&mut self) -> Option<Piece> {
        loop {
            if let Some(piece) = self.answer.next_piece() {
                if piece.is_last()
                    && let Some(stream) = self.stream.take()
                {
                    stream.close();
                }
                return Some(self.note_refusal(piece));
            }
            let stream = self.stream.as_mut()?;
            let result = match stream.is_ready() {
                Ok(false) => return None,
                Ok(true) => stream.read(&mut self.buffer),
                Err(e) => Err(e),
            };
            match result {
                Ok(count) => self.answer.take(&self.buffer[..count]),
                Err(e) => self.answer.fail(e.into()),
            }
        }
    }

    // Tells the account of a key the service does not know and of a model it has no more, for which the default then stands in.
    fn note_refusal(&self, piece: Piece) -> Piece {
        let Piece::Refused(status, refusal) = &piece else {
            return piece;
        };
        let account = &self.key.account;
        account.note_refusal(self.key.kind, Some(*status), refusal);
        if !is_model_gone(*status, refusal) {
            return piece;
        }
        account.withdraw(Slot::Voice, &self.model);
        if account.chosen(Slot::Voice).name == self.model { piece } else { Piece::Withdrawn }
    }

    /// True where `read` has something to give at once, which the socket need not tell.
    pub fn is_pending(&mut self) -> bool {
        self.answer.has_piece() || self.stream.as_mut().is_some_and(|stream| stream.is_ready().unwrap_or(true))
    }

    /// The underlying socket, readable when the service may have sent something; -1, which a wait passes over, where no connection stands.
    pub fn fd(&self) -> RawFd {
        self.stream.as_ref().map_or(-1, Stream::fd)
    }

    /// Closes the connection: the service makes no more of the passage on its way.
    pub fn close(self) {
        if let Some(stream) = self.stream {
            stream.close();
        }
    }
}
