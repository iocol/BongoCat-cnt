//! Standalone BongoCat-cnt stats pill & Buddy reaction toast state for the overlay window.
//!
//! Kept in its own file so upstream `plugin_layer.rs` remains untouched during rebases.

use std::time::{Duration, Instant};

const REACTION_TOAST_DURATION: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CntOverlayState {
    pub pill_visible: bool,
    pub pill_position: CntPillPosition,
    pub pill_text: String,
    pub show_details: bool,
    pub details_page: u8,
    pub detail_lines: Vec<String>,
    toast: Option<(String, Instant)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CntPillPosition {
    TopLeft,
    TopRight,
    #[default]
    BottomLeft,
    BottomRight,
}

impl CntPillPosition {
    pub fn parse(value: &str) -> Self {
        match value {
            "top-left" => Self::TopLeft,
            "top-right" => Self::TopRight,
            "bottom-right" => Self::BottomRight,
            _ => Self::BottomLeft,
        }
    }
}

impl CntOverlayState {
    /// Toggles the 2-page details popover (triggered by right-clicking the stats pill).
    pub fn toggle_details(&mut self) {
        self.show_details = !self.show_details;
        if self.show_details {
            self.details_page = 0;
        }
    }

    /// Advances between page 0 (today/last session) and page 1 (top-3 online buddies).
    pub fn next_details_page(&mut self) {
        self.details_page = (self.details_page + 1) % 2;
    }

    /// Shows an incoming Buddy emoji reaction toast at the top center for 8 seconds.
    pub fn show_reaction(&mut self, nickname: &str, emoji: &str, now: Instant) {
        self.toast = Some((format!("{emoji} {nickname}"), now + REACTION_TOAST_DURATION));
    }

    pub fn active_toast(&mut self, now: Instant) -> Option<&str> {
        if let Some((_, expires_at)) = &self.toast {
            if now >= *expires_at {
                self.toast = None;
            }
        }
        self.toast.as_ref().map(|(text, _)| text.as_str())
    }
}
