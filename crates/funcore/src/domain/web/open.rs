//! A page opened for a language model: where it is fetched, the addresses it is sent on to, and its words as the browser reads them.

use super::page::{Page, decode, read_document};
use crate::codec::http::Target;
use crate::net::fetch::{Fetched, MAX_HOPS};
use crate::openai::page::Opened;
use alloc::format;
use alloc::string::String;

const SENT_ON: &str = "sent on too often";

/// A page on its way, from address to address.
pub struct Opening {
    target: Target,
    hops: usize,
}

impl Opening {
    /// The opening of the page at `target`.
    pub const fn new(target: Target) -> Opening {
        Opening { target, hops: 0 }
    }

    /// Where the page is fetched next.
    pub const fn target(&self) -> &Target {
        &self.target
    }

    /// Takes what the fetch there gave, or why it gave nothing; the page, or why it is not opened, once that is known, and none where it is fetched on from where the asker is sent.
    pub fn take(&mut self, fetched: Result<Fetched, String>) -> Option<Result<Opened, String>> {
        match fetched {
            Ok(Fetched::Redirect(next)) if self.hops < MAX_HOPS => {
                (self.target, self.hops) = (next, self.hops + 1);
                None
            }
            Ok(Fetched::Redirect(_)) => Some(Err(SENT_ON.into())),
            Ok(Fetched::Document(bytes, charset)) => {
                let page = read_document(&decode(&bytes, charset.as_deref()), &self.target);
                let empty = || format!("a document of {} bytes that holds no words", bytes.len());
                Some(page.map(|page| to_opened(&page)).ok_or_else(empty))
            }
            Err(reason) => Some(Err(reason)),
        }
    }
}

/// The log line of a page not opened.
pub fn to_unopened_line(reason: &str) -> String {
    format!("web: a page is not opened for the model: {reason}")
}

fn to_opened(page: &Page) -> Opened {
    Opened::new((&page.title, &page.address), &page.text, &page.links)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(address: &str) -> Target {
        Target::parse(address).unwrap()
    }

    fn document(html: &str) -> Result<Fetched, String> {
        Ok(Fetched::Document(html.as_bytes().to_vec(), None))
    }

    #[test]
    fn page_read_where_it_was_sent_to() {
        let mut opening = Opening::new(target("https://a.example/old"));
        assert_eq!(opening.take(Ok(Fetched::Redirect(target("https://b.example/new/")))), None);
        assert_eq!(opening.target(), &target("https://b.example/new/"));
        let html = "<title>Tides</title><body><p>High at noon, <a href=\"low\">low at six</a>.</p>";
        let page = opening.take(document(html)).unwrap().unwrap();
        assert_eq!((page.title.as_str(), page.address.as_str()), ("Tides", "https://b.example/new/"));
        assert!(page.text.contains("High at noon, low at six **\\[1]**."), "{}", page.text);
        assert!(page.text.ends_with("\n1 https://b.example/new/low"), "a link in full: {}", page.text);
    }

    #[test]
    fn unread_pages() {
        let mut opening = Opening::new(target("https://a.example/"));
        for _ in 0..MAX_HOPS {
            assert_eq!(opening.take(Ok(Fetched::Redirect(target("https://a.example/")))), None);
        }
        let sent_on = opening.take(Ok(Fetched::Redirect(target("https://a.example/"))));
        assert_eq!(sent_on, Some(Err(SENT_ON.into())), "a circle has an end");
        let opened = |fetched| Opening::new(target("https://a.example/?q=ada")).take(fetched).unwrap().unwrap_err();
        assert_eq!(opened(Err("status 404".into())), "status 404");
        let empty = opened(document("<body><script>build()</script>"));
        assert!(empty.contains("holds no words") && !empty.contains("ada"), "{empty}");
    }
}
