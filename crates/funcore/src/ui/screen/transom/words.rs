//! What transom's screens say of the inbox, of an exchange and of a code scanned.

use crate::base::text::to_one_line;
use crate::base::time::offset::to_local;
use crate::base::time::{MILLIS_PER_SECOND, Moment};
use crate::domain::paper::rows::wrap_lines;
use crate::domain::transom::exchange::{Answer, Choice, Exchange, Party, Reply, Standing, Urgency};
use crate::domain::transom::message::Contact;
use crate::domain::transom::pairing::Flaw;
use crate::domain::transom::screens::{Farewell, Link, Loss, Part, Row, Status, Unused};
use crate::domain::transom::settings::Interval;
use crate::gfx::glyph::cells_of;
use crate::ui::words::OFF;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const PAIR_A_DEVICE: &str = "PAIR A DEVICE";
const PAIRING: &str = "PAIRING";
const SESSION_ENDED: &str = "SESSION ENDED";
const UNPAIRED: &str = "UNPAIRED";
const NONE_WAITING: &str = "NONE WAITING";
const NOT_REACHED: &str = "NOT REACHED YET";
const WAITING: &str = "WAITING";
const WAITS: &str = "WAITS";
const WAIT: &str = "WAIT";
const ANSWER: &str = "ANSWER";
const ANSWERS: &str = "ANSWERS";
const WEB_STARTS: [&str; 2] = ["https://", "http://"];
// The parts a line is told in.
const BETWEEN: &str = ", ";

// What the page at an address shows for a phone's browser is no code for the R1: the server's page has another for it.
pub(super) fn flaw_word(code: &str, flaw: Flaw) -> &'static str {
    let is_web = WEB_STARTS
        .iter()
        .any(|start| code.trim().get(..start.len()).is_some_and(|head| head.eq_ignore_ascii_case(start)));
    match flaw {
        Flaw::Other if is_web => "USE PAIR A DEVICE",
        Flaw::Other | Flaw::TooLong | Flaw::Malformed => "NOT A PAIRING CODE",
        Flaw::Version => "R1 NEEDS AN UPDATE",
        Flaw::Server => "NO HTTPS SERVER",
    }
}

fn count_of(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

// How many of the owner's answers a sign-in took with it as it ended.
pub(super) fn dropped_words(dropped: usize) -> String {
    match dropped {
        0 => "NO ANSWER LOST".into(),
        _ => count_of(dropped, "ANSWER LOST", "ANSWERS LOST"),
    }
}

// The answers that were not taken to exchanges the R1 holds no more.
pub(super) fn lost_words(lost: usize) -> String {
    count_of(lost, "LOST ANSWER", "LOST ANSWERS")
}

pub(super) const fn farewell_word(farewell: Farewell) -> &'static str {
    if farewell.is_over { SESSION_ENDED } else { UNPAIRED }
}

// Of a message whose sender its recipient has not allowed yet, or did not allow.
const NOT_ALLOWED: &str = "NOT ALLOWED YET";
const DECLINED: &str = "DECLINED";

// What the line that opens transom tells: how many exchanges wait on the owner and how many answers they have not read, or that a device is to be paired.
pub(super) fn home_word(status: &Status) -> String {
    let answers = || count_of(status.answered, ANSWER, ANSWERS);
    match (&status.link, status.waiting) {
        (Link::Reading, _) => String::new(),
        (Link::Unpaired(Some(Farewell { is_over: true, .. })), _) => SESSION_ENDED.into(),
        (Link::Unreadable, _) => "SIGN-IN NOT READ".into(),
        (Link::Unpaired(_) | Link::Failed(_), _) => PAIR_A_DEVICE.into(),
        (Link::Pairing, _) => PAIRING.into(),
        (Link::Paired(_), 0) if status.answered == 0 => {
            if status.is_listed { NONE_WAITING } else { NOT_REACHED }.into()
        }
        (Link::Paired(_), 0) => answers(),
        (Link::Paired(_), waiting) if status.answered == 0 => format!("{waiting} {WAITING}"),
        // Short, as Deck's card is no wider than this.
        (Link::Paired(_), waiting) => format!("{}, {}", count_of(waiting, WAITS, WAIT), answers()),
    }
}

pub(super) fn interval_word(interval: Interval) -> String {
    interval.minutes().map_or_else(|| OFF.into(), |minutes| format!("EVERY {minutes} MIN"))
}

