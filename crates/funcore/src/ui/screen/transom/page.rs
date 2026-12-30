//! The page of an exchange: the message, what became of it, and the choices, the draft and the end a click may be for.

mod compose;
#[cfg(test)]
mod tests;

pub(super) use compose::Compose;

use super::stops::{Sight, Span, Stop, turn};
use super::{TransomPage, words};
use crate::base::math::round;
use crate::base::text::to_one_line;
use crate::domain::chat::MAX_TEXT_CHARS;
use crate::domain::paper::rows::{Kind, Row, lay_text, wrap_lines};
use crate::domain::scene::{KEYS, TRANSOM};
use crate::domain::transom::drafts::{self, Chore};
use crate::domain::transom::exchange::{Answer, Party};
use crate::domain::transom::message::{SERVER, is_handle};
use crate::domain::transom::screens::{Command, Detail, Link, Opened, Unused};
use crate::domain::voice::{Bid, Phase};
use crate::gfx::motion::Edge;
use crate::gfx::{Lettering, Rect, Surface};
use crate::ui::edit::{band_foot, band_top};
use crate::ui::field::cut;
use crate::ui::keys::{raise, take_typed};
use crate::ui::kit::{Kit, draw_card, draw_frame};
use crate::ui::robot::Reaction;
use crate::ui::ruler::RULE;
use crate::ui::screen::bar::BarWords;
use crate::ui::screen::typing::KeyboardId;
use crate::ui::screen::voice::VoiceId;
use crate::ui::screen::{FORWARD, Screen, View};
use crate::ui::textroom::max_scroll;
use crate::ui::textroom::talk::{Line, LineKind, to_speaker};
use crate::ui::view::settle::SCROLLING;
use crate::ui::words::{CONNECTING, HOLD_TO_TALK, VOICE, cause_word};
use crate::ui::{HOLD_TO_TALK_NS, Ui};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

const GONE: &str = "NO LONGER THERE";
const CHANGED: &str = "MESSAGE CHANGED";
const NOT_SENT_YET: &str = "NOT SENT YET";
const TYPE_AN_ANSWER: &str = "TYPE AN ANSWER";
const NO_ROOM: &str = "NO ROOM FOR MORE";
const CLICK_TO_ANSWER: &str = "CLICK TO ANSWER";
const CLICK_TO_SEND: &str = "CLICK TO SEND";
const CLICK_TO_END: &str = "CLICK TO END IT";
const CLICK_AGAIN_TO_END: &str = "CLICK AGAIN TO END";
const CLICK_TO_TRY: &str = "CLICK TO TRY AGAIN";
const CLICK_TO_LET_GO: &str = "CLICK TO LET GO";
const TURN_TO_READ_ON: &str = "TURN TO READ ON";
const RECORDING_WAITS: &str = "A RECORDING WAITS";
const GONE_NOTE: &str = "the message is no longer there";
const LET_GO: &str = "Let go of it";
const UNUSED_NOTE: &str = "your answer above is forgotten";
const UNUSED_END_NOTE: &str = "this note is taken away";
const FORGET: &str = "Let go of a recording";
const CHANGED_NOTE: &str = "the message changed: read it before you answer";
const UNSENT_NOTE: &str = "not sent yet";
const UNSENT_END: &str = "the end is not sent yet";
const DRAFT_NOTE: &str = "draft, not sent";
const LATE_NOTE: &str = "draft, too late to send";
const END_IT: &str = "End it";
const END_ARMED: &str = "Click again to end it";
const END_NOTE: &str = "it is over for everyone";
const TRY_AGAIN: &str = "Try again";
const NEW_MESSAGE: &str = "New message";
const CLICK_TO_WRITE: &str = "CLICK TO WRITE";
const CHOICE_MARK: &str = "\u{2022} ";
const AFTER_LABEL: &str = ": ";
// How long a draft that chose itself takes no click: one meant for what stood there before sends nothing unread.
const UNREAD_NS: u64 = 1_000_000_000;
// The letters of a sender's name a line in the theme that names its speakers has room for.
const SPEAKER_LETTERS: usize = 10;

// An answer in words that was not sent: the exchange it is to, the revision of it that the owner had read, what it says, and whether all of that is the robot's.
pub(super) struct Draft {
    pub(super) id: String,
    revision: u64,
    words: String,
    is_robots: bool,
}

// The exchange whose page shows.
#[derive(Default)]
pub(super) struct Open {
    pub(super) id: String,
    detail: Option<Detail>,
    is_gone: bool,
    // The answer to it that was not taken, where the exchange is gone.
    lost: Option<Unused>,
    chosen: Option<Stop>,
    // When the draft was chosen as it came, not by the wheel.
    came_ns: Option<u64>,
    // The next click on the line that ends the exchange does.
    is_end_armed: bool,
    // It changed while the owner was about to answer.
    is_changed: bool,
    // The answer the robot drafted, with the revision it is to, until the exchange is there to hold it.
    awaited: Option<(u64, Answer)>,
}

// What a stop shows on the page: its rows, the dim ones behind the others.
pub(super) struct Block {
    span: Span,
    rows: Vec<(String, bool)>,
}

// Words that came back from an exchange that still takes an answer stand as its draft.
fn is_draft_again(detail: &Detail) -> bool {
    detail.can_answer && detail.unused.as_ref().is_some_and(|unused| matches!(unused.answer, Some(Answer::Text(_))))
}

