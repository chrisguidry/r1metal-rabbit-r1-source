use super::lines::List;
use crate::gfx::pen::Pen;
use crate::ui::Ui;
use crate::ui::bar::{LINE_END, WordLine, draw_small_line};
use crate::ui::field::{cut, fit_name};
use crate::ui::gauge::Gauge;
use crate::ui::item::{Face, FaceSize, Item, Role};
use crate::ui::robot::Seat;
use crate::ui::screen::Screen;
use crate::ui::screen::bar::BarWords;
use crate::ui::segments::{POINT, draw_figure};
use crate::ui::speech::{write_of_count, write_screen_word};
use core::fmt::Write;

const BLANK_TIME: &str = "  :  ";
const BLANK_FIGURE: &str = "  ";

// A value's figure with its sign and its unit, and what the value tells behind them: `$0.63` is `0.63` after `$`, `64%, ON THE BATTERY` is `64` before `%`, then `ON THE BATTERY`.
fn split_figure(value: &str) -> Option<([&str; 3], &str)> {
    let (sign, rest) = value.split_at(value.find(|letter: char| letter.is_ascii_digit())?);
    let is_of_figure = |letter: char| letter.is_ascii_digit() || letter == POINT;
    let (digits, rest) = rest.split_at(rest.find(|letter: char| !is_of_figure(letter)).unwrap_or(rest.len()));
    let (unit, rest) = rest.split_at(rest.find([' ', ',']).unwrap_or(rest.len()));
    let is_signed = sign.chars().all(|letter| letter.is_ascii_punctuation());
    is_signed.then_some(([sign, digits, unit], rest.trim_start_matches([' ', ','])))
}

// What the display reads out under its figure: a name over what it holds, in two parts, the second a text's opening where `is_opening`.
#[derive(Default)]
struct Readout<'a> {
    name: &'a str,
    held: [&'a str; 2],
    is_opening: bool,
    is_faint: bool,
    is_named: bool,
    face: Option<&'a Face>,
}

// A line as the display reads it out: of a word the figure tells, what stands `behind` the figure alone.
fn read_out<'a>(item: Option<&'a Item>, behind: Option<&'a str>) -> Readout<'a> {
    let Some(item) = item else {
        return Readout::default();
    };
    let word = behind.unwrap_or(&item.word);
    Readout {
        name: &item.name,
        held: [word, &item.text],
        is_opening: item.role == Role::Entry,
        is_faint: item.is_faint,
        is_named: item.role == Role::Named,
        face: item.face.as_deref(),
    }
}

impl Ui {
    // True where the display stands in the bar's place: over a list's lines and over a level set by blocks.
    pub(in crate::ui) fn does_display_show(&self) -> bool {
        let is_level = matches!(self.screen, Some(Screen::Brightness | Screen::Volume));
        self.look().has_display && (is_level || self.visible_list().is_some())
    }

    // Where what stands under the bar or the display begins.
    pub(in crate::ui) fn top(&self) -> i32 {
        if self.does_display_show() { self.ruler.display_foot() } else { self.ruler.bar() }
    }

    fn display_seat(&self) -> Seat {
        let (ruler, seat) = (&self.ruler, self.bar_seat());
        let x = ruler.width as f32 - ruler.display_inset() as f32 - seat.width;
        Seat { x, y: (ruler.figure_top() + ruler.gap) as f32, ..seat }
    }

    // The robot's seat at the top of a screen: in the display where it shows, else in the bar.
    pub(in crate::ui) fn top_seat(&self) -> Seat {
        if self.does_display_show() { self.display_seat() } else { self.bar_seat() }
    }

    fn read_item(&self) -> Option<&Item> {
        self.visible_list().and_then(|list| self.chosen_item(list))
    }

    // Makes the room the display's word takes in the frame's scratch text, so that no frame grows it.
    pub(in crate::ui) fn ready_display(&mut self) {
        if !self.does_display_show() {
            return;
        }
        let read = self.read_item().map_or(0, |item| item.name.len() + item.word.len() + item.text.len());
        let room = self.ruler.line_bytes() + read;
        let text = self.bar_text.get_mut();
        text.clear();
        text.reserve(room);
    }