// The name someone goes by, or their handle where they set none.
pub(super) fn name_of(party: &Party) -> &str {
    party.name.as_deref().filter(|name| !name.trim().is_empty()).unwrap_or(&party.handle)
}

// A summary that shows nothing is told to.
pub(super) const fn summary_of(summary: &str) -> &str {
    if summary.is_empty() { "a message without words" } else { summary }
}

// Why the server did not take a message.
pub(super) fn refused_line(to: &Party, moved: Option<&str>) -> String {
    match moved {
        None => "not sent: the server did not take it".into(),
        Some("") => format!("not sent: {} goes by another name now", to.handle),
        Some(handle) => format!("not sent: {} goes by the name {handle} now", to.handle),
    }
}

// What parts the words under a row's subject.
const PARTED: &str = " \u{B7} ";

// The words under a row's subject: how it stands with the owner, whom it is from or went to, and when it came.
pub(super) fn row_word(row: &Row, now_ms: u64, offset: i16) -> String {
    let marks = [
        (row.is_unused, "NOT TAKEN"),
        (row.is_unsent, "NOT SENT YET"),
        (row.is_draft, "DRAFT"),
        (row.part == Part::Waiting, "WAITS"),
        (row.part == Part::Ongoing, "ONGOING"),
        (row.standing == Standing::Pending, NOT_ALLOWED),
        (row.standing == Standing::Declined, DECLINED),
        (row.is_sent && row.standing == Standing::Replied, "ANSWERED"),
        (row.is_sent, "SENT"),
    ];
    // An answer on its way tells of the exchange all there is to do.
    let mark = marks.iter().find(|mark| mark.0).map(|mark| mark.1);
    let new = row.is_unread.then_some("NEW");
    let to = if row.is_sent { "to " } else { "" };
    let who = format!("{to}{}", row.party.handle);
    let at = row.at_ms.map(|at_ms| when_of_row(at_ms, now_ms, offset));
    let parts: Vec<&str> = mark.into_iter().chain(new).chain([who.as_str()]).chain(at.as_deref()).collect();
    parts.join(PARTED)
}

// The time of day of a message of today, else its day, with its year where that is another.
fn when_of_row(at_ms: u64, now_ms: u64, offset: i16) -> String {
    let [at, now] = [at_ms, now_ms].map(|ms| Moment::from_seconds(to_local(ms / MILLIS_PER_SECOND, offset)));
    if at.to_compact_date() == now.to_compact_date() {
        at.to_time_text()
    } else if at.year == now.year {
        format!("{} {}", at.day, at.month_name())
    } else {
        at.to_date_words(false, false)
    }
}

// The letters that stand for someone without a picture: the first of each of the first two words of their name that have one, else of their handle.
pub(super) fn initials_of(party: &Party) -> String {
    let first = |word: &str| {
        let letter =
            word.chars().find(|letter| letter.is_alphanumeric() && cells_of(letter.encode_utf8(&mut [0; 4])) > 0)?;
        letter.to_uppercase().next()
    };
    let initials = |name: &str| {
        let words = name.split(|letter: char| letter.is_whitespace() || "-.".contains(letter));
        let mut letters: String = words.filter_map(first).take(2).collect();
        // Of two that are wider than a face the first stands alone.
        if cells_of(&letters) > 2 {
            letters.pop();
        }
        Some(letters).filter(|letters| !letters.is_empty())
    };
    party.name.as_deref().and_then(initials).or_else(|| initials(&party.handle)).unwrap_or_else(|| "?".into())
}

// The time of day of a moment, behind its date where that is another day than `beside`.
fn when(at_ms: u64, beside_ms: u64, offset: i16) -> String {
    let moment = |ms: u64| Moment::from_seconds(to_local(ms / MILLIS_PER_SECOND, offset));
    let (at, beside) = (moment(at_ms), moment(beside_ms));
    if at.to_compact_date() == beside.to_compact_date() {
        return at.to_time_text();
    }
    format!("{} {}", at.to_date_words(false, false), at.to_time_text())
}

// The day an exchange's page begins with, as `yyyymmdd`: that of the message as it stands.
pub(super) fn day_of(exchange: &Exchange, offset: i16) -> String {
    Moment::from_seconds(to_local(exchange.updated_ms / MILLIS_PER_SECOND, offset)).to_compact_date()
}