impl Ui {
    pub(in crate::ui) fn does_exchange_show(&self) -> bool {
        self.screen == Some(Screen::Transom(TransomPage::Exchange))
    }

    fn can_answer(&self) -> bool {
        self.transom.open.detail.as_ref().is_some_and(|detail| detail.can_answer)
    }

    // True where words may be said or typed: an answer, or a message that is not sent.
    fn takes_words(&self) -> bool {
        self.can_answer() || self.can_compose()
    }

    // True while the button's hold is heard: an exchange that takes an answer or a message being written shows, its keys down, and nothing said to another waits to be written down, which a new recording would take the place of.
    pub(in crate::ui::screen) fn does_exchange_hear(&self) -> bool {
        !self.transom.is_typing && self.takes_words() && !self.has_other_kept()
    }

    fn has_other_kept(&self) -> bool {
        self.transom.kept.as_ref().is_some_and(|kept| kept.exchange != self.transom.open.id)
    }

    fn kept_draft(&self) -> Option<&Draft> {
        self.transom.drafts.iter().find(|draft| draft.id == self.transom.open.id)
    }

    // The draft of the exchange that shows, or the answer that came back because the message had changed.
    fn draft(&self) -> Option<(&str, bool)> {
        let open = &self.transom.open;
        let revision = open.detail.as_ref()?.exchange.revision;
        if let Some(draft) = self.kept_draft() {
            return Some((draft.words.as_str(), draft.revision != revision));
        }
        match &open.detail.as_ref()?.unused.as_ref()?.answer {
            Some(Answer::Text(words)) => Some((words, true)),
            _ => None,
        }
    }

    fn keep_draft(&mut self, draft: Draft) {
        self.transom.drafts.retain(|kept| kept.id != draft.id);
        self.transom.drafts.push(draft);
    }

    fn has_kept(&self) -> bool {
        self.takes_words() && self.transom.kept.as_ref().is_some_and(|kept| kept.exchange == self.transom.open.id)
    }

    // A recording is tried again only while nothing is said or written down, which each try is paid for.
    fn can_try_again(&self) -> bool {
        self.has_kept() && !self.transom.voice.keeps_awake()
    }

    fn open_exchange(&mut self, id: String) {
        // A message begun and left without a word is none.
        self.transom.messages.retain(|message| message.id == id || message.has_any());
        // The threads tell again what showed last only where it changes.
        let detail = self.transom.open.detail.take().filter(|_| self.transom.open.id == id);
        self.transom.open = Open { id, detail, ..Open::default() };
        (self.transom.is_typing, self.transom.pressed) = (false, None);
        if !self.transom.voice.phase.is_working() {
            self.transom.voice.phase = Phase::Idle;
        }
        self.screen = Some(Screen::Transom(TransomPage::Exchange));
        self.transom.room.at = 0;
        self.lay_exchange();
        self.land_exchange();
        self.transom.room.plate.make_room(self.ruler.room_size());
    }

    // Takes the exchange anew as it stands. One of another revision under a chosen stop, a draft or an answer being typed or said lets go of the choice and says so; the draft stays.
    pub(super) fn take_opened(&mut self, opened: Opened, now_ns: u64) {
        if !self.does_exchange_show() {
            return;
        }
        match opened {
            Opened::Gone(lost) => {
                (self.transom.open.detail, self.transom.open.is_gone, self.transom.open.lost) = (None, true, lost);
            }
            Opened::Here(detail) if detail.exchange.id != self.transom.open.id => return,
            Opened::Here(detail) => {
                let is_held = self.transom.open.chosen.is_some()
                    || self.transom.is_typing
                    || self.transom.voice.keeps_awake()
                    || self.draft().is_some();
                let previous = self.transom.open.detail.as_ref().map(|detail| detail.exchange.revision);
                if previous.is_some_and(|previous| previous != detail.exchange.revision) {
                    self.clear_choice();
                    self.transom.open.is_changed |= is_held;
                }
                (self.transom.open.detail, self.transom.open.is_gone) = (Some(*detail), false);
            }
        }
        if !self.can_answer() {
            self.close_answer();
        }
        self.place_awaited(now_ns);
        self.lay_exchange();
    }

    // Nothing more can be answered: what was being typed stays as a draft, and a recording is let go.
    fn close_answer(&mut self) {
        self.transom.open.is_changed = false;
        if self.transom.voice.discard(&mut self.transom.bids) {
            self.hold_start = None;
        }
        self.keep_typed();
    }

    // What is being typed stays as a draft, under the words of an earlier one. It is to the message as it shows, but for one that changed under it.
    fn keep_typed(&mut self) {
        if !core::mem::take(&mut self.transom.is_typing) {
            return;
        }
        let typed = take_typed(&mut self.transom.keys);
        if self.composed().is_some() {
            return self.write_message(typed.unwrap_or_default());
        }
        let Some(typed) = typed else { return };
        let row = self.transom.open.detail.as_ref().map(|detail| detail.exchange.revision);
        let revision = row.filter(|_| !self.transom.open.is_changed).unwrap_or(0);
        let (revision, words) = match self.draft() {
            Some((words, is_stale)) => (if is_stale { 0 } else { revision }, format!("{words}\n{typed}")),
            None => (revision, typed),
        };
        self.keep_draft(Draft { id: self.transom.open.id.clone(), revision, words, is_robots: false });
    }

