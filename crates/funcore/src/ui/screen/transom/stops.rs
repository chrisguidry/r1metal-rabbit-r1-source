//! What a page of an exchange offers for a click, and how the wheel comes to it: a click answers with nothing the wheel has not stood on.

// What a click does where it is chosen: answer with a choice, by its place, end the exchange, send the draft, have a kept recording written down once more, let go of an answer or a message that was not taken or of a recording said to another exchange, or begin a message to whom the exchange is with; of a message being written, send it, have it ask or only tell, or change its words by the keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stop {
    Choice(usize),
    End,
    Draft,
    Retry,
    LetGo,
    Forget,
    New,
    Send,
    Kind,
    Edit,
}

// Where a stop stands on its page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Span {
    pub(super) stop: Stop,
    pub(super) top: i32,
    pub(super) foot: i32,
}

// What shows of a page: the rows from `at` on, as many as the room is high, up to a last `end`; and how far a detent scrolls.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Sight {
    pub(super) at: i32,
    pub(super) height: i32,
    pub(super) step: i32,
    pub(super) end: i32,
}

impl Sight {
    // The scroll nearest to this one that shows a stop whole, or nothing else where it is taller than the room.
    pub(super) fn showing(self, span: Span) -> i32 {
        let foot = span.foot - self.height;
        self.at.clamp(foot.min(span.top), foot.max(span.top)).clamp(0, self.end)
    }

    pub(super) const fn has_foot_of(self, span: Span) -> bool {
        span.foot <= self.at + self.height
    }

    fn scrolled(self, by: i32) -> i32 {
        (self.at + by).clamp(0, self.end)
    }
}

// Turns the wheel by one detent: the stop chosen then, and the scroll. The text is scrolled until the first stop shows whole, and only a further detent chooses it; from there each detent goes on to the next stop, one taller than the room read to its end first. Back over the first stop nothing is chosen.
pub(super) fn turn(spans: &[Span], chosen: Option<Stop>, sight: Sight, is_down: bool) -> (Option<Stop>, i32) {
    let place = chosen.and_then(|stop| spans.iter().position(|span| span.stop == stop));
    match (place, is_down) {
        (Some(place), true) => {
            let left = spans[place].foot - (sight.at + sight.height);
            if left > 0 {
                return (chosen, sight.scrolled(left.min(sight.step)));
            }
            let next = spans.get(place + 1);
            next.map_or_else(|| (chosen, sight.scrolled(sight.step)), |span| (Some(span.stop), sight.showing(*span)))
        }
        (Some(place), false) => {
            let left = sight.at - spans[place].top;
            if left > 0 {
                return (chosen, sight.scrolled(-left.min(sight.step)));
            }
            let previous = place.checked_sub(1).map(|place| spans[place]);
            previous.map_or_else(|| (None, sight.scrolled(-sight.step)), |span| (Some(span.stop), sight.showing(span)))
        }
        (None, true) => {
            let Some(span) = spans.iter().find(|span| span.foot > sight.at) else {
                return (None, sight.scrolled(sight.step));
            };
            let at = sight.showing(*span);
            if at > sight.at { (None, sight.scrolled((at - sight.at).min(sight.step))) } else { (Some(span.stop), at) }
        }
        (None, false) => (None, sight.scrolled(-sight.step)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const HEIGHT: i32 = 100;
    const STEP: i32 = 40;

    // Stops of those heights, one under the other from `top` on, and a page that ends with them.
    fn page(top: i32, heights: &[i32]) -> (Vec<Span>, Sight) {
        let mut foot = top;
        let spans = heights.iter().enumerate().map(|(at, height)| {
            foot += height;
            Span { stop: Stop::Choice(at), top: foot - height, foot }
        });
        let spans: Vec<Span> = spans.collect();
        (spans, Sight { at: 0, height: HEIGHT, step: STEP, end: (foot - HEIGHT).max(0) })
    }

    // The stops chosen and the scrolls that many detents come to, one after the other.
    fn turned(spans: &[Span], from: (Option<Stop>, Sight), is_down: bool, detents: usize) -> Vec<(Option<usize>, i32)> {
        let (mut chosen, mut sight) = from;
        let turns = (0..detents).map(|_| {
            (chosen, sight.at) = turn(spans, chosen, sight, is_down);
            let place = match chosen {
                Some(Stop::Choice(at)) => Some(at),
                _ => None,
            };
            (place, sight.at)
        });
        turns.collect()
    }

    #[test]
    fn text_scrolled_before_a_choice() {
        let (spans, sight) = page(150, &[30, 30]);
        assert_eq!(
            turned(&spans, (None, sight), true, 6),
            [(None, 40), (None, 80), (Some(0), 80), (Some(1), 110), (Some(1), 110), (Some(1), 110)],
            "a detent that scrolls the text chooses nothing"
        );
    }

    #[test]
    fn choices_in_view_chosen_at_once() {
        let (spans, sight) = page(20, &[30, 30]);
        assert_eq!(turned(&spans, (None, sight), true, 3), [(Some(0), 0), (Some(1), 0), (Some(1), 0)]);
    }

    #[test]
    fn way_back_chooses_nothing_at_last() {
        let (spans, sight) = page(150, &[30, 30]);
        let foot = Sight { at: sight.end, ..sight };
        assert_eq!(
            turned(&spans, (Some(Stop::Choice(1)), foot), false, 5),
            [(Some(0), 110), (None, 70), (None, 30), (None, 0), (None, 0)]
        );
    }

    #[test]
    fn tall_choice_read_to_its_end() {
        let (spans, sight) = page(0, &[180, 30]);
        assert_eq!(
            turned(&spans, (None, sight), true, 5),
            [(Some(0), 0), (Some(0), 40), (Some(0), 80), (Some(1), 110), (Some(1), 110)]
        );
        let foot = Sight { at: sight.end, ..sight };
        assert_eq!(
            turned(&spans, (Some(Stop::Choice(1)), foot), false, 4),
            [(Some(0), 80), (Some(0), 40), (Some(0), 0), (None, 0)]
        );
    }

    #[test]
    fn page_without_stops_scrolls() {
        let sight = Sight { at: 0, height: HEIGHT, step: STEP, end: 60 };
        assert_eq!(turned(&[], (None, sight), true, 3), [(None, 40), (None, 60), (None, 60)]);
        assert_eq!(turn(&[], Some(Stop::Draft), sight, true), (None, 40), "what is chosen is on the page");
    }

    #[test]
    fn stop_chosen_shows() {
        let (spans, sight) = page(300, &[30, 90, 250, 30, 60]);
        for (chosen, at) in turned(&spans, (None, sight), true, 40) {
            let span = chosen.map(|place| spans[place]);
            assert!(span.is_none_or(|span| span.top < at + HEIGHT && span.foot > at), "{chosen:?} at {at}");
        }
    }
}
