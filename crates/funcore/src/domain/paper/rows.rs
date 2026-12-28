use super::markdown::{Block, Blocks, INDENT, Span, Style, add_text};
use crate::gfx::Lettering;
use crate::gfx::glyph;
use crate::gfx::wrap::{self, Rows, Step};
use alloc::string::String;
use alloc::vec::Vec;

// The blanks between two columns of a table: a design choice.
const COLUMN_GAP: usize = 2;
const NAME_END: char = ':';

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Heading(u8),
    Text,
    Rule,
    Gap,
}

impl Kind {
    pub(crate) const fn height(self, line: i32, large: i32) -> i32 {
        match self {
            Kind::Heading(_) => large,
            Kind::Text => line,
            Kind::Rule | Kind::Gap => line / 2,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Row {
    pub(crate) kind: Kind,
    pub(crate) indent: usize,
    pub(crate) spans: Vec<Span>,
}

impl Row {
    // The row that parts what stands over it from what stands under it.
    pub(crate) const fn gap() -> Row {
        Row { kind: Kind::Gap, indent: 0, spans: Vec::new() }
    }

    // A row of text written one way throughout.
    pub(crate) fn plain(text: String, is_stressed: bool) -> Row {
        let style = Lettering { is_strong: false, is_stressed }.into();
        Row { kind: Kind::Text, indent: 0, spans: alloc::vec![Span { text, style }] }
    }

    fn to_plain(&self) -> String {
        let blanks = core::iter::repeat_n(' ', self.indent);
        blanks.chain(self.spans.iter().flat_map(|span| span.text.chars())).collect()
    }

    pub(crate) fn is_marked(&self, span: &Span) -> bool {
        matches!(self.kind, Kind::Heading(_)) || span.style != Style::default()
    }
}

fn to_styled(spans: &[Span]) -> impl Iterator<Item = (char, Style)> + '_ {
    spans.iter().flat_map(|span| span.text.chars().map(move |character| (character, span.style)))
}

fn wrap(
    characters: impl Iterator<Item = (char, Style)>,
    kind: Kind,
    width: usize,
    first_indent: usize,
    indent: usize,
    rows: &mut Vec<Row>,
) {
    let styled: Vec<(char, Style)> = characters.collect();
    let mut row = Row { kind, indent: first_indent, spans: Vec::new() };
    let mut glyph = [0u8; 4];
    let words = styled.split(|(character, _)| character.is_whitespace()).filter(|word| !word.is_empty());
    let shape = Rows { width, first_indent, indent, is_empty_word_text: false };
    wrap::walk(words, shape, |step| match step {
        Step::Piece { word, has_blank } => {
            if has_blank {
                // The blank between two words written one way is written that way with them, so that they stay one span; a mark stands by itself.
                let last = row.spans.last().map(|span| span.style.lettering).unwrap_or_default();
                let next = word[0].1.lettering;
                let (is_strong, is_stressed) = (last.is_strong && next.is_strong, last.is_stressed && next.is_stressed);
                add_text(&mut row.spans, " ", Lettering { is_strong, is_stressed }.into());
            }
            for &(character, style) in word {
                add_text(&mut row.spans, character.encode_utf8(&mut glyph), style);
            }
        }
        Step::RowEnd => rows.push(core::mem::replace(&mut row, Row { kind, indent, spans: Vec::new() })),
    });
    if !row.spans.is_empty() {
        rows.push(row);
    }
}

pub(crate) fn wrap_lines(text: &str, width: usize, indent: usize) -> Vec<String> {
    let (width, mut rows) = (width.max(1), Vec::new());
    let indent = indent.min(width / 2);
    let characters = text.chars().map(|character| (character, Style::default()));
    wrap(characters, Kind::Text, width, indent, indent, &mut rows);
    rows.iter().map(Row::to_plain).collect()
}

pub(crate) fn lay_block(
    block: &Block,
    previous: Option<bool>,
    width: usize,
    heading_width: usize,
    rows: &mut Vec<Row>,
) {
    let (width, heading_width) = (width.max(1), heading_width.max(1));
    if previous.is_some_and(|is_item| !(is_item && block.is_item())) {
        rows.push(Row::gap());
    }
    match block {
        Block::Heading(level, spans) => wrap(to_styled(spans), Kind::Heading(*level), heading_width, 0, 0, rows),
        Block::Paragraph(spans) => wrap(to_styled(spans), Kind::Text, width, 0, 0, rows),
        Block::Item { mark, depth, text } => {
            // The mark stands out to the left of the item's text, however many rows that takes, as a span of its own.
            let (indent, mark_width) = ((depth * INDENT).min(width / 2), mark.chars().count() + 1);
            let style = Style { is_mark: true, ..Style::default() };
            let head = mark.chars().map(|character| (character, style)).chain([(' ', Style::default())]);
            wrap(head.chain(to_styled(text)), Kind::Text, width, indent, (indent + mark_width).min(width / 2), rows);
        }
        Block::Rule => rows.push(Row { kind: Kind::Rule, indent: 0, spans: Vec::new() }),
        Block::Table { has_names, rows: table } => lay_table(*has_names, table, width, rows),
    }
}

fn cells_of(cell: &[Span]) -> usize {
    cell.iter().map(|span| glyph::cells_of(&span.text)).sum()
}

// A table's rows: side by side in columns as wide as their widest cell, the names strong, where they fit `width`; else each row's cells under each other, each behind its column's name.
fn lay_table(has_names: bool, table: &[Vec<Vec<Span>>], width: usize, rows: &mut Vec<Row>) {
    let columns = table.iter().map(Vec::len).max().unwrap_or(0);
    let widest = |column: usize| table.iter().filter_map(|row| row.get(column)).map(|cell| cells_of(cell)).max();
    let widths: Vec<usize> = (0..columns).map(|column| widest(column).unwrap_or(0)).collect();
    if widths.iter().sum::<usize>() + COLUMN_GAP * columns.saturating_sub(1) <= width {
        for (number, cells) in table.iter().enumerate() {
            let is_name = has_names && number == 0;
            let (mut row, mut start) = (Row { kind: Kind::Text, indent: 0, spans: Vec::new() }, 0usize);
            for (cell, column) in cells.iter().zip(&widths) {
                // An empty cell writes nothing, so that no row ends in blanks.
                if !cell.is_empty() {
                    // A name's spans, all strong, may join to more cells than they were measured at apart.
                    let blanks = " ".repeat(start.saturating_sub(cells_of(&row.spans)));
                    add_text(&mut row.spans, &blanks, Style::default());
                }
                for Span { text, style: Style { lettering, .. } } in cell {
                    let is_strong = lettering.is_strong || is_name;
                    add_text(&mut row.spans, text, Lettering { is_strong, ..*lettering }.into());
                }
                start += column + COLUMN_GAP;
            }
            rows.push(row);
        }
        return;
    }
    let names = table.first().filter(|_| has_names);
    for (number, cells) in table[usize::from(has_names)..].iter().enumerate() {
        if number > 0 {
            rows.push(Row::gap());
        }
        for (column, cell) in cells.iter().enumerate().filter(|(_, cell)| !cell.is_empty()) {
            let name = names.and_then(|names| names.get(column)).filter(|name| !name.is_empty());
            let named = name.into_iter().flat_map(|name| {
                let strong = |lettering| Style::from(Lettering { is_strong: true, ..lettering });
                let name = to_styled(name).map(move |(character, style)| (character, strong(style.lettering)));
                name.chain([(NAME_END, strong(Lettering::default())), (' ', Style::default())])
            });
            wrap(named.chain(to_styled(cell)), Kind::Text, width, 0, INDENT.min(width / 2), rows);
        }
    }
}

// The rows of a whole document.
pub(crate) fn lay_text(text: &str, width: usize, heading_width: usize) -> Vec<Row> {
    let (mut rows, mut previous) = (Vec::new(), None);
    for (block, _) in Blocks::new(text, 0) {
        lay_block(&block, previous, width, heading_width, &mut rows);
        previous = Some(block.is_item());
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn span(text: &str, is_strong: bool, is_stressed: bool) -> Span {
        Span { text: text.into(), style: Lettering { is_strong, is_stressed }.into() }
    }

    fn to_texts(rows: &[Row]) -> Vec<(Kind, String)> {
        rows.iter().map(|row| (row.kind, row.to_plain())).collect()
    }

    #[test]
    fn stress_over_rows() {
        let rows = lay_text("say *one two three four* now", 9, 9);
        assert_eq!(
            to_texts(&rows),
            [(Kind::Text, "say one".into()), (Kind::Text, "two three".into()), (Kind::Text, "four now".into())]
        );
        assert_eq!(
            (&rows[1].spans, &rows[2].spans),
            (&vec![span("two three", false, true)], &vec![span("four", false, true), span(" now", false, false)]),
            "stressed words stay so over the rows they are broken into, the blank between two of them with them"
        );
    }

    #[test]
    fn block_rows() {
        let blocks =
            "## A heading that is long\n\nOne two three four five six.\n\n- an item that goes on\n- next\n\n---\n\nEnd";
        assert_eq!(
            to_texts(&lay_text(blocks, 12, 9)),
            [
                (Kind::Heading(2), "A heading".into()),
                (Kind::Heading(2), "that is".into()),
                (Kind::Heading(2), "long".into()),
                (Kind::Gap, String::new()),
                (Kind::Text, "One two".into()),
                (Kind::Text, "three four".into()),
                (Kind::Text, "five six.".into()),
                (Kind::Gap, String::new()),
                (Kind::Text, "\u{2022} an item".into()),
                (Kind::Text, "  that goes".into()),
                (Kind::Text, "  on".into()),
                (Kind::Text, "\u{2022} next".into()),
                (Kind::Gap, String::new()),
                (Kind::Rule, String::new()),
                (Kind::Gap, String::new()),
                (Kind::Text, "End".into())
            ],
            "an item's rows stand in from its mark, and no gap parts two items"
        );
        let nested = "- a\n  - bb cc\n    1. ddd eee";
        assert_eq!(
            to_texts(&lay_text(nested, 8, 8)),
            [
                (Kind::Text, "\u{2022} a".into()),
                (Kind::Text, "  \u{2022} bb".into()),
                (Kind::Text, "    cc".into()),
                (Kind::Text, "    1.".into()),
                (Kind::Text, "    ddd".into()),
                (Kind::Text, "    eee".into())
            ],
            "an indent never takes more than half a row"
        );
    }

    #[test]
    fn table_rows() {
        let table = "| Model | Price | Note |\n|---|---|---|\n| Pixel 11 | $699 |\n| \u{65E5}\u{672C} | | **new** |";
        let side_by_side = lay_text(table, 21, 21);
        assert_eq!(
            to_texts(&side_by_side),
            [
                (Kind::Text, "Model     Price  Note".into()),
                (Kind::Text, "Pixel 11  $699".into()),
                (Kind::Text, alloc::format!("\u{65E5}\u{672C}{}new", " ".repeat(13)))
            ],
            "columns as wide as their widest cell, two blanks apart, a character of two cells counted as two; an empty cell writes nothing"
        );
        assert_eq!(
            side_by_side[0]
                .spans
                .iter()
                .map(|span| (span.text.as_str(), span.style.lettering.is_strong))
                .collect::<Vec<_>>(),
            [("Model", true), ("     ", false), ("Price", true), ("  ", false), ("Note", true)],
            "the columns' names are strong, the blanks between them plain"
        );
        assert!(
            side_by_side[2].spans.last().is_some_and(|span| span.style.lettering.is_strong),
            "a cell keeps its own marks"
        );
        let records = lay_text(table, 20, 20);
        assert_eq!(
            to_texts(&records),
            [
                (Kind::Text, "Model: Pixel 11".into()),
                (Kind::Text, "Price: $699".into()),
                (Kind::Gap, String::new()),
                (Kind::Text, "Model: \u{65E5}\u{672C}".into()),
                (Kind::Text, "Note: new".into())
            ],
            "a cell narrower, each row's cells stand under each other behind their column's name, a gap between two rows"
        );
        assert_eq!(
            records[0].spans,
            [span("Model:", true, false), span(" Pixel 11", false, false)],
            "the name strong up to its colon"
        );
        assert_eq!(
            to_texts(&lay_text("| a | b |\n| long words that wrap | c |", 8, 8)),
            [
                (Kind::Text, "a".into()),
                (Kind::Text, "b".into()),
                (Kind::Gap, String::new()),
                (Kind::Text, "long".into()),
                (Kind::Text, "  words".into()),
                (Kind::Text, "  that".into()),
                (Kind::Text, "  wrap".into()),
                (Kind::Text, "c".into())
            ],
            "rows that name no columns stand as their cells alone, a cell's further rows in from its first"
        );
        assert_eq!(
            to_texts(&lay_text("| 1**\u{20E3}**1**\u{20E3}**1**\u{20E3}** | b |\n|---|---|", 20, 20)),
            [(Kind::Text, "1\u{20E3}1\u{20E3}1\u{20E3}b".into())],
            "a name whose digits and marks join to key caps as they are written strong outgrows its column"
        );
        let after = lay_text("Words.\n| a |\nMore.", 8, 8);
        assert_eq!(
            after.iter().map(|row| row.kind).collect::<Vec<_>>(),
            [Kind::Text, Kind::Gap, Kind::Text, Kind::Gap, Kind::Text],
            "a gap parts a table from what stands over and under it"
        );
    }

    #[test]
    fn marked_runs() {
        fn marked(row: &Row) -> Vec<(&str, bool)> {
            row.spans.iter().map(|span| (span.text.as_str(), row.is_marked(span))).collect()
        }
        let rows =
            lay_text("## A **head**\n\nPlain and **strong** and *stressed*.\n\n- an item\n12. **Ben** calls", 40, 40);
        assert_eq!(
            rows.iter().filter(|row| row.kind != Kind::Gap).map(marked).collect::<Vec<_>>(),
            [
                vec![("A ", true), ("head", true)],
                vec![("Plain and ", false), ("strong", true), (" and ", false), ("stressed", true), (".", false)],
                vec![("\u{2022}", true), (" an item", false)],
                vec![("12.", true), (" ", false), ("Ben", true), (" calls", false)]
            ],
            "all of a heading, strong and stressed words, and the mark of an item, which is a run of its own"
        );
        let mark = &rows.iter().find(|row| row.to_plain().starts_with('\u{2022}')).expect("the item's row").spans[0];
        assert_eq!(
            mark.style,
            Style { lettering: Lettering::default(), is_mark: true },
            "a mark is neither strong nor stressed"
        );
        let item_rows = lay_text("- one two three", 7, 7);
        assert_eq!(
            item_rows.iter().map(marked).collect::<Vec<_>>(),
            [vec![("\u{2022}", true), (" one", false)], vec![("two", false)], vec![("three", false)]],
            "the rows an item goes on in have no mark"
        );
    }

    #[test]
    fn long_word_cut() {
        let rows = lay_text("ab **cdefghijkl** m", 5, 5);
        assert_eq!(
            to_texts(&rows),
            [
                (Kind::Text, "ab".into()),
                (Kind::Text, "cdefg".into()),
                (Kind::Text, "hijkl".into()),
                (Kind::Text, "m".into())
            ]
        );
        let is_strong = |row: &Row| row.spans[0].style.lettering.is_strong;
        assert!(is_strong(&rows[1]) && is_strong(&rows[2]) && !is_strong(&rows[3]));
        let mixed = lay_text("one **two** three", 80, 80);
        assert_eq!(
            mixed[0].spans,
            [span("one ", false, false), span("two", true, false), span(" three", false, false)]
        );
        assert!(mixed.iter().chain(&rows).all(|row| row.to_plain().chars().count() <= 80));
        for width in 1..12 {
            let rows = lay_text("# H\u{E4}ding\n\n- K\u{E4}se und **Br\u{F6}tchen** kaufen\n\n12. x", width, width);
            assert!(
                rows.iter().all(|row| row.to_plain().chars().count() <= width),
                "rows of {width}: {:?}",
                to_texts(&rows)
            );
        }
    }

    #[test]
    fn plain_wrap() {
        assert_eq!(
            wrap_lines("Wo ist  der *Bahnhof*,\nbitte?", 12, 0),
            ["Wo ist der", "*Bahnhof*,", "bitte?"],
            "its signs are its own, and its blanks count once"
        );
        assert_eq!(wrap_lines("Where is the station?", 12, 2), ["  Where is", "  the", "  station?"]);
        assert_eq!(wrap_lines("ab", 2, 5), [" a", " b"], "an indent never takes more than half a line");
        assert!(wrap_lines("", 12, 2).is_empty() && wrap_lines("  \n ", 12, 0).is_empty());
    }

    #[test]
    fn made_rows() {
        assert_eq!(Row::gap(), Row { kind: Kind::Gap, indent: 0, spans: Vec::new() });
        assert_eq!(
            Row::plain("read, auto mode".into(), true),
            Row { kind: Kind::Text, indent: 0, spans: vec![span("read, auto mode", false, true)] },
            "one run, stressed or not, never strong and no mark"
        );
    }
}
