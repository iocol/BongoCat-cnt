//! Standalone BongoCat-cnt statistics & 42-cell calendar page state for `bongocat-ui`.
//!
//! Kept isolated from upstream `bongocat-ui/src/window/*.rs` so rebasing onto newer
//! `ayangweb/BongoCat` releases touches only a single entry in `navigation.rs` / `render.rs`.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CntStatsPageState {
    pub show_calendar: bool,
    pub pill_visible: bool,
    pub pill_position: String,
    pub calendar_year: i32,
    pub calendar_month: u32,
    pub today_keys: u64,
    pub today_clicks: u64,
    pub today_active_seconds: u64,
    pub today_gamepad_presses: u64,
    pub today_gamepad_stick_seconds: u64,
}

impl CntStatsPageState {
    pub fn prev_month(&mut self) {
        if self.calendar_month <= 1 {
            self.calendar_month = 12;
            self.calendar_year -= 1;
        } else {
            self.calendar_month -= 1;
        }
    }

    pub fn next_month(&mut self) {
        if self.calendar_month >= 12 {
            self.calendar_month = 1;
            self.calendar_year += 1;
        } else {
            self.calendar_month += 1;
        }
    }
}