// The line over a message: whom it is from or went to, when, and how much it presses.
pub(super) fn head_line(exchange: &Exchange, is_own: bool, offset: i16) -> String {
    let at = |ms: u64| when(ms, exchange.updated_ms, offset);
    let mut parts: Vec<String> = Vec::new();
    if is_own {
        parts.push(format!("to {}", exchange.to.handle));
    } else {
        parts.push(exchange.from.handle.clone());
        parts.extend(exchange.is_to_group.then(|| format!("to {}", exchange.to.handle)));
    }
    parts.push(at(exchange.updated_ms));
    match exchange.urgency {
        Urgency::Urgent => parts.push("urgent".into()),
        Urgency::High => parts.push("pressing".into()),
        Urgency::VeryLow | Urgency::Low | Urgency::Normal => {}
    }
    if exchange.is_ongoing && exchange.standing == Standing::Open {
        let since = exchange.started_ms.unwrap_or(exchange.created_ms);
        parts.push(format!("ongoing since {}", at(since)));
        parts.extend(exchange.until_ms.map(|until| format!("until {}", at(until))));
    }
    if exchange.is_question && exchange.standing == Standing::Open {
        parts.extend(exchange.expires_ms.map(|expires| format!("answer by {}", at(expires))));
    }
    parts.join(BETWEEN)
}

