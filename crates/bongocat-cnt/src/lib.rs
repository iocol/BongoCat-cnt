//! Self-contained extension crate for BongoCat-cnt custom features.
//!
//! All statistics persistence (SQLite WAL), Buddy relay networking (Ed25519 WS v2),
//! capsule/toast formatting, and 42-cell calendar computation live here so upstream
//! `ayangweb/BongoCat` files only carry thin, easy-to-rebase seam hooks.

pub mod buddy;
pub mod emoji_catalog;
pub mod emojis;
pub mod events;
pub mod hud;
pub mod paths;
pub mod stats;

pub use buddy::{
    BuddyConfig, BuddyReaction, BuddyState, BuddyStatus, PeerInfo, RelationshipSnapshot,
    TodayStats,
};
pub use emoji_catalog::{EmojiCatalog, EmojiCategory, EmojiEntry, catalog as emoji_catalog, emoji_zh_name};
pub use emojis::{DEFAULT_EMOJIS, EmojiStore, MAX_EMOJIS};
pub use events::{CntEvent, CntEventSink, noop_sink};
pub use hud::{CalendarCell, CalendarMonthView, build_calendar_month};
pub use paths::CntPaths;
pub use stats::{
    DEFAULT_PILL_SCALE_PERCENT, DailyRecord, MAX_PILL_SCALE_PERCENT, MIN_PILL_SCALE_PERCENT,
    StatsDisplay, StatsSnapshot, StatsState, StatsSummary,
};

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

/// Single entry point owned by `bongocat-app` for all custom BongoCat-cnt features.
#[derive(Clone)]
pub struct CntService {
    pub paths: CntPaths,
    pub stats: StatsState,
    pub buddy: Arc<BuddyState>,
    pub emojis: EmojiStore,
    right_click_resize: Arc<AtomicBool>,
    sink: CntEventSink,
}

impl CntService {
    pub fn initialize(sink: CntEventSink) -> Result<Self, String> {
        let paths = CntPaths::resolve()?;
        Self::initialize_at(paths, sink)
    }

    pub fn initialize_at(paths: CntPaths, sink: CntEventSink) -> Result<Self, String> {
        let stats = StatsState::initialize(&paths, sink.clone())?;
        let buddy = Arc::new(BuddyState::initialize(&paths, stats.clone(), sink.clone())?);
        let emojis = EmojiStore::initialize(&paths);
        let right_click_resize = Arc::new(AtomicBool::new(stats.right_click_resize_enabled()));
        Ok(Self {
            paths,
            stats,
            buddy,
            emojis,
            right_click_resize,
            sink,
        })
    }

    pub fn right_click_resize_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.right_click_resize)
    }

    pub fn right_click_resize_enabled(&self) -> bool {
        self.right_click_resize.load(Ordering::Acquire)
    }

    pub fn set_right_click_resize_enabled(&self, enabled: bool) -> Result<(), String> {
        self.right_click_resize.store(enabled, Ordering::Release);
        self.stats.set_right_click_resize_enabled(enabled)
    }

    pub fn sink(&self) -> CntEventSink {
        self.sink.clone()
    }

    pub fn record_key_press(&self) {
        self.stats.record_key_press();
    }

    pub fn record_mouse_click(&self) {
        self.stats.record_mouse_click();
    }

    pub fn record_gamepad_press(&self) {
        self.stats.record_gamepad_press();
    }

    pub fn record_gamepad_axis(&self, name: &str, value: f32) {
        self.stats.record_gamepad_axis(name, value);
    }

    pub fn calendar_month(&self, year: i32, month: u32) -> Result<CalendarMonthView, String> {
        let snapshot = self.stats.snapshot()?;
        Ok(build_calendar_month(&snapshot, year, month))
    }

    pub fn shutdown(&self) {
        let _ = self.stats.flush();
        self.buddy.shutdown();
    }
}
