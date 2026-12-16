use crate::domain::console::command::Link;
use crate::ui::Ui;

#[derive(Default)]
pub(crate) struct ConsoleRadio {
    // The console's asks for the core and for a network, by number: the radio spends a wish it could not meet, and an ask anew goes out again.
    power: Option<u32>,
    link: Option<u32>,
    is_cell_only: bool,
    asks: u32,
}

impl ConsoleRadio {
    const fn next_ask(&mut self) -> u32 {
        self.asks = self.asks.wrapping_add(1);
        self.asks
    }

    // Lets go of the asks, as the device falls asleep.
    pub(super) const fn clear(&mut self) {
        (self.power, self.link, self.is_cell_only) = (None, None, false);
    }
}

impl Ui {
    /// Takes the console's request for the radio.
    pub const fn set_console_radio(&mut self, is_on: bool) {
        let ask = self.console_radio.next_ask();
        self.console_radio.power = if is_on && self.is_awake() { Some(ask) } else { None };
    }

    /// Takes the console's request for a network.
    pub const fn set_console_link(&mut self, link: Link) {
        let (ask, is_awake) = (self.console_radio.next_ask(), self.is_awake());
        self.console_radio.link = if !matches!(link, Link::Off) && is_awake { Some(ask) } else { None };
        self.console_radio.is_cell_only = matches!(link, Link::Cell) && is_awake;
    }

    /// Takes the console's request for a call's camera with no call; true if the screen changed.
    #[must_use]
    pub const fn set_console_camera(&mut self, is_on: bool) -> bool {
        self.is_camera_held = is_on && self.is_awake();
        // Its pictures show, where they do, as they come (`note_own_frame`).
        false
    }

    /// The console's asks for the radio and for a network, by number, and whether it wants the modem's network alone.
    pub const fn console_radio(&self) -> (Option<u32>, Option<u32>, bool) {
        (self.console_radio.power, self.console_radio.link, self.console_radio.is_cell_only)
    }
}