// The pages a message points to, by their titles, and the files it came with; none where it has neither.
pub(super) fn links_line(exchange: &Exchange) -> Option<String> {
    let titles: Vec<&str> = exchange.links.iter().map(|link| link.title.as_deref().unwrap_or(&link.address)).collect();
    let mut parts = Vec::new();
    if !titles.is_empty() {
        let name = if titles.len() == 1 { "link" } else { "links" };
        parts.push(format!("{name}: {}", titles.join(BETWEEN)));
    }
    if exchange.attachments > 0 {
        parts.push(format!("{}, not shown here", count_of(exchange.attachments, "file", "files")));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

// An answer in words: a choice by its label, or by its key where the message that had it is gone.
pub(super) fn answer_words(choices: &[Choice], answer: &Answer) -> String {
    match answer {
        Answer::Text(words) => words.clone(),
        Answer::Choice(key) => choice_label(choices, key),
    }
}

fn choice_label(choices: &[Choice], key: &str) -> String {
    choices.iter().find(|choice| choice.key == key).map_or_else(|| key.into(), |choice| choice.label.clone())
}

// The choice an exchange's reply made.
pub(super) fn reply_choice(exchange: &Exchange) -> Option<String> {
    let key = exchange.reply.as_ref()?.choice.as_deref()?;
    Some(choice_label(&exchange.choices, key))
}

// The words under a contact's name: their handle, unless it stands for the name.
pub(super) fn contact_word(contact: &Contact) -> String {
    let handle = Some(contact.party.handle.as_str()).filter(|handle| *handle != name_of(&contact.party));
    contact.is_group.then_some("GROUP").into_iter().chain(handle).collect::<Vec<_>>().join(PARTED)
}

// The line over a message that is not sent yet: whom it goes to.
pub(super) fn message_line(to: &Party) -> String {
    match name_of(to) {
        name if name == to.handle => format!("new message to {name}"),
        name => format!("new message to {name}, {}", to.handle),
    }
}

// Who replied, where it was not the owner, and when.
pub(super) fn reply_line(exchange: &Exchange, me: &str, offset: i16) -> Option<String> {
    let reply = exchange.reply.as_ref()?;
    let who = if reply.by.handle == me { "you" } else { name_of(&reply.by) };
    let at = reply.at_ms.map(|at| format!("{BETWEEN}{}", when(at, exchange.updated_ms, offset)));
    Some(format!("{who} answered{}", at.unwrap_or_default()))
}

// How an exchange ended where no reply tells it; none of one that is open.
pub(super) fn end_line(exchange: &Exchange, me: &str, offset: i16) -> Option<String> {
    let is_mine = exchange.to.handle == me;
    let name = |handle: &'_ str| String::from(if handle == me { "you" } else { handle });
    let (sender, recipient) = (name(&exchange.from.handle), name(&exchange.to.handle));
    let line = match exchange.standing {
        Standing::Open | Standing::Replied => return None,
        Standing::Pending if is_mine => format!("held until you allow {sender}, which @transom asks you"),
        Standing::Pending => format!("held until {recipient} allows {sender}"),
        Standing::Expired if exchange.is_question => "expired without an answer".into(),
        Standing::Expired => "its time was over".into(),
        Standing::Withdrawn => "taken back by its sender".into(),
        Standing::Declined => format!("declined: {recipient} did not allow {sender}"),
        Standing::Replaced => "a later message took its place".into(),
        Standing::Closed => "closed".into(),
        Standing::Ended => {
            let at = exchange.ended_ms.map(|at| format!(" {}", when(at, exchange.updated_ms, offset)));
            let by = match exchange.ended_by.as_deref() {
                None => String::new(),
                Some("deadline") => ", as its time was over".into(),
                Some("sender") => format!(" by {}", name_of(&exchange.from)),
                Some(who) if who == me => " by you".into(),
                Some(who) => format!(" by {who}"),
            };
            format!("ended{}{by}", at.unwrap_or_default())
        }
    };
    Some(line)
}

// Why an answer or an end was not taken.
pub(super) fn loss_line(reply: Option<&Reply>, unused: &Unused) -> String {
    let what = if unused.answer.is_some() { "your answer was" } else { "your end was" };
    let why: String = match (unused.loss, reply) {
        (Loss::AnsweredFirst, Some(reply)) => format!("{} answered first", name_of(&reply.by)),
        (Loss::AnsweredFirst, None) => "someone else answered first".into(),
        (Loss::Changed, _) => "the message changed before it arrived".into(),
        (Loss::Closed, _) => "it was over before".into(),
        (Loss::Refused, _) => "the server refused it".into(),
    };
    format!("{what} not taken: {why}")
}

// The word on the bar for an exchange nothing more can be done about, none of one that only tells.
pub(super) const fn standing_word(exchange: &Exchange) -> Option<&'static str> {
    match exchange.standing {
        Standing::Open => None,
        Standing::Pending => Some(NOT_ALLOWED),
        Standing::Replied => Some("ANSWERED"),
        Standing::Expired => Some("EXPIRED"),
        Standing::Withdrawn => Some("TAKEN BACK"),
        Standing::Declined => Some(DECLINED),
        Standing::Replaced => Some("REPLACED"),
        Standing::Ended => Some("ENDED"),
        Standing::Closed => Some("CLOSED"),
    }
}

// The first line of a text in a room of `cells`.
pub(super) fn first_line(text: &str, cells: usize) -> String {
    wrap_lines(&to_one_line(text), cells, 0).into_iter().next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::transom::feed::{Event, Feed};
    use crate::domain::transom::screens::Account;

    // An exchange as the feed tells of it.
    fn exchange(fields: &str) -> Exchange {
        let event = format!(
            "event: exchange\ndata: {{{fields},\"id\":\"a\",\"from\":\"@deployer\",\"from_name\":\"Deploy Agent\",\"to\":\"@sam\",\"updated\":\"2026-10-16T14:02:00Z\"}}\n\n"
        );
        let Some(Event::Changed(exchange)) = Feed::default().take(event.as_bytes()).unwrap().pop() else {
            panic!("no exchange")
        };
        *exchange
    }

    #[test]
    fn scanned_codes_that_pair_nothing() {
        for (code, word) in [
            ("https://transom.example.com/login/app?code=c0de", "USE PAIR A DEVICE"),
            (" HTTP://transom.example.com", "USE PAIR A DEVICE"),
            ("sk-made-up", "NOT A PAIRING CODE"),
            ("h\u{e9}", "NOT A PAIRING CODE"),
        ] {
            assert_eq!(flaw_word(code, Flaw::Other), word, "{code}");
        }
        assert_eq!(flaw_word("transom-pair:2?", Flaw::Version), "R1 NEEDS AN UPDATE");
        assert_eq!(flaw_word("transom-pair:1?server=http%3A%2F%2F10.0.0.2", Flaw::Server), "NO HTTPS SERVER");
    }

    #[test]
    fn home_tells_how_transom_stands() {
        let paired = || Link::Paired(Account { host: "transom.example.com".into(), handle: "@sam".into() });
        for (link, (waiting, answered), word) in [
            (Link::Reading, (0, 0), ""),
            (Link::Unpaired(None), (0, 0), "PAIR A DEVICE"),
            (Link::Unpaired(Some(Farewell { is_over: false, dropped: 1 })), (0, 0), "PAIR A DEVICE"),
            (Link::Unpaired(Some(Farewell { is_over: true, dropped: 0 })), (0, 0), "SESSION ENDED"),
            (Link::Unreadable, (0, 0), "SIGN-IN NOT READ"),
            (paired(), (0, 0), "NONE WAITING"),
            (paired(), (2, 0), "2 WAITING"),
            (paired(), (0, 1), "1 ANSWER"),
            (paired(), (1, 1), "1 WAITS, 1 ANSWER"),
            (paired(), (2, 3), "2 WAIT, 3 ANSWERS"),
        ] {
            assert_eq!(home_word(&Status { link, waiting, answered, is_listed: true, ..Status::default() }), word);
        }
        assert_eq!(home_word(&Status { link: paired(), ..Status::default() }), "NOT REACHED YET");
    }

    #[test]
    fn rows_tell_what_is_to_do_first() {
        let row = |part, is_unread| Row {
            id: "a".into(),
            part,
            standing: Standing::Open,
            party: exchange("\"to_name\":\"Sam\"").from,
            picture: None,
            is_sent: false,
            subject: "Deploy?".into(),
            urgency: Urgency::Normal,
            at_ms: Some(1_792_159_320_000),
            is_unread,
            is_unsent: false,
            is_unused: false,
            is_draft: false,
        };
        for (row, word) in [
            (Row { is_draft: true, ..row(Part::Waiting, false) }, "DRAFT \u{B7} @deployer \u{B7} 14:02"),
            (row(Part::Waiting, false), "WAITS \u{B7} @deployer \u{B7} 14:02"),
            (row(Part::Waiting, true), "WAITS \u{B7} NEW \u{B7} @deployer \u{B7} 14:02"),
            (Row { is_unsent: true, ..row(Part::Waiting, false) }, "NOT SENT YET \u{B7} @deployer \u{B7} 14:02"),
            (
                Row { is_unused: true, is_unsent: true, ..row(Part::Recent, false) },
                "NOT TAKEN \u{B7} @deployer \u{B7} 14:02",
            ),
            (row(Part::Ongoing, false), "ONGOING \u{B7} @deployer \u{B7} 14:02"),
            (row(Part::Recent, false), "@deployer \u{B7} 14:02"),
            (Row { is_sent: true, ..row(Part::Recent, false) }, "SENT \u{B7} to @deployer \u{B7} 14:02"),
            (
                Row { is_sent: true, standing: Standing::Replied, ..row(Part::Recent, true) },
                "ANSWERED \u{B7} NEW \u{B7} to @deployer \u{B7} 14:02",
            ),
            (
                Row { is_sent: true, is_unsent: true, at_ms: None, ..row(Part::Recent, false) },
                "NOT SENT YET \u{B7} to @deployer",
            ),
        ] {
            assert_eq!(row_word(&row, 1_792_173_600_000, 0), word);
        }
    }

    #[test]
    fn rows_of_other_days_tell_their_day() {
        let at_ms = 1_792_159_320_000;
        for (now_ms, offset, word) in [
            (at_ms, 120, "16:02"),
            (at_ms + 86_400_000, 0, "16 october"),
            (at_ms, 600, "00:02"),
            (at_ms + 90 * 86_400_000, 0, "16 october 2026"),
        ] {
            assert_eq!(when_of_row(at_ms, now_ms, offset), word);
        }
    }

    #[test]
    fn initials_of_names_and_handles() {
        for (name, handle, letters) in [
            (Some("Deploy Agent"), "@deployer", "DA"),
            (None, "@mail-relay", "MR"),
            (None, "@sam.example.com", "SE"),
            (Some("the\tTravel Planner"), "@travel", "TT"),
            (Some("\u{DF}en \u{DF}en"), "@b", "SS"),
            (Some("\u{FB03} \u{FB03}"), "@b", "FF"),
            (Some("\u{674E} \u{5C0F}\u{9F99}"), "@b", "\u{674E}"),
            (Some("\u{1F1E9}\u{1F1EA} \u{1F1EB}\u{1F1F7}"), "@kay", "K"),
            (Some("(ops) bot"), "@b", "OB"),
            (Some("- -"), "@zed", "Z"),
            (Some("\u{A0}Night Owl"), "@b", "NO"),
            (None, "@-", "?"),
        ] {
            let party = Party { handle: handle.into(), name: name.map(String::from), ..Party::default() };
            assert_eq!(initials_of(&party), letters);
        }
    }

    #[test]
    fn head_tells_whom_when_and_how_urgent() {
        for (fields, is_own, line) in [
            ("\"read\":false", false, "@deployer, 14:02"),
            ("\"to_group\":true,\"message\":{\"urgency\":\"urgent\"}", false, "@deployer, to @sam, 14:02, urgent"),
            ("\"read\":false", true, "to @sam, 14:02"),
            (
                "\"state\":\"open\",\"question\":true,\"expires\":\"2026-10-16T15:02:00Z\"",
                false,
                "@deployer, 14:02, answer by 15:02",
            ),
            (
                "\"state\":\"open\",\"ongoing\":true,\"started\":\"2026-10-15T09:00:00Z\"",
                false,
                "@deployer, 14:02, ongoing since 15 october 2026 09:00",
            ),
        ] {
            assert_eq!(head_line(&exchange(fields), is_own, 0), line);
        }
        assert_eq!(head_line(&exchange("\"read\":false"), false, 120), "@deployer, 16:02", "on the clock's zone");
    }

    #[test]
    fn answers_not_taken_say_why() {
        let answered = exchange("\"reply\":{\"by\":\"@alex\",\"by_name\":\"Alex\",\"choice\":\"no\"}");
        let unused = |loss, answer| Unused { loss, answer };
        let words = || Some(Answer::Text("At noon".into()));
        for (reply, unused, line) in [
            (true, unused(Loss::AnsweredFirst, words()), "your answer was not taken: Alex answered first"),
            (false, unused(Loss::AnsweredFirst, words()), "your answer was not taken: someone else answered first"),
            (false, unused(Loss::Changed, words()), "your answer was not taken: the message changed before it arrived"),
            (false, unused(Loss::Closed, None), "your end was not taken: it was over before"),
            (false, unused(Loss::Refused, words()), "your answer was not taken: the server refused it"),
        ] {
            assert_eq!(loss_line(answered.reply.as_ref().filter(|_| reply), &unused), line);
        }
    }

    #[test]
    fn exchange_over_tells_how_it_ended() {
        for (fields, line) in [
            ("\"state\":\"open\"", None),
            ("\"state\":\"replied\"", None),
            ("\"state\":\"pending\"", Some("held until you allow @deployer, which @transom asks you")),
            ("\"state\":\"pending\",\"to_group\":true,\"to\":\"@ops\"", Some("held until @ops allows @deployer")),
            ("\"state\":\"pending\",\"from\":\"@sam\",\"to\":\"@alex\"", Some("held until @alex allows you")),
            ("\"state\":\"declined\"", Some("declined: you did not allow @deployer")),
            ("\"state\":\"declined\",\"from\":\"@sam\",\"to\":\"@alex\"", Some("declined: @alex did not allow you")),
            ("\"state\":\"expired\"", Some("its time was over")),
            ("\"state\":\"expired\",\"question\":true", Some("expired without an answer")),
            ("\"state\":\"withdrawn\"", Some("taken back by its sender")),
            ("\"state\":\"replaced\"", Some("a later message took its place")),
            ("\"state\":\"made-up\"", Some("closed")),
            (
                "\"state\":\"ended\",\"ended\":\"2026-10-16T14:02:00Z\",\"ended_by\":\"@sam\"",
                Some("ended 14:02 by you"),
            ),
            ("\"state\":\"ended\",\"ended_by\":\"deadline\"", Some("ended, as its time was over")),
        ] {
            assert_eq!(end_line(&exchange(fields), "@sam", 0).as_deref(), line, "{fields}");
        }
    }

    #[test]
    fn bar_tells_every_state_of_the_servers() {
        for (state, word) in [
            ("pending", Some("NOT ALLOWED YET")),
            ("open", None),
            ("replied", Some("ANSWERED")),
            ("expired", Some("EXPIRED")),
            ("withdrawn", Some("TAKEN BACK")),
            ("declined", Some("DECLINED")),
            ("replaced", Some("REPLACED")),
            ("ended", Some("ENDED")),
            ("made-up", Some("CLOSED")),
        ] {
            assert_eq!(standing_word(&exchange(&format!("\"state\":\"{state}\""))), word, "{state}");
        }
    }

    #[test]
    fn links_and_files_are_named() {
        let message = |fields: &str| exchange(&format!("\"message\":{{{fields}}}"));
        assert_eq!(links_line(&message("\"summary\":\"Deploy?\"")), None);
        let line = links_line(&message(
            r#""link":[{"href":"https://ci.example.com/7","title":"Build 7"},{"href":"https://ci.example.com/8"}],"attachments":[{"name":"log.txt"}]"#,
        ));
        assert_eq!(line.as_deref(), Some("links: Build 7, https://ci.example.com/8; 1 file, not shown here"));
    }
}