    // Shows the page from its top on, a stop chosen on it only where all of the page down to the stop's foot shows at once: a click then sends nothing the owner has not seen.
    fn show_to(&mut self, stop: Stop, now_ns: u64) {
        self.clear_choice();
        self.transom.room.at = 0;
        self.lay_exchange();
        let sight = self.exchange_view();
        if self.transom.blocks.iter().any(|block| block.span.stop == stop && sight.has_foot_of(block.span)) {
            (self.transom.open.chosen, self.transom.open.came_ns) = (Some(stop), Some(now_ns));
        }
        self.transom.room.plate.key = None;
    }

    // True while the stop chosen goes on under the room: it is read on before a click does anything.
    fn is_choice_cut(&self) -> bool {
        let (chosen, sight) = (self.transom.open.chosen, self.exchange_view());
        let mut spans = self.transom.blocks.iter().map(|block| block.span);
        spans.any(|span| Some(span.stop) == chosen && !sight.has_foot_of(span))
    }

    fn clear_choice(&mut self) {
        let open = &mut self.transom.open;
        (open.chosen, open.came_ns, open.is_end_armed, self.transom.pressed) = (None, None, false, None);
    }

    fn lay_exchange(&mut self) {
        let (mut lines, mut top) = (core::mem::take(&mut self.transom.lines), 0);
        lines.clear();
        let mut blocks = Vec::new();
        let me = match &self.transom.status.link {
            Link::Paired(account) => account.handle.as_str(),
            _ => "",
        };
        let (mut speaker, mut title) = (String::new(), String::from(TRANSOM));
        if let Some(detail) = &self.transom.open.detail {
            let is_own = detail.exchange.from.handle == me;
            let party = if is_own { &detail.exchange.to } else { &detail.exchange.from };
            let name = words::name_of(party);
            (speaker, title) = (to_speaker(cut(name, SPEAKER_LETTERS)), name.to_uppercase());
            self.lay_message(detail, (is_own, &speaker), &mut lines, &mut top);
            self.lay_outcome(detail, (me, &speaker), &mut lines, &mut top);
            self.lay_stops(detail, &mut blocks, &mut top);
        } else if let Some(message) = self.composed() {
            title = message.title();
            self.lay_message_page(message, &mut lines, &mut blocks, &mut top);
        } else if self.transom.open.is_gone {
            self.lay_gone(&mut lines, &mut blocks, &mut top);
        }
        if self.transom.voice.is_listening() {
            self.talk_form().push_meter(&mut lines, &mut top);
        }
        let transom = &mut self.transom;
        (transom.lines, transom.blocks, transom.height) = (lines, blocks, top);
        (transom.speaker, transom.title) = (speaker, title);
        transom.room.plate.key = None;
        let chosen = transom.open.chosen;
        if transom.blocks.iter().all(|block| Some(block.span.stop) != chosen) {
            self.clear_choice();
        }
        let sight = self.exchange_view();
        let span = self.transom.blocks.iter().map(|block| block.span).find(|span| Some(span.stop) == chosen);
        self.transom.room.at = span.map_or_else(|| sight.at.min(sight.end), |span| sight.showing(span));
    }

    // An exchange that is gone, with what the owner had answered to it.
    fn lay_gone(&self, lines: &mut Vec<Line>, blocks: &mut Vec<Block>, top: &mut i32) {
        let talk = self.talk_form();
        talk.lay(GONE_NOTE, (LineKind::Note, ""), true, lines, top);
        let Some(lost) = &self.transom.open.lost else { return };
        if let Some(answer) = &lost.answer {
            talk.lay(&words::answer_words(&[], answer), (LineKind::You, ""), false, lines, top);
        }
        talk.lay(&words::loss_line(None, lost), (LineKind::Note, ""), true, lines, top);
        self.push_let_go(lost, blocks, top);
    }

    fn push_let_go(&self, unused: &Unused, blocks: &mut Vec<Block>, top: &mut i32) {
        let note = if unused.answer.is_some() { UNUSED_NOTE } else { UNUSED_END_NOTE };
        self.push_stop(blocks, top, Stop::LetGo, (LET_GO, Some(note)));
    }

    // Whom it is from, when, what it says and where it points.
    fn lay_message(&self, detail: &Detail, (is_own, speaker): (bool, &str), lines: &mut Vec<Line>, top: &mut i32) {
        let (exchange, offset, talk) = (&detail.exchange, self.settings.offset, self.talk_form());
        let (kind, side) = if is_own { (LineKind::You, LineKind::Note) } else { (LineKind::Robot, LineKind::Aside) };
        talk.lay_day(&words::day_of(exchange, offset), lines, top);
        talk.lay(&words::head_line(exchange, is_own, offset), (side, speaker), true, lines, top);
        let has_body = !exchange.body.trim().is_empty();
        // A body without a summary says all there is.
        if !has_body || !exchange.summary.is_empty() {
            talk.lay(words::summary_of(&exchange.summary), (kind, speaker), false, lines, top);
        }
        if has_body {
            talk.push(lines, top, kind, Row::gap());
            let (cells, heading_cells) = talk.cells(kind, speaker);
            for row in lay_text(&exchange.body, cells, heading_cells) {
                talk.push(lines, top, kind, row);
            }
        }
        if let Some(links) = words::links_line(exchange) {
            talk.lay(&links, (side, speaker), true, lines, top);
        }
        if let Some(prompt) = &exchange.prompt {
            talk.lay(prompt, (kind, speaker), false, lines, top);
        }
        // The choices of an exchange that takes no answer are told as they were put.
        if !detail.can_answer {
            for choice in &exchange.choices {
                let mut words = format!("{CHOICE_MARK}{}", choice.label);
                if let Some(description) = &choice.description {
                    words.push_str(AFTER_LABEL);
                    words.push_str(description);
                }
                talk.lay(&words, (side, speaker), false, lines, top);
            }
        }
    }

