//! Standalone BongoCat-cnt Buddy relay settings page state for `bongocat-ui`.
//!
//! Kept isolated from upstream `bongocat-ui/src/window/*.rs` so rebasing onto newer
//! `ayangweb/BongoCat` releases touches only a single entry in `navigation.rs` / `render.rs`.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CntBuddyPageState {
    pub server_url: String,
    pub room_id: String,
    pub room_secret: String,
    pub nickname: String,
    pub connected: bool,
    pub error: Option<String>,
}