    // Draws the display's word, a line each: what the screen does or is about, the line read out, what it holds. It is the bar's word, so the three unfold where they change.
    fn draw_word(
        &self,
        pen: &mut Pen<'_, '_>,
        (left, right): (i32, i32),
        words: &BarWords<'_>,
        read: &Readout<'_>,
        room: i32,
    ) {
        let (kit, ruler, roles) = (self.kit(), &self.ruler, self.roles);
        let (mut inset, mut room, body) = (ruler.display_inset(), room, &ruler.body);
        if let Some(face) = read.face {
            let (size, top) = (FaceSize::Line, ruler.readout_top());
            let y = top + (ruler.held_top() + ruler.small() - top - size.side()) / 2;
            pen.stamp(face.stamp(size), pen.bounds(), inset, y, roles.text);
            inset += size.side() + ruler.gap;
            room -= size.side() + ruler.gap;
        }
        let mut text = self.bar_text.borrow_mut();
        text.clear();
        write_screen_word(words.status.or(words.silent_status), None, words.subject, &mut text);
        text.push(LINE_END);
        let (name_font, parts) =
            if read.is_named { fit_name(ruler, read.name, room) } else { (&ruler.heading, [read.name, "", ""]) };
        parts.iter().for_each(|part| text.push_str(part));
        text.push(LINE_END);
        let [word, rest] = read.held;
        text.push_str(word);
        let taken = if word.is_empty() { 0 } else { body.cells(body.text_width(word)) + 1 };
        let rest = if read.is_opening { cut(rest, body.cells(room).saturating_sub(taken)) } else { rest };
        if !word.is_empty() && !rest.is_empty() {
            text.push(' ');
        }
        text.push_str(rest);
        let name_colour = if read.is_faint { roles.text_dim } else { roles.text };
        let lines = [
            WordLine { font: body, at: (left, ruler.display_top()), room: right - left, colour: roles.text_dim },
            WordLine { font: name_font, at: (inset, ruler.readout_top()), room, colour: name_colour },
            WordLine { font: body, at: (inset, ruler.held_top()), room, colour: roles.text_dim },
        ];
        self.bar_word.draw(pen, &kit, &lines, &text, self.word_place());
    }

    fn readout_room(&self) -> i32 {
        self.ruler.width - 2 * self.ruler.display_inset()
    }

    // Draws the display over a list. Its figure is the chosen primary figure's, else the chosen line's place as the screen counts it, else the time, which then leaves the small line.
    pub(in crate::ui) fn draw_list_display(&self, pen: &mut Pen<'_, '_>, list: List, name: &str, words: &BarWords<'_>) {
        let item = self.chosen_item(list);
        let primary =
            item.filter(|item| matches!(item.role, Role::Primary(_))).and_then(|item| split_figure(&item.word));
        let time = self.clock.as_ref().map(|clock| clock.0.as_str());
        let is_timed = primary.is_none() && words.place.is_none();
        let kit = self.kit();
        let state = draw_small_line(pen, &kit, name, time.filter(|_| !is_timed));
        if let Some(([sign, digits, unit], _)) = primary {
            draw_figure(pen, &kit, digits, [sign, unit]);
        } else if let Some((at, count)) = words.place {
            let mut text = self.bar_text.borrow_mut();
            text.clear();
            let _ = write!(text, "{at:02}");
            let digits_end = text.len();
            write_of_count(&mut text, count);
            let (digits, beside) = text.split_at(digits_end);
            draw_figure(pen, &kit, digits, [beside, ""]);
        } else {
            draw_figure(pen, &kit, time.unwrap_or(BLANK_TIME), ["", ""]);
        }
        let behind = primary.map(|figure| figure.1);
        self.draw_word(pen, state, words, &read_out(item, behind), self.readout_room());
    }

    // Draws the display at home: the day, the time as its figure, and the chosen pad read out beside the robot's square.
    pub(in crate::ui) fn draw_home_display(&self, pen: &mut Pen<'_, '_>) {
        let (kit, ruler, clock) = (self.kit(), &self.ruler, self.clock.as_ref());
        let state = draw_small_line(pen, &kit, clock.map_or("", |clock| clock.1.as_str()), None);
        draw_figure(pen, &kit, clock.map_or(BLANK_TIME, |clock| clock.0.as_str()), ["", ""]);
        let room = ruler.display_square().x - ruler.gap - ruler.display_inset();
        self.draw_word(pen, state, &BarWords::default(), &read_out(self.read_item(), None), room);
    }

    // Draws the display over the levels set by blocks: the one the wheel sets as its figure, named where the screen has two.
    pub(in crate::ui) fn draw_level_display(&self, pen: &mut Pen<'_, '_>, name: &str, gauges: &[Option<Gauge<'_>>]) {
        let kit = self.kit();
        let state = draw_small_line(pen, &kit, name, self.clock.as_ref().map(|clock| clock.0.as_str()));
        let set = gauges.iter().flatten().find(|gauge| gauge.is_set).or(gauges.iter().flatten().next());
        let figure = set.and_then(|gauge| split_figure(gauge.value));
        let [sign, digits, unit] = figure.map_or(["", BLANK_FIGURE, ""], |figure| figure.0);
        draw_figure(pen, &kit, digits, [sign, unit]);
        let name = set.filter(|_| gauges.iter().flatten().count() > 1).map_or("", |gauge| gauge.name);
        let read = Readout { name, ..Readout::default() };
        self.draw_word(pen, state, &BarWords::default(), &read, self.readout_room());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figure_of_value() {
        assert_eq!(
            split_figure("64%, ON THE BATTERY"),
            Some((["", "64", "%"], "ON THE BATTERY")),
            "a level, its unit and what the value tells behind them"
        );
        assert_eq!(split_figure("$0.63"), Some((["$", "0.63", ""], "")), "an amount after its sign");
        assert_eq!(
            split_figure("<$0.01 THIS MONTH"),
            Some((["<$", "0.01", ""], "THIS MONTH")),
            "what stands before it is signs alone"
        );
        assert_eq!(split_figure("3982 MV"), Some((["", "3982", ""], "MV")), "a unit behind a gap is no part of it");
        assert_eq!(split_figure("MEASURING"), None, "a word has none");
        assert_eq!(split_figure("UTC+02:00"), None, "nor has a value that begins with letters");
    }
}