    // The reply or how it ended, the owner's own answer on its way or not taken, and that the message changed.
    fn lay_outcome(&self, detail: &Detail, (me, speaker): (&str, &str), lines: &mut Vec<Line>, top: &mut i32) {
        let (exchange, offset, talk) = (&detail.exchange, self.settings.offset, self.talk_form());
        let (you, note) = ((LineKind::You, speaker), (LineKind::Note, speaker));
        let mut tell = |words: &str, side: (LineKind, &str), is_stressed: bool| {
            talk.lay(words, side, is_stressed, lines, top);
        };
        if let Some(line) = words::reply_line(exchange, me, offset) {
            tell(&line, note, true);
        }
        // Someone else's of a group stands without the name the page goes by.
        let kind = match &exchange.reply {
            Some(reply) if reply.by.handle == me => LineKind::You,
            Some(reply) if exchange.from.handle == me && reply.by.handle == exchange.to.handle => LineKind::Robot,
            _ => LineKind::Aside,
        };
        if let Some(label) = words::reply_choice(exchange) {
            tell(&label, (kind, speaker), false);
        }
        if let Some(text) = exchange.reply.as_ref().and_then(|reply| reply.text.as_deref()) {
            talk.push(lines, top, kind, Row::gap());
            let (cells, heading_cells) = talk.cells(kind, speaker);
            for row in lay_text(text, cells, heading_cells) {
                talk.push(lines, top, kind, row);
            }
        }
        let mut tell = |words: &str, side: (LineKind, &str), is_stressed: bool| {
            talk.lay(words, side, is_stressed, lines, top);
        };
        if let Some(line) = words::end_line(exchange, me, offset) {
            tell(&line, note, true);
        }
        if let Some(answer) = &detail.sending {
            tell(&words::answer_words(&exchange.choices, answer), you, false);
            tell(UNSENT_NOTE, note, true);
        }
        if detail.is_ending {
            tell(UNSENT_END, note, true);
        }
        if let Some(unused) = &detail.unused {
            if let Some(answer) = unused.answer.as_ref().filter(|_| !is_draft_again(detail)) {
                tell(&words::answer_words(&exchange.choices, answer), you, false);
            }
            tell(&words::loss_line(exchange.reply.as_ref(), unused), note, true);
        }
        if let Some(draft) = self.kept_draft().filter(|_| !detail.can_answer) {
            tell(&draft.words, you, true);
            tell(LATE_NOTE, note, true);
        }
        if self.is_answer_stale() && detail.unused.is_none() {
            tell(CHANGED_NOTE, note, true);
        }
    }

    // True where the message changed since the owner chose, wrote or began an answer.
    fn is_answer_stale(&self) -> bool {
        self.can_answer() && (self.transom.open.is_changed || self.draft().is_some_and(|draft| draft.1))
    }

    fn lay_stops(&self, detail: &Detail, blocks: &mut Vec<Block>, top: &mut i32) {
        if detail.can_answer {
            for (at, choice) in detail.exchange.choices.iter().enumerate() {
                self.push_stop(blocks, top, Stop::Choice(at), (&choice.label, choice.description.as_deref()));
            }
        }
        if detail.can_end {
            let label = if self.transom.open.is_end_armed { END_ARMED } else { END_IT };
            self.push_stop(blocks, top, Stop::End, (label, Some(END_NOTE)));
        }
        if let Some((draft, _)) = self.draft().filter(|_| detail.can_answer) {
            self.push_stop(blocks, top, Stop::Draft, (draft, Some(DRAFT_NOTE)));
        }
        self.push_kept(blocks, top);
        if let Some(unused) = detail.unused.as_ref().filter(|_| !is_draft_again(detail)) {
            self.push_let_go(unused, blocks, top);
        }
        if let Some(party) = self.other_party() {
            let note = format!("to {}", words::name_of(party));
            self.push_stop(blocks, top, Stop::New, (NEW_MESSAGE, Some(&note)));
        }
    }

    // Whom the exchange that shows is with, where the owner can write to them.
    fn other_party(&self) -> Option<&Party> {
        let exchange = &self.transom.open.detail.as_ref()?.exchange;
        let Link::Paired(account) = &self.transom.status.link else { return None };
        let party = if exchange.from.handle == account.handle { &exchange.to } else { &exchange.from };
        let can_write = party.handle != account.handle && party.handle != SERVER && is_handle(&party.handle);
        can_write.then_some(party)
    }

