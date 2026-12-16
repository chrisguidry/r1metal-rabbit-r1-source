use super::stage::{LOOK as STAGE, StageLayout};
use super::{HomeSeat, HomeStyle, Layout, Look};
use crate::gfx::Rect;
use crate::gfx::key::Ids;
use crate::ui::bar::BarStyle;
use crate::ui::corner::CornerStyle;
use crate::ui::gauge::{BlockRow, ClockPlace, Gauge, GaugePlace};
use crate::ui::grid::Grid;
use crate::ui::item::Form;
use crate::ui::list::{Forms, ListForm, ListStyle, Page, Primary};
use crate::ui::ruler::Ruler;

// The caps of a line's height on a page, as many as the pads.
const LINES: usize = PAD_COLUMNS * PAD_ROWS;
const PAD_COLUMNS: usize = 3;
const PAD_ROWS: usize = 3;

pub(super) struct PadsLayout;

impl Layout for PadsLayout {
    fn look(&self) -> Look {
        Look {
            list: ListStyle {
                form: ListForm::Caps,
                page: Page::Lines(LINES),
                has_rules: false,
                primary: Primary::Line,
                forms: Forms { figure: Form::Cap, action: Form::Cap, entry: Form::Cap, plain: Form::Cap },
                ..STAGE.list
            },
            bar: BarStyle { has_figure: false, ..STAGE.bar },
            corner: CornerStyle::Display,
            home: HomeStyle { has_stages: false, seat: HomeSeat::Display, ..STAGE.home },
            has_display: true,
            ..STAGE
        }
    }

    fn home_grid(&self, ids: &Ids, ruler: &Ruler, _count: usize) -> Grid {
        Grid::new(ids, ruler.caps_area(), ruler.height, ruler.caps_gap(), PAD_COLUMNS, PAD_ROWS)
    }

    // A level is a row of blocks as tall as a pad, the rows in the middle of the room under the display.
    fn place_gauge(&self, ruler: &Ruler, gauge: &Gauge<'_>, at: usize, count: usize) -> GaugePlace {
        let (area, gap, rows) = (ruler.caps_area(), ruler.caps_gap(), PAD_ROWS as i32);
        let (height, levels) = ((area.h - (rows - 1) * gap) / rows, count as i32);
        let top = area.y + (area.h - levels * height - (levels - 1) * gap) / 2 + at as i32 * (height + gap);
        let blocks = (gauge.blocks.len() as i32).max(1);
        let width = (area.w - (blocks - 1) * gap) / blocks;
        let left = area.x + (area.w - blocks * width - (blocks - 1) * gap) / 2;
        GaugePlace {
            blocks: Some(BlockRow { first: Rect::new(left, top, width, height), step: width + gap }),
            ..GaugePlace::default()
        }
    }

    fn place_clock(&self, ruler: &Ruler) -> ClockPlace {
        StageLayout.place_clock(ruler)
    }
}
