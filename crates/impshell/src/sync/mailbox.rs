use super::Board;
use crate::sys::Wake;
use std::io;
use std::os::fd::RawFd;

/// A board whose thread waits on its nudge among other descriptors: what is handed to the thread on the board wakes it.
pub struct Mailbox<T> {
    /// The board the thread and the main loop share.
    pub board: Board<T>,
    nudge: Wake,
}

impl<T> Mailbox<T> {
    pub fn new(state: T) -> io::Result<Mailbox<T>> {
        Ok(Mailbox { board: Board::new(state)?, nudge: Wake::new()? })
    }

    /// Readable once the thread is handed something.
    pub fn nudge_fd(&self) -> RawFd {
        self.nudge.fd()
    }

    /// Wakes the thread for what it was handed, whether it waits on the nudge or sleeps on the board.
    pub fn nudge(&self) {
        self.nudge.raise();
        self.board.notify();
    }

    /// Changes the state and wakes the thread; gives what `change` gives.
    pub fn hand<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        let result = change(&mut self.board.lock());
        self.nudge();
        result
    }

    /// Changes the state, and wakes the thread where `change` says that is news for it.
    pub fn tell(&self, change: impl FnOnce(&mut T) -> bool) {
        if change(&mut self.board.lock()) {
            self.nudge();
        }
    }

    /// Takes what the thread was handed: the nudge first, so that what is handed meanwhile wakes it anew.
    pub fn take<R>(&self, take: impl FnOnce(&mut T) -> R) -> R {
        self.nudge.clear();
        take(&mut self.board.lock())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::Epoll;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn handed_wakes_sleeper_on_board() {
        let mailbox = Arc::new(Mailbox::new(None::<u32>).unwrap());
        let sleeper = Arc::clone(&mailbox);
        let sleeping = std::thread::spawn(move || sleeper.board.wait(Option::take));
        mailbox.hand(|order| *order = Some(3));
        assert_eq!(sleeping.join().unwrap(), 3);
    }

    #[test]
    fn handed_wakes_thread() {
        let mailbox = Mailbox::new(Vec::new()).unwrap();
        let mut epoll = Epoll::with_fd(mailbox.nudge_fd());
        let is_awake = |epoll: &mut Epoll| !epoll.wait(Some(Duration::ZERO)).unwrap().is_empty();
        mailbox.tell(|wishes: &mut Vec<u32>| !wishes.is_empty());
        assert!(!is_awake(&mut epoll), "what is no news wakes nobody");
        mailbox.hand(|wishes| wishes.push(1));
        mailbox.tell(|wishes| {
            wishes.push(2);
            true
        });
        assert!(is_awake(&mut epoll), "what is handed wakes the thread");
        assert_eq!(mailbox.take(std::mem::take), [1, 2], "which takes it all");
        assert!(!is_awake(&mut epoll), "and sleeps again until more comes");
        assert_eq!(mailbox.hand(|wishes| wishes.len()), 0, "what the change gives is given back");
        assert!(is_awake(&mut epoll));
    }
}