    // The recording that is not written down: one for this page to try again, one for another to let go of.
    fn push_kept(&self, blocks: &mut Vec<Block>, top: &mut i32) {
        if let Some(kept) = self.transom.kept.as_ref().filter(|_| self.can_try_again()) {
            let note = format!("what you said, {} s, is not written down", kept.seconds);
            self.push_stop(blocks, top, Stop::Retry, (TRY_AGAIN, Some(&note)));
        }
        if let Some(kept) = self.transom.kept.as_ref().filter(|_| self.takes_words() && self.has_other_kept()) {
            let note = format!("{} s said to another message, not written down yet", kept.seconds);
            self.push_stop(blocks, top, Stop::Forget, (FORGET, Some(&note)));
        }
    }

    // How far a stop's rows stand in from its edges.
    fn stop_pads(&self) -> (i32, i32) {
        (self.ruler.gap, self.ruler.gap / 2)
    }

    fn push_stop(
        &self,
        blocks: &mut Vec<Block>,
        top: &mut i32,
        stop: Stop,
        (label, description): (&str, Option<&str>),
    ) {
        let (inset, pad) = self.stop_pads();
        let cells = self.ruler.body.cells(self.ruler.under_bar().w - 2 * inset).max(1);
        let wrapped = |text: &str, is_dim: bool| {
            let parts = text.split('\n').flat_map(|part| wrap_lines(part, cells, 0));
            parts.map(|line| (line, is_dim)).collect::<Vec<_>>()
        };
        let mut rows = wrapped(label, false);
        rows.extend(description.map(|description| wrapped(description, true)).unwrap_or_default());
        // The first stands apart from the message, the others by half as much.
        *top += if blocks.is_empty() { Kind::Gap.height(self.ruler.small(), self.ruler.large()) } else { pad };
        let foot = *top + 2 * pad + rows.len() as i32 * self.ruler.small();
        blocks.push(Block { span: Span { stop, top: *top, foot }, rows });
        *top = foot;
    }

    pub(in crate::ui) fn ready_exchange(&mut self) {
        let offset = self.exchange_offset();
        let mut plate = core::mem::take(&mut self.transom.room.plate);
        let distance = plate.key.map(|key| offset - key);
        let (form, rows) = (self.talk_form(), (&self.transom.lines[..], self.transom.speaker.as_str(), &[][..]));
        let (room, origin) = (self.exchange_rest_room(), self.ruler.bar());
        plate.ready(&form.kit, (offset, distance, None), |surface, shift| {
            form.paint(surface, rows, room, origin - shift, offset);
            for block in &self.transom.blocks {
                self.paint_stop(surface, &form.kit, block, (room, origin - shift - offset));
            }
        });
        self.transom.room.plate = plate;
    }

    fn paint_stop(&self, surface: &mut Surface<'_>, kit: &Kit<'_>, block: &Block, (room, origin): (Rect, i32)) {
        let ((inset, pad), roles, span) = (self.stop_pads(), kit.roles, block.span);
        let area = Rect::new(room.x, origin + span.top, room.w, span.foot - span.top);
        if area.bottom() <= 0 || area.y >= surface.height() {
            return;
        }
        let is_chosen = self.transom.open.chosen == Some(span.stop);
        let (text, dim) = match (is_chosen, self.does_cut()) {
            (true, true) => {
                surface.fill(area, roles.content);
                (roles.background, roles.background)
            }
            (true, false) => {
                draw_card(surface, area, roles.content_surface());
                draw_frame(surface, area, 2 * RULE, roles.content);
                (roles.content, roles.content)
            }
            (false, _) => {
                draw_frame(surface, area, RULE, roles.rule);
                (roles.content, roles.content_dim)
            }
        };
        let whole = surface.bounds();
        for (at, (line, is_dim)) in block.rows.iter().enumerate() {
            let place = (area.x + inset, area.y + pad + at as i32 * self.ruler.small());
            let colour = if *is_dim { dim } else { text };
            surface.text(whole, &kit.ruler.body, place, line, colour, 1, Lettering::default());
        }
    }

    fn exchange_rest_room(&self) -> Rect {
        let is_up = self.keys_up() == Some(KeyboardId::Transom);
        let foot = if is_up { band_top(&self.ruler, &self.transom.keys) } else { self.voice_foot() };
        self.room_down_to(self.ruler.under_bar().y, foot.min(self.ruler.under_bar().bottom()))
    }

    pub(in crate::ui) fn exchange_visible_room(&self) -> Rect {
        let foot = band_foot(&self.ruler, &self.transom.keys, self.transom.band.at);
        self.room_down_to(self.ruler.under_bar().y, foot.min(self.voice_foot()))
    }

    // A page shorter than its room stands where the theme's texts do.
    fn exchange_offset(&self) -> i32 {
        round(self.transom.room.scroll.at) - self.room_lift(self.exchange_rest_room(), self.transom.height)
    }

    pub(in crate::ui) fn exchange_room(&self) -> (Rect, i32, i32) {
        (self.exchange_visible_room(), self.transom.height, self.exchange_offset())
    }

    // Where the microphone's level stands: the room at rest, and the top of the page's last row, which is the level's.
    pub(in crate::ui) fn exchange_meter(&self) -> Option<(Rect, i32)> {
        let line = self.transom.lines.last().filter(|line| line.kind == LineKind::Meter)?;
        Some((self.exchange_rest_room(), self.ruler.bar() + line.top - self.exchange_offset()))
    }

    pub(in crate::ui) fn exchange_aim(&self) -> f32 {
        self.transom.room.at as f32
    }

