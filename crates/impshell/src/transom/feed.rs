use super::{Shared, now, pictures, requests};
use crate::log;
use crate::wifi::radio::Online;
use r1_funcore::codec::http::READ_BYTES;
use r1_funcore::domain::transom::feed::{Feed, SILENCE, TOO_LONG};
use r1_funcore::domain::transom::service::Response;
use r1_funcore::domain::transom::state::{FeedStep, Following};
use r1_funcore::openai::fault::Fault;
use std::io::{self, Read};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Follows the live feed of the sign-in there is while the device is awake, and opens it again as it ends.
pub(super) fn follow(shared: &Arc<Shared>, online: &Online) -> ! {
    loop {
        let state = shared.board.lock();
        match state.next_feed_step(now()) {
            FeedStep::Wait(None) => drop(shared.board.sleep(state)),
            FeedStep::Wait(Some(limit)) => drop(shared.board.sleep_within(state, limit)),
            FeedStep::Open(following) => {
                drop(state);
                let result = follow_one(shared, online, &following, SILENCE);
                if let Err(fault) = &result {
                    log!("transom: the live feed: {fault}");
                }
                shared.board.lock().note_feed_end(following.generation, result.err().as_ref(), now());
                shared.board.raise();
                shared.nudge();
            }
        }
    }
}

// Follows one feed to its end, which a longer silence than `silence` is too: the lists are read once it is open, so that no change is missed between the two.
pub(super) fn follow_one(
    shared: &Arc<Shared>,
    online: &Online,
    following: &Following,
    silence: Duration,
) -> Result<(), Fault> {
    let hold = online.hold()?;
    let mut stream = requests::reach(&following.request, hold.down())?;
    stream.set_timeout(silence);
    let mut answer = requests::send(&mut stream, &following.request)?;
    let mut response = Response::new(&answer.head, &[]);
    if !response.is_feed() {
        response = requests::finish(&mut answer, &following.request)?;
    }
    if !shared.board.lock().take_feed_answer(following.generation, &response) {
        return Ok(());
    }
    let responses = requests::ask_all(&following.opening, Instant::now(), hold.down())?;
    let is_open = shared.board.lock().take_opening(following.generation, responses, now());
    shared.board.raise();
    shared.nudge();
    if !is_open {
        return Ok(());
    }
    log!("transom: the live feed is open");
    pictures::begin(shared, online);
    let (mut feed, mut piece) = (Feed::default(), vec![0u8; READ_BYTES]);
    loop {
        let count = answer.read(&mut piece)?;
        if count == 0 {
            return Ok(());
        }
        let events = feed.take(&piece[..count]).map_err(|_| io::Error::other(TOO_LONG))?;
        let has_events = !events.is_empty();
        let is_followed = shared.board.lock().take_events(following.generation, events, now());
        if has_events {
            shared.board.raise();
            shared.nudge();
            pictures::begin(shared, online);
        }
        if !is_followed {
            return Ok(());
        }
    }
}