    fn exchange_view(&self) -> Sight {
        let room = self.exchange_rest_room();
        Sight {
            at: self.transom.room.at,
            height: room.h,
            step: self.read_step(),
            end: max_scroll(self.transom.height, room),
        }
    }

    // The wheel reads on, then goes through the stops, as every page read from its top scrolls.
    pub(in crate::ui::screen) fn wheel_exchange(&mut self, detents: i32) {
        let spans: Vec<Span> = self.transom.blocks.iter().map(|block| block.span).collect();
        // With the keys up the wheel only scrolls: what is chosen could not be seen to be.
        let spans = if self.transom.is_typing { &[][..] } else { &spans[..] };
        let before = (self.transom.open.chosen, self.transom.room.at);
        let (chosen, at) = turn(spans, before.0, self.exchange_view(), detents < 0);
        if (chosen, at) == before && !self.transom.open.is_end_armed {
            let swing = detents.signum() as f32 * SCROLLING.launch_speed(self.ruler.gap as f32);
            self.transom.room.scroll.speed -= swing;
            return;
        }
        (self.transom.open.chosen, self.transom.open.came_ns, self.transom.room.at) = (chosen, None, at);
        if core::mem::take(&mut self.transom.open.is_end_armed) {
            self.lay_exchange();
        }
        self.transom.room.plate.key = None;
    }

    pub(in crate::ui::screen) fn press_exchange(&mut self, now_ns: u64) {
        self.hold_start = Some(now_ns);
        let is_unread = self.transom.open.came_ns.is_some_and(|came_ns| now_ns.saturating_sub(came_ns) < UNREAD_NS);
        self.transom.pressed = self.transom.open.chosen.filter(|_| !is_unread && !self.is_choice_cut());
        if self.does_exchange_hear() {
            let revision = self.transom.open.detail.as_ref().map_or(0, |detail| detail.exchange.revision);
            self.transom.saying = Some((self.transom.open.id.clone(), revision));
            self.transom.voice.listen(&mut self.transom.bids);
        }
    }

    pub(in crate::ui::screen) fn release_exchange(&mut self, now_ns: u64) {
        let hold_ns = self.hold_start.take().map(|start_ns| now_ns.saturating_sub(start_ns));
        let pressed = self.transom.pressed.take();
        if self.transom.is_typing {
            // A hold is meant to talk, which the keys do not hear.
            if hold_ns.is_some_and(|hold_ns| hold_ns < HOLD_TO_TALK_NS) && self.transom.keys.ask_done() {
                self.send_typed_answer(now_ns);
            }
            return;
        }
        if hold_ns.is_none_or(|hold_ns| hold_ns >= HOLD_TO_TALK_NS) {
            if self.transom.voice.is_talking {
                self.transom.said = self.transom.saying.take();
            }
            self.transom.voice.send(&mut self.transom.bids);
            // What was said is the answer now, and is chosen once it is written down where the wheel has chosen nothing since.
            self.clear_choice();
            self.lay_exchange();
            return;
        }
        self.transom.voice.discard(&mut self.transom.bids);
        // What was chosen as the button went down is what the click is for.
        match pressed.filter(|_| pressed == self.transom.open.chosen) {
            Some(stop) => self.click_stop(stop, now_ns),
            None => self.transom.room.scroll.speed -= SCROLLING.launch_speed(self.ruler.gap as f32),
        }
    }

    fn click_stop(&mut self, stop: Stop, now_ns: u64) {
        match stop {
            Stop::LetGo if self.composed().is_some() => {
                self.drop_message();
                return;
            }
            Stop::LetGo => return self.let_go_unused(),
            Stop::Forget => {
                self.let_go_kept();
                self.clear_choice();
                return self.lay_exchange();
            }
            // It is chosen again if the try fails: a second click meanwhile pays for none.
            Stop::Retry => {
                self.transom.bids.push(Bid::Job(Chore::Retry));
                self.clear_choice();
                self.transom.room.plate.key = None;
                return;
            }
            Stop::New => {
                if let Some(party) = self.other_party().cloned() {
                    self.depart(FORWARD);
                    self.leave_exchange();
                    self.open_message(party);
                }
                return;
            }
            _ => {}
        }
        if self.composed().is_some() {
            return self.click_message_stop(stop, now_ns);
        }
        let Some(detail) = &self.transom.open.detail else { return };
        match stop {
            Stop::Choice(at) => {
                if let Some(choice) = detail.exchange.choices.get(at) {
                    let answer = Answer::Choice(choice.key.clone());
                    self.send_answer(answer, now_ns);
                }
            }
            Stop::Draft => {
                if let Some(words) = self.draft().map(|draft| String::from(draft.0)) {
                    self.send_answer(Answer::Text(words), now_ns);
                }
            }
            Stop::End if self.transom.open.is_end_armed && !self.is_rearmed(now_ns) => {}
            Stop::End if self.transom.open.is_end_armed => {
                self.transom.commands.push(Command::End(self.transom.open.id.clone()));
                self.clear_choice();
                if let Some(detail) = &mut self.transom.open.detail {
                    (detail.can_end, detail.is_ending) = (false, true);
                }
                self.lay_exchange();
                self.react(Reaction::Nod, now_ns);
            }
            Stop::End => {
                (self.transom.open.is_end_armed, self.transom.armed_ns) = (true, now_ns);
                self.lay_exchange();
            }
            _ => {}
        }
    }

    // The answer that was not taken is told no more, once the threads have taken that.
    fn let_go_unused(&mut self) {
        let open = &mut self.transom.open;
        open.lost = None;
        if let Some(detail) = &mut open.detail {
            detail.unused = None;
        }
        self.transom.commands.push(Command::LetGo(self.transom.open.id.clone()));
        self.clear_choice();
        self.lay_exchange();
    }

    fn let_go_kept(&mut self) {
        self.transom.kept = None;
        self.transom.bids.push(Bid::Job(Chore::LetGo));
    }

    // Answers the message as it shows, once: nothing is left to choose until the threads tell what came of it.
    fn send_answer(&mut self, answer: Answer, now_ns: u64) {
        self.clear_choice();
        self.transom.open.is_changed = false;
        let Some(detail) = self.transom.open.detail.as_mut().filter(|detail| detail.can_answer) else { return };
        let (id, revision) = (self.transom.open.id.clone(), detail.exchange.revision);
        (detail.can_answer, detail.unused, detail.sending) = (false, None, Some(answer.clone()));
        self.transom.drafts.retain(|draft| draft.id != id);
        if self.transom.kept.as_ref().is_some_and(|kept| kept.exchange == id) {
            self.transom.bids.push(Bid::Job(Chore::LetGo));
        }
        self.transom.commands.push(Command::Answer { id, revision, answer });
        self.lay_exchange();
        // The foot of the page tells what became of the answer.
        self.transom.room.at = self.exchange_view().end;
        self.react(Reaction::Nod, now_ns);
    }

    // The words typed go out, but as a draft where the message changed under them.
    pub(in crate::ui::screen) fn send_typed_answer(&mut self, now_ns: u64) {
        // A message typed is shown before a click sends it.
        if self.composed().is_some() {
            self.keep_typed();
            return self.show_to(Stop::Send, now_ns);
        }
        if self.transom.open.is_changed {
            self.keep_typed();
            return self.lay_exchange();
        }
        let Some(words) = take_typed(&mut self.transom.keys) else { return };
        self.transom.is_typing = false;
        self.send_answer(Answer::Text(words), now_ns);
    }

    // The keys rise only where an answer is taken, to the message as it shows then; as they go, what was typed stays as a draft.
    pub(in crate::ui::screen) fn toggle_exchange_keys(&mut self, now_ns: u64) {
        if !self.transom.is_typing && !self.takes_words() {
            return;
        }
        if self.transom.voice.discard(&mut self.transom.bids) {
            self.hold_start = None;
        }
        self.clear_choice();
        if self.transom.is_typing {
            self.keep_typed();
        } else {
            (self.transom.is_typing, self.transom.open.is_changed) = (true, false);
        }
        // A message is changed where an answer is only added to, and one longer than the keys take is not cut short.
        let words = self.composed_words().map(to_one_line).unwrap_or_default();
        raise(&mut self.transom.keys, self.transom.is_typing, MAX_TEXT_CHARS.max(words.chars().count()));
        if self.transom.is_typing && !words.is_empty() {
            self.transom.keys.set_text(&words);
        }
        self.lay_exchange();
        // The end of the message, which the answer is to, stays in view over the keys.
        let sight = self.exchange_view();
        self.transom.room.at = if self.transom.is_typing { sight.end } else { sight.at.min(sight.end) };
        self.transom.room.plate.key = None;
        self.hush_robot(self.transom.is_typing, now_ns);
    }

    // Lets go of the draft that shows, else of the recording that waits for another try; true where there was one.
    pub(in crate::ui::screen) fn drop_answer(&mut self) -> bool {
        if !self.does_exchange_show() || self.transom.is_typing {
            return false;
        }
        let can_answer = self.can_answer();
        // One the server did not take goes only by its own line.
        if self.composed().is_some_and(|message| !message.is_refused()) && self.drop_message() {
            return true;
        }
        if self.kept_draft().is_some() || can_answer && self.draft().is_some() {
            let id = self.transom.open.id.clone();
            self.transom.drafts.retain(|draft| draft.id != id);
            // An answer that came back is let go of with it.
            if can_answer && self.draft().is_some() {
                self.let_go_unused();
            }
        } else if self.can_try_again() {
            self.let_go_kept();
        } else {
            return false;
        }
        self.lay_exchange();
        true
    }

    pub(in crate::ui) fn leave_exchange(&mut self) {
        if self.does_exchange_show() {
            self.let_go_answer();
        }
    }

    // An exchange holds nothing on once it shows no more, whatever took its place.
    pub(in crate::ui) fn let_go_transom(&mut self) {
        if !self.does_exchange_show() {
            self.let_go_answer();
        }
    }

    // A recording that runs is given up, the button let go clicks nothing, and what was being typed is a draft; nothing is chosen as the page shows again.
    pub(in crate::ui) fn let_go_answer(&mut self) {
        self.transom.voice.discard(&mut self.transom.bids);
        self.transom.pressed = None;
        if self.transom.is_typing || self.transom.open.chosen.is_some() {
            self.keep_typed();
            self.clear_choice();
            self.lay_exchange();
        }
    }

    /// Takes a said answer's phase, its draft and the recording kept for another try; true if the screen changed.
    #[must_use]
    pub fn take_transom_draft(&mut self, report: drafts::Report, now_ns: u64) -> bool {
        let drafts::Report { phase, draft, kept } = report;
        let was_listening = self.transom.voice.is_listening();
        let has_new_phase = self.take_phase(VoiceId::Transom, phase, now_ns);
        let mut has_changed =
            has_new_phase || self.transom.voice.is_listening() != was_listening || kept != self.transom.kept;
        self.transom.kept = kept;
        if has_changed && self.can_try_again() && !self.transom.is_typing && self.transom.open.chosen.is_none() {
            self.transom.open.chosen = Some(Stop::Retry);
        }
        if let Some(draft) = draft {
            has_changed = true;
            self.take_said(draft, now_ns);
            self.follow_drafts();
        }
        if has_changed && self.does_exchange_show() {
            self.lay_exchange();
        }
        has_changed && self.does_exchange_show()
    }

    // What was said waits for a click, chosen where its exchange shows as it stood when the owner began to speak.
    fn take_said(&mut self, draft: drafts::Draft, now_ns: u64) {
        if self.transom.messages.iter().any(|message| message.id == draft.exchange) {
            return self.take_said_message(draft, now_ns);
        }
        let is_shown = self.does_exchange_show() && self.transom.open.id == draft.exchange;
        let row = self.transom.open.detail.as_ref().filter(|_| is_shown).map(|detail| detail.exchange.revision);
        let said = self.transom.said.as_ref().filter(|said| said.0 == draft.exchange);
        let revision = said.map_or(0, |said| said.1);
        self.keep_draft(Draft { id: draft.exchange, revision, words: draft.words, is_robots: false });
        if !is_shown {
            return;
        }
        // A choice the owner stands on is theirs: a click meant for it sends nothing else, the new words in the place of the old no more than another answer.
        match self.transom.open.chosen {
            Some(Stop::Draft) => self.clear_choice(),
            None | Some(Stop::Retry) if row == Some(revision) && self.can_answer() && !self.transom.is_typing => {
                (self.transom.open.chosen, self.transom.open.came_ns) = (Some(Stop::Draft), Some(now_ns));
            }
            _ => {}
        }
        self.react(Reaction::Nod, now_ns);
    }

    pub(in crate::ui) fn land_exchange(&mut self) {
        self.transom.keys.land();
        (self.transom.room.scroll, self.transom.band) =
            (Edge::still(self.exchange_aim()), Edge::still(self.band_aim_of(KeyboardId::Transom)));
        self.transom.room.plate.land();
    }

    // The word under the name: what the voice does, else what a click would do, else what is to know.
    fn write_exchange_word(&self, now_ns: u64, text: &mut String) {
        let (transom, open) = (&self.transom, &self.transom.open);
        // Why a recording came to nothing gives way to what a click would do.
        let is_told = match (transom.voice.phase, open.chosen) {
            (Phase::Failed(_), chosen) => matches!(chosen, None | Some(Stop::Retry)) && !transom.is_typing,
            _ => true,
        };
        if is_told && transom.voice.write_word(now_ns, text) {
            return;
        }
        if self.is_choice_cut() {
            return text.push_str(TURN_TO_READ_ON);
        }
        if transom.is_typing && transom.keys.is_full() {
            return text.push_str(NO_ROOM);
        }
        if let Some(message) = self.composed() {
            return text.push_str(self.message_word(message));
        }
        text.push_str(match (&open.detail, open.chosen) {
            (_, Some(Stop::LetGo)) => CLICK_TO_LET_GO,
            (None, _) if open.is_gone => GONE,
            (None, _) => CONNECTING,
            _ if transom.is_typing => TYPE_AN_ANSWER,
            (_, Some(Stop::Choice(_))) => CLICK_TO_ANSWER,
            (_, Some(Stop::Draft)) => CLICK_TO_SEND,
            (_, Some(Stop::Retry)) => CLICK_TO_TRY,
            (_, Some(Stop::Forget)) => CLICK_TO_LET_GO,
            (_, Some(Stop::New)) => CLICK_TO_WRITE,
            (_, Some(Stop::End)) if open.is_end_armed => CLICK_AGAIN_TO_END,
            (_, Some(Stop::End)) => CLICK_TO_END,
            _ if self.is_answer_stale() => CHANGED,
            (Some(detail), None) if detail.sending.is_some() || detail.is_ending => {
                self.transom.status.failure.map_or(NOT_SENT_YET, cause_word)
            }
            (Some(detail), None) if detail.can_answer && self.has_other_kept() => RECORDING_WAITS,
            (Some(detail), None) if detail.can_answer => HOLD_TO_TALK,
            (Some(detail), _) => words::standing_word(&detail.exchange).unwrap_or_default(),
        });
    }

    pub(in crate::ui::screen) fn view_exchange<'a>(&'a self, word: &'a mut String, now_ns: u64) -> View<'a> {
        self.write_exchange_word(now_ns, word);
        let status: &'a str = word;
        let is_typing = self.transom.is_typing;
        let words = BarWords {
            status: Some(status).filter(|status| !status.is_empty()),
            state: self.takes_words().then_some(if is_typing { KEYS } else { VOICE }),
            covers_path: is_typing && self.transom.keys.is_full(),
            ..BarWords::default()
        };
        View::Conversation {
            name: &self.transom.title,
            words,
            room: self.transom.room.plate.as_room(),
            keys: Some((KeyboardId::Transom, self.transom.band.at)),
            is_lit: self.does_exchange_hear().then_some(self.transom.voice.is_talking),
        }
    }
}
