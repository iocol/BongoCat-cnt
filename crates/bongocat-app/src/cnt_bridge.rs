//! Thin bridge connecting `bongocat-cnt` (stats, SQLite WAL, Buddy relay) to
//! the `bongocat-app` runtime snapshot stream and the existing `bongocat-plugin-hud`
//! overlay layer.
//!
//! Keeping this logic in one standalone file lets `bongocat-overlay` stay untouched
//! and limits `main.rs` / `product_windows.rs` / `product_shutdown.rs` to a handful
//! of single-line seam hooks.

use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, SyncSender},
};
use std::time::{Duration, Instant};

use bongocat_cnt::{
    BuddyReaction, BuddyStatus, CntEvent, CntService, PeerInfo, StatsSummary,
    hud::{ReactionBeat, schedule_reaction_beats},
};
use bongocat_plugin_hud::{
    HudConsumer, HudFont, HudInteraction, HudLayer, HudProducer, HudViewport,
    HudViewportReader, HudViewportReporter, latest_hud_channel,
    latest_viewport_channel, load_platform_font,
};
use bongocat_runtime::RuntimeClient;

use crate::cnt_hud::{CntHudBubble, CntHudScene, FloatingEmojiView, render_cnt_hud};

pub(crate) const CNT_PLUGIN_ID: &str = "com.bongocat.cnt";
const REACTION_TOAST_DURATION: Duration = Duration::from_secs(5);
const REACTION_POP_IN_DURATION: Duration = Duration::from_millis(450);
const REACTION_BEAT_DURATION: Duration = Duration::from_millis(300);
const REACTION_FADE_OUT_DURATION: Duration = Duration::from_millis(500);
const REACTION_PULSE_DURATION: Duration = Duration::from_millis(180);
const FLOATING_EMOJI_DURATION: Duration = Duration::from_millis(2800);
const DETAILS_ANIM_DURATION: Duration = Duration::from_millis(180);
const PAGE_SWITCH_ANIM_DURATION: Duration = Duration::from_millis(180);
const MAX_FLOATING_EMOJIS: usize = 24;
const MAX_REACTION_QUEUE: usize = 32;

/// Spec for the native below-cat floating emoji tray window (`1.1.5` layout).
#[derive(Clone, Debug)]
pub(crate) struct ReactionTraySpec {
    pub(crate) emojis: Vec<String>,
    pub(crate) target_nickname: String,
    pub(crate) scale: f32,
}

#[derive(Clone, Debug)]
struct FloatingEmoji {
    emoji: String,
    spawned_at: Instant,
    drift: f32,
}

#[derive(Clone, Debug)]
struct ActiveReaction {
    from_client_id: String,
    from_nickname: String,
    emoji: String,
    combo: u16,
    started_at: Instant,
    last_beat_at: Instant,
    beat_pulse_until: Instant,
    expires_at: Instant,
}

/// Live state shared between the `bongocat-cnt` background event sink and the HUD pump.
#[derive(Clone, Debug)]
struct CntLiveState {
    summary: Option<StatsSummary>,
    buddy_status: Option<BuddyStatus>,
    peers: Vec<PeerInfo>,
    last_error: Option<String>,
    reaction_queue: VecDeque<ReactionBeat>,
    active_reaction: Option<ActiveReaction>,
    floating_emojis: Vec<FloatingEmoji>,
    drift_counter: u64,
    last_pulse_active: bool,
    details_open: bool,
    details_page: u8,
    page_anim_from: f32,
    page_anim_started_at: Option<Instant>,
    buddy_scroll_offset: usize,
    details_anim_from: f32,
    details_anim_started_at: Option<Instant>,
    emoji_bar_peer: Option<String>,
    hovered_target: Option<String>,
    is_gamepad_mode: bool,
    dirty: bool,
    last_keyboard_activity: u64,
    last_mouse_activity: u64,
    last_captured_down: u64,
    diagnostics_seeded: bool,
    model_is_gamepad: bool,
    last_model_check: Option<Instant>,
}

impl Default for CntLiveState {
    fn default() -> Self {
        Self {
            summary: None,
            buddy_status: None,
            peers: Vec::new(),
            last_error: None,
            reaction_queue: VecDeque::new(),
            active_reaction: None,
            floating_emojis: Vec::new(),
            drift_counter: 0,
            last_pulse_active: false,
            details_open: false,
            details_page: 0,
            page_anim_from: 0.0,
            page_anim_started_at: None,
            buddy_scroll_offset: 0,
            details_anim_from: 0.0,
            details_anim_started_at: None,
            emoji_bar_peer: None,
            hovered_target: None,
            is_gamepad_mode: false,
            dirty: true,
            last_keyboard_activity: 0,
            last_mouse_activity: 0,
            last_captured_down: 0,
            diagnostics_seeded: false,
            model_is_gamepad: false,
            last_model_check: None,
        }
    }
}

/// Overlay-side channel handles handed to `OverlayInteractionSinks`.
pub(crate) struct CntOverlayHandles {
    pub(crate) hud_consumer: HudConsumer,
    pub(crate) interaction_sender: SyncSender<HudInteraction>,
    pub(crate) viewport_reporter: HudViewportReporter,
}

/// Optional upstream `PluginService` overlay handles that `CntBridge` proxies through.
pub(crate) struct UpstreamPluginOverlay {
    pub(crate) hud_consumer: HudConsumer,
    pub(crate) interaction_sender: SyncSender<HudInteraction>,
    pub(crate) viewport_reporter: HudViewportReporter,
}

pub(crate) struct CntBridge {
    service: Arc<CntService>,
    live: Arc<Mutex<CntLiveState>>,
    proxy_producer: HudProducer,
    proxy_viewport_reader: HudViewportReader,
    proxy_interaction_receiver: Receiver<HudInteraction>,
    upstream: Option<UpstreamPluginOverlay>,
    hud_font: Option<HudFont>,
    last_viewport: HudViewport,
    last_upstream_layer: Option<HudLayer>,
    last_reaction_expired: bool,
    was_animating_reaction: bool,
}

impl CntBridge {
    pub(crate) fn start(
        upstream: Option<UpstreamPluginOverlay>,
    ) -> Result<(Self, CntOverlayHandles), String> {
        let live = Arc::new(Mutex::new(CntLiveState::default()));
        let sink_live = Arc::clone(&live);
        let sink = Arc::new(move |event: CntEvent| {
            let Ok(mut state) = sink_live.lock() else {
                return;
            };
            match event {
                CntEvent::StatsToday(summary) => {
                    state.summary = Some(summary);
                    state.dirty = true;
                }
                CntEvent::BuddyStatus(status) => {
                    state.peers = status.peers.clone();
                    if state.emoji_bar_peer.as_deref().is_some_and(|sel| {
                        !state.peers.iter().any(|p| p.online && p.client_id == sel)
                    }) {
                        state.emoji_bar_peer = None;
                    }
                    clamp_buddy_scroll(&mut state);
                    state.buddy_status = Some(status);
                    state.dirty = true;
                }
                CntEvent::BuddyPeers(peers) => {
                    state.peers = peers;
                    if state.emoji_bar_peer.as_deref().is_some_and(|sel| {
                        !state.peers.iter().any(|p| p.online && p.client_id == sel)
                    }) {
                        state.emoji_bar_peer = None;
                    }
                    clamp_buddy_scroll(&mut state);
                    state.dirty = true;
                }
                CntEvent::BuddyRelationship(rel) => {
                    let blocked: std::collections::HashSet<&str> =
                        rel.blocked.iter().map(String::as_str).collect();
                    if !blocked.is_empty() {
                        state
                            .peers
                            .retain(|p| !blocked.contains(p.client_id.as_str()));
                        state
                            .reaction_queue
                            .retain(|r| !blocked.contains(r.from_client_id.as_str()));
                        if state
                            .active_reaction
                            .as_ref()
                            .is_some_and(|r| blocked.contains(r.from_client_id.as_str()))
                        {
                            state.active_reaction = None;
                        }
                        if state
                            .emoji_bar_peer
                            .as_deref()
                            .is_some_and(|sel| blocked.contains(sel))
                        {
                            state.emoji_bar_peer = None;
                        }
                        clamp_buddy_scroll(&mut state);
                        state.dirty = true;
                    }
                }
                CntEvent::BuddyError(error) => {
                    state.last_error = Some(error);
                    state.dirty = true;
                }
                CntEvent::BuddyReaction(reaction) => {
                    enqueue_reaction(&mut state, &reaction, Instant::now());
                    state.dirty = true;
                }
            }
        });

        let service = Arc::new(CntService::initialize(sink)?);
        if let Ok(summary) = service.stats.summary()
            && let Ok(mut state) = live.lock()
        {
            state.summary = Some(summary);
            state.dirty = true;
        }
        if let Ok(status) = service.buddy.get_status()
            && let Ok(mut state) = live.lock()
        {
            state.peers = status.peers.clone();
            state.buddy_status = Some(status);
        }
        if let Ok(reactions) = service.buddy.take_reactions()
            && !reactions.is_empty()
            && let Ok(mut state) = live.lock()
        {
            let now = Instant::now();
            for reaction in reactions {
                enqueue_reaction(&mut state, &reaction, now);
            }
            state.dirty = true;
        }

        let (proxy_producer, hud_consumer) = latest_hud_channel();
        let (viewport_reporter, proxy_viewport_reader) = latest_viewport_channel();
        let (interaction_sender, proxy_interaction_receiver) = mpsc::sync_channel(16);

        let hud_font = load_platform_font().ok();

        let bridge = Self {
            service,
            live,
            proxy_producer,
            proxy_viewport_reader,
            proxy_interaction_receiver,
            upstream,
            hud_font,
            last_viewport: HudViewport::unusable(),
            last_upstream_layer: None,
            last_reaction_expired: true,
            was_animating_reaction: false,
        };
        let handles = CntOverlayHandles {
            hud_consumer,
            interaction_sender,
            viewport_reporter,
        };
        Ok((bridge, handles))
    }

    pub(crate) fn service(&self) -> Arc<CntService> {
        Arc::clone(&self.service)
    }

    /// Returns true while a capsule card-shuffle, rising emoji fountain,
    /// details popover scale transition, or Today/Buddies morph is animating.
    pub(crate) fn is_animating_reaction(&self) -> bool {
        let now = Instant::now();
        self.live.lock().ok().is_some_and(|state| {
            if current_details_anim(&state, now).1 || current_page_anim(&state, now).1 {
                return true;
            }
            if !state.reaction_queue.is_empty() || !state.floating_emojis.is_empty() {
                return true;
            }
            let Some(active) = state.active_reaction.as_ref() else {
                return false;
            };
            if active.expires_at <= now {
                return false;
            }
            now.saturating_duration_since(active.started_at) < REACTION_POP_IN_DURATION
                || now.saturating_duration_since(active.last_beat_at) < REACTION_BEAT_DURATION
                || active.expires_at.saturating_duration_since(now) < REACTION_FADE_OUT_DURATION
        })
    }

    pub(crate) fn is_reaction_tray_open(&self) -> bool {
        self.desired_reaction_tray().is_some()
    }

    pub(crate) fn desired_reaction_tray(&self) -> Option<ReactionTraySpec> {
        if !self.last_viewport.is_usable() {
            return None;
        }
        let emojis = self.service.emojis.list();
        if emojis.is_empty() {
            return None;
        }
        let state = self.live.lock().ok()?;
        let visible = state.summary.as_ref().is_some_and(|s| s.display.visible);
        if !visible || !state.details_open || state.details_page % 2 != 1 {
            return None;
        }
        let selected = state.emoji_bar_peer.as_deref()?;
        let peer = state
            .peers
            .iter()
            .find(|p| p.online && p.client_id == selected)?;
        let logical_w = (self.last_viewport.width as f32 / self.last_viewport.scale).max(1.0);
        let logical_h = (self.last_viewport.height as f32 / self.last_viewport.scale).max(1.0);
        let display = state
            .summary
            .as_ref()
            .map(|s| s.display.clone())
            .unwrap_or_default();
        let ui_s = crate::cnt_hud::effective_hud_ui_scale(logical_w, logical_h, &display);
        Some(ReactionTraySpec {
            emojis,
            target_nickname: peer.client_id.clone(),
            scale: self.last_viewport.scale * ui_s,
        })
    }

    pub(crate) fn send_tray_emoji(&mut self, index: usize) {
        let emojis = self.service.emojis.list();
        let Some(emoji) = emojis.get(index).cloned() else {
            return;
        };
        let Ok(mut state) = self.live.lock() else {
            return;
        };
        let Some(target_id) = state
            .emoji_bar_peer
            .clone()
            .or_else(|| state.peers.iter().find(|p| p.online).map(|p| p.client_id.clone()))
        else {
            return;
        };
        let peer_name = state
            .peers
            .iter()
            .find(|p| p.client_id == target_id)
            .map(|p| p.nickname.clone())
            .unwrap_or_else(|| "好友".to_owned());
        match self.service.buddy.send_reaction(target_id, emoji.clone()) {
            Ok(combo) => {
                let now = Instant::now();
                let started_at = state
                    .active_reaction
                    .as_ref()
                    .filter(|r| r.from_client_id == "self" && r.emoji == emoji)
                    .map(|r| r.started_at)
                    .unwrap_or(now);
                state.active_reaction = Some(ActiveReaction {
                    from_client_id: "self".to_owned(),
                    from_nickname: format!("已发给 {peer_name}"),
                    emoji,
                    combo,
                    started_at,
                    last_beat_at: now,
                    beat_pulse_until: now + REACTION_PULSE_DURATION,
                    expires_at: now + Duration::from_secs(3),
                });
                state.dirty = true;
            }
            Err(error) => {
                state.last_error = Some(error);
                state.dirty = true;
            }
        }
    }

    pub(crate) fn close_reaction_tray(&mut self) {
        if let Ok(mut state) = self.live.lock()
            && state.emoji_bar_peer.take().is_some()
        {
            state.dirty = true;
        }
    }

    /// Reads monotonic input counters and gamepad sticks without modifying
    /// `bongocat-runtime`'s input protocol.
    pub(crate) fn observe_runtime(&self, runtime: &RuntimeClient) {
        let diag = runtime.input_diagnostics();
        let gamepad_connected = runtime.connected_gamepad_count() > 0;
        let should_check_model = self
            .live
            .lock()
            .ok()
            .is_some_and(|s| s.last_model_check.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)));
        let polled_model_gamepad = if should_check_model {
            Some(
                runtime
                    .snapshot()
                    .active_model
                    .is_some_and(|m| m.id.as_str().to_ascii_lowercase().contains("gamepad")),
            )
        } else {
            None
        };

        let (key_delta, mouse_delta, gamepad_delta) = {
            let Ok(mut state) = self.live.lock() else {
                return;
            };
            if let Some(is_gp_model) = polled_model_gamepad {
                state.model_is_gamepad = is_gp_model;
                state.last_model_check = Some(Instant::now());
            }
            let next_gamepad_mode = gamepad_connected || state.model_is_gamepad;
            if state.is_gamepad_mode != next_gamepad_mode {
                state.is_gamepad_mode = next_gamepad_mode;
                state.dirty = true;
            }
            if !state.diagnostics_seeded {
                state.last_keyboard_activity = diag.keyboard_activity;
                state.last_mouse_activity = diag.mouse_activity;
                state.last_captured_down = diag.captured_down;
                state.diagnostics_seeded = true;
                (0, 0, 0)
            } else {
                let kd = diag
                    .keyboard_activity
                    .saturating_sub(state.last_keyboard_activity);
                let md = diag
                    .mouse_activity
                    .saturating_sub(state.last_mouse_activity);
                let cd = diag.captured_down.saturating_sub(state.last_captured_down);
                let gd = cd.saturating_sub(kd.saturating_add(md));
                state.last_keyboard_activity = diag.keyboard_activity;
                state.last_mouse_activity = diag.mouse_activity;
                state.last_captured_down = diag.captured_down;
                (kd, md, gd)
            }
        };

        for _ in 0..key_delta {
            self.service.record_key_press();
        }
        for _ in 0..mouse_delta {
            self.service.record_mouse_click();
        }
        for _ in 0..gamepad_delta {
            self.service.record_gamepad_press();
        }
        // Push the updated pill counters right away instead of waiting up to
        // 1000ms for `spawn_stats_worker`'s periodic flush event.
        if (key_delta > 0 || mouse_delta > 0 || gamepad_delta > 0)
            && let Ok(summary) = self.service.stats.summary()
            && let Ok(mut state) = self.live.lock()
        {
            state.summary = Some(summary);
            state.dirty = true;
        }

        if gamepad_connected {
            let model_input = runtime.snapshot().model_input;
            self.service
                .record_gamepad_axis("LeftStickX", model_input.stick_left_x);
            self.service
                .record_gamepad_axis("LeftStickY", model_input.stick_left_y);
            self.service
                .record_gamepad_axis("RightStickX", model_input.stick_right_x);
            self.service
                .record_gamepad_axis("RightStickY", model_input.stick_right_y);
        }
    }

    /// Forwards viewport/interactions and re-rasterizes the HUD layer only when dirty.
    pub(crate) fn tick_hud(&mut self) {
        let viewport = self.proxy_viewport_reader.latest();
        let viewport_changed = viewport != self.last_viewport;
        if viewport_changed {
            self.last_viewport = viewport;
            if let Some(upstream) = &self.upstream {
                upstream.viewport_reporter.publish(viewport);
            }
        }

        while let Ok(interaction) = self.proxy_interaction_receiver.try_recv() {
            if interaction.plugin == CNT_PLUGIN_ID {
                if let Ok(mut state) = self.live.lock() {
                    let event_now = Instant::now();
                    match interaction.id.as_str() {
                        "panel_right_click" => {
                            if !state.details_open {
                                state.buddy_scroll_offset = 0;
                                state.emoji_bar_peer = None;
                                set_details_page(&mut state, 0, false, event_now);
                                set_details_open(&mut state, true, event_now);
                            } else {
                                state.emoji_bar_peer = None;
                                set_details_open(&mut state, false, event_now);
                            }
                        }
                        "pill_toggle" => {
                            if !state.details_open {
                                state.emoji_bar_peer = None;
                                state.buddy_scroll_offset = 0;
                                let target_page = if state.peers.iter().any(|p| p.online) {
                                    1
                                } else {
                                    0
                                };
                                set_details_page(&mut state, target_page, false, event_now);
                                set_details_open(&mut state, true, event_now);
                            } else {
                                state.emoji_bar_peer = None;
                                set_details_open(&mut state, false, event_now);
                            }
                        }
                        "tab_today" => {
                            state.emoji_bar_peer = None;
                            let animate = state.details_open;
                            set_details_page(&mut state, 0, animate, event_now);
                        }
                        "tab_buddies" => {
                            state.buddy_scroll_offset = 0;
                            state.emoji_bar_peer = None;
                            let animate = state.details_open;
                            set_details_page(&mut state, 1, animate, event_now);
                        }
                        "panel_wheel_up" => {
                            if state.details_open && state.details_page % 2 == 1 {
                                let next = state.buddy_scroll_offset.saturating_sub(1);
                                if next != state.buddy_scroll_offset {
                                    state.buddy_scroll_offset = next;
                                    state.dirty = true;
                                }
                            }
                        }
                        "panel_wheel_down" => {
                            if state.details_open && state.details_page % 2 == 1 {
                                let max_offset = max_buddy_scroll_offset(&state.peers);
                                let next = (state.buddy_scroll_offset + 1).min(max_offset);
                                if next != state.buddy_scroll_offset {
                                    state.buddy_scroll_offset = next;
                                    state.dirty = true;
                                }
                            }
                        }
                        "page_next" => {
                            state.emoji_bar_peer = None;
                            state.buddy_scroll_offset = 0;
                            let next_page = state.details_page.wrapping_add(1) % 2;
                            let animate = state.details_open;
                            set_details_page(&mut state, next_page, animate, event_now);
                        }
                        "details_body" => {}
                        "outside_click" => {
                            if state.emoji_bar_peer.take().is_some() {
                                state.dirty = true;
                            }
                        }
                        "hover_clear" => {
                            if state.hovered_target.take().is_some() {
                                state.dirty = true;
                            }
                        }
                        id if id.starts_with("hover:") => {
                            if let Some(rest) = id.strip_prefix("hover:")
                                && state.hovered_target.as_deref() != Some(rest)
                            {
                                state.hovered_target = Some(rest.to_owned());
                                state.dirty = true;
                            }
                        }
                        "details_close" => {
                            state.emoji_bar_peer = None;
                            set_details_open(&mut state, false, event_now);
                        }
                        id if id.starts_with("peer_select:") => {
                            if let Some(rest) = id.strip_prefix("peer_select:") {
                                let peer_id = rest.to_owned();
                                if state.emoji_bar_peer.as_deref() == Some(peer_id.as_str()) {
                                    state.emoji_bar_peer = None;
                                } else {
                                    state.emoji_bar_peer = Some(peer_id);
                                }
                                state.dirty = true;
                            }
                        }
                        id if id.starts_with("react_emoji:") => {
                            let idx: Option<usize> = id
                                .strip_prefix("react_emoji:")
                                .and_then(|s| s.parse().ok());
                            let target_id = state
                                .emoji_bar_peer
                                .clone()
                                .or_else(|| state.peers.iter().find(|p| p.online).map(|p| p.client_id.clone()));
                            let emojis = self.service.emojis.list();
                            if let (Some(idx), Some(target_id)) = (idx, target_id)
                                && let Some(emoji) = emojis.get(idx)
                            {
                                let peer_name = state
                                    .peers
                                    .iter()
                                    .find(|p| p.client_id == target_id)
                                    .map(|p| p.nickname.clone())
                                    .unwrap_or_else(|| "好友".to_owned());
                                match self
                                    .service
                                    .buddy
                                    .send_reaction(target_id, emoji.clone())
                                {
                                    Ok(combo) => {
                                        let now = Instant::now();
                                        let started_at = state
                                            .active_reaction
                                            .as_ref()
                                            .filter(|r| {
                                                r.from_client_id == "self" && r.emoji == *emoji
                                            })
                                            .map(|r| r.started_at)
                                            .unwrap_or(now);
                                        state.active_reaction = Some(ActiveReaction {
                                            from_client_id: "self".to_owned(),
                                            from_nickname: format!("已发给 {peer_name}"),
                                            emoji: emoji.clone(),
                                            combo,
                                            started_at,
                                            last_beat_at: now,
                                            beat_pulse_until: now + REACTION_PULSE_DURATION,
                                            expires_at: now + Duration::from_secs(3),
                                        });
                                        state.dirty = true;
                                    }
                                    Err(error) => {
                                        state.last_error = Some(error);
                                        state.dirty = true;
                                    }
                                }
                            }
                        }
                        id if id.starts_with("react:") => {
                            let Some(rest) = id.strip_prefix("react:") else {
                                continue;
                            };
                            let target_id = rest.to_owned();
                            let peer_name = state
                                .peers
                                .iter()
                                .find(|p| p.client_id == target_id)
                                .map(|p| p.nickname.clone())
                                .unwrap_or_else(|| "好友".to_owned());
                            match self.service.buddy.send_reaction(target_id, "👍".to_owned()) {
                                Ok(combo) => {
                                    let now = Instant::now();
                                    let started_at = state
                                        .active_reaction
                                        .as_ref()
                                        .filter(|r| r.from_client_id == "self" && r.emoji == "👍")
                                        .map(|r| r.started_at)
                                        .unwrap_or(now);
                                    state.active_reaction = Some(ActiveReaction {
                                        from_client_id: "self".to_owned(),
                                        from_nickname: format!("已发给 {peer_name}"),
                                        emoji: "👍".to_owned(),
                                        combo,
                                        started_at,
                                        last_beat_at: now,
                                        beat_pulse_until: now + REACTION_PULSE_DURATION,
                                        expires_at: now + Duration::from_secs(3),
                                    });
                                    state.dirty = true;
                                }
                                Err(error) => {
                                    state.last_error = Some(error);
                                    state.dirty = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            } else if let Some(upstream) = &self.upstream {
                let _ = upstream.interaction_sender.try_send(interaction);
            }
        }

        let upstream_layer_changed = if let Some(upstream) = &self.upstream {
            if let Some(layer) = upstream.hud_consumer.take_latest() {
                let changed = self.last_upstream_layer.as_ref() != Some(&layer);
                self.last_upstream_layer = Some(layer);
                changed
            } else {
                false
            }
        } else {
            false
        };

        let now = Instant::now();
        let (snapshot, reaction_expired_transition) = {
            let Ok(mut state) = self.live.lock() else {
                return;
            };
            // Pop at most one due beat per tick so rapid overdue beats still animate visibly.
            if state
                .reaction_queue
                .front()
                .is_some_and(|beat| beat.play_at <= now)
                && let Some(beat) = state.reaction_queue.pop_front()
            {
                let same_bubble = state
                    .active_reaction
                    .as_ref()
                    .filter(|r| r.expires_at > now)
                    .is_some_and(|r| {
                        r.from_client_id == beat.from_client_id && r.emoji == beat.emoji
                    });
                let started_at = if same_bubble {
                    state
                        .active_reaction
                        .as_ref()
                        .map(|r| r.started_at)
                        .unwrap_or(now)
                } else {
                    now
                };
                state.active_reaction = Some(ActiveReaction {
                    from_client_id: beat.from_client_id,
                    from_nickname: beat.from_nickname,
                    emoji: beat.emoji.clone(),
                    combo: beat.combo,
                    started_at,
                    last_beat_at: now,
                    beat_pulse_until: now + REACTION_PULSE_DURATION,
                    expires_at: now + REACTION_TOAST_DURATION,
                });
                // Spawn 1.1.5 swaying rising emoji particle + activate `📢` horn.
                state.drift_counter = state.drift_counter.wrapping_add(1);
                let hash = state
                    .drift_counter
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let drift = ((hash >> 48) as f32 / 32767.5) - 1.0;
                if state.floating_emojis.len() >= MAX_FLOATING_EMOJIS {
                    state.floating_emojis.remove(0);
                }
                state.floating_emojis.push(FloatingEmoji {
                    emoji: beat.emoji,
                    spawned_at: now,
                    drift: drift.clamp(-1.0, 1.0),
                });
                state.dirty = true;
            }
            let prev_float_count = state.floating_emojis.len();
            state
                .floating_emojis
                .retain(|item| now.saturating_duration_since(item.spawned_at) < FLOATING_EMOJI_DURATION);
            if state.floating_emojis.len() != prev_float_count {
                state.dirty = true;
            }
            let active_reaction = state
                .active_reaction
                .as_ref()
                .filter(|r| r.expires_at > now)
                .cloned();
            let (details_anim, details_animating) = current_details_anim(&state, now);
            if !details_animating {
                state.details_anim_started_at = None;
                state.details_anim_from = if state.details_open { 1.0 } else { 0.0 };
            }
            let (details_page_anim, page_animating) = current_page_anim(&state, now);
            if !page_animating {
                state.page_anim_started_at = None;
                state.page_anim_from = if state.details_page % 2 == 1 { 1.0 } else { 0.0 };
            }
            let animating_now = details_animating
                || page_animating
                || !state.floating_emojis.is_empty()
                || active_reaction.as_ref().is_some_and(|r| {
                    now.saturating_duration_since(r.started_at) < REACTION_POP_IN_DURATION
                        || now.saturating_duration_since(r.last_beat_at) < REACTION_BEAT_DURATION
                        || r.expires_at.saturating_duration_since(now) < REACTION_FADE_OUT_DURATION
                });
            let settle_frame = self.was_animating_reaction && !animating_now;
            self.was_animating_reaction = animating_now;
            let pulse_active = active_reaction
                .as_ref()
                .is_some_and(|r| r.beat_pulse_until > now);
            if pulse_active != state.last_pulse_active {
                state.last_pulse_active = pulse_active;
                state.dirty = true;
            }
            let expired_now = active_reaction.is_none() && state.floating_emojis.is_empty();
            if active_reaction.is_none() && state.active_reaction.is_some() {
                state.active_reaction = None;
                state.dirty = true;
            }
            let expired_transition = expired_now != self.last_reaction_expired;
            self.last_reaction_expired = expired_now;
            let need_compose = state.dirty
                || viewport_changed
                || upstream_layer_changed
                || expired_transition
                || animating_now
                || settle_frame;
            if !need_compose {
                return;
            }
            state.dirty = false;
            (
                (
                    state.summary.clone(),
                    state.peers.clone(),
                    active_reaction,
                    state.floating_emojis.clone(),
                    state.details_open,
                    state.details_page,
                    details_page_anim,
                    state.buddy_scroll_offset,
                    details_anim,
                    state.emoji_bar_peer.clone(),
                    state.hovered_target.clone(),
                    state.is_gamepad_mode,
                ),
                expired_transition,
            )
        };
        let _ = reaction_expired_transition;

        if !viewport.is_usable() {
            return;
        }

        let (
            summary,
            peers,
            active_reaction,
            floating_emojis,
            details_open,
            details_page,
            details_page_anim,
            buddy_scroll_offset,
            details_anim,
            emoji_bar_peer,
            hovered_target,
            is_gamepad,
        ) = snapshot;
        let Some(summary) = summary else {
            return;
        };
        let show_pill = summary.display.visible;
        let has_fx = active_reaction.is_some() || !floating_emojis.is_empty();
        let cnt_layer = if let Some(font) = &self.hud_font
            && (show_pill || has_fx)
        {
            let bubble = active_reaction.as_ref().map(|reaction| CntHudBubble {
                nickname: &reaction.from_nickname,
                emoji: &reaction.emoji,
                combo: reaction.combo,
                age_secs: now.saturating_duration_since(reaction.started_at).as_secs_f32(),
                beat_age_secs: now
                    .saturating_duration_since(reaction.last_beat_at)
                    .as_secs_f32(),
                ttl_remaining_secs: reaction
                    .expires_at
                    .saturating_duration_since(now)
                    .as_secs_f32(),
            });
            let float_views: Vec<FloatingEmojiView<'_>> = floating_emojis
                .iter()
                .map(|f| FloatingEmojiView {
                    emoji: &f.emoji,
                    age_secs: now.saturating_duration_since(f.spawned_at).as_secs_f32(),
                    drift: f.drift,
                })
                .collect();
            let scene = CntHudScene {
                summary: &summary,
                peers: &peers,
                is_gamepad,
                details_open,
                details_page,
                details_page_anim,
                buddy_scroll_offset,
                details_anim,
                emoji_bar_peer: emoji_bar_peer.as_deref(),
                hovered_target: hovered_target.as_deref(),
                bubble,
                floating_emojis: &float_views,
            };
            render_cnt_hud(font, viewport, CNT_PLUGIN_ID, &scene)
                .filter(|layer| !layer.is_empty())
        } else {
            None
        };

        let merged = match (self.last_upstream_layer.as_ref(), cnt_layer) {
            (Some(upstream), Some(cnt)) if !upstream.is_empty() => merge_layers(upstream, &cnt, viewport),
            (_, Some(cnt)) => cnt,
            (Some(upstream), None) => upstream.clone(),
            (None, None) => HudLayer::empty(),
        };
        self.proxy_producer.publish(merged);
    }
}

fn max_buddy_scroll_offset(peers: &[PeerInfo]) -> usize {
    let online_count = peers.iter().filter(|p| p.online).count();
    online_count.saturating_sub(online_count.min(3))
}

fn clamp_buddy_scroll(state: &mut CntLiveState) {
    let max_offset = max_buddy_scroll_offset(&state.peers);
    if state.buddy_scroll_offset > max_offset {
        state.buddy_scroll_offset = max_offset;
    }
}

fn current_details_anim(state: &CntLiveState, now: Instant) -> (f32, bool) {
    let target = if state.details_open { 1.0 } else { 0.0 };
    let Some(started_at) = state.details_anim_started_at else {
        return (target, false);
    };
    let elapsed = now.saturating_duration_since(started_at).as_secs_f32();
    let total = DETAILS_ANIM_DURATION.as_secs_f32().max(0.001);
    if elapsed >= total {
        return (target, false);
    }
    let t = (elapsed / total).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powi(3);
    let value = state.details_anim_from + (target - state.details_anim_from) * ease;
    (value.clamp(0.0, 1.0), true)
}

fn current_page_anim(state: &CntLiveState, now: Instant) -> (f32, bool) {
    let target = if state.details_page % 2 == 1 { 1.0 } else { 0.0 };
    let Some(started_at) = state.page_anim_started_at else {
        return (target, false);
    };
    let elapsed = now.saturating_duration_since(started_at).as_secs_f32();
    let total = PAGE_SWITCH_ANIM_DURATION.as_secs_f32().max(0.001);
    if elapsed >= total {
        return (target, false);
    }
    let t = (elapsed / total).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powi(3);
    let value = state.page_anim_from + (target - state.page_anim_from) * ease;
    (value.clamp(0.0, 1.0), true)
}

fn set_details_page(state: &mut CntLiveState, page: u8, animate: bool, now: Instant) {
    let next = page % 2;
    let target = if next == 1 { 1.0 } else { 0.0 };
    if animate && state.details_page != next {
        state.page_anim_from = current_page_anim(state, now).0;
        state.page_anim_started_at = Some(now);
    } else if !animate {
        state.page_anim_from = target;
        state.page_anim_started_at = None;
    }
    state.details_page = next;
    state.dirty = true;
}

fn set_details_open(state: &mut CntLiveState, open: bool, now: Instant) {
    if state.details_open == open {
        return;
    }
    let (current, _) = current_details_anim(state, now);
    state.details_anim_from = current;
    state.details_open = open;
    state.details_anim_started_at = Some(now);
    state.dirty = true;
}

fn enqueue_reaction(state: &mut CntLiveState, reaction: &BuddyReaction, now: Instant) {
    let owned_anchor = state
        .reaction_queue
        .back()
        .map(|b| {
            (
                b.from_client_id.clone(),
                b.emoji.clone(),
                b.combo,
                b.play_at,
            )
        })
        .or_else(|| {
            state.active_reaction.as_ref().map(|r| {
                let anchor_time = r
                    .beat_pulse_until
                    .checked_sub(REACTION_PULSE_DURATION)
                    .unwrap_or(now);
                (
                    r.from_client_id.clone(),
                    r.emoji.clone(),
                    r.combo,
                    anchor_time,
                )
            })
        });
    let anchor = owned_anchor
        .as_ref()
        .map(|(id, emoji, combo, time)| (id.as_str(), emoji.as_str(), *combo, *time));
    for beat in schedule_reaction_beats(reaction, anchor, now) {
        if state.reaction_queue.len() >= MAX_REACTION_QUEUE {
            state.reaction_queue.pop_front();
        }
        state.reaction_queue.push_back(beat);
    }
}

/// Composites two non-empty premultiplied RGBA8 `HudLayer`s onto one shared quad.
fn merge_layers(base: &HudLayer, overlay: &HudLayer, viewport: HudViewport) -> HudLayer {
    if base.window_width != viewport.width || base.window_height != viewport.height {
        return overlay.clone();
    }
    if overlay.window_width != viewport.width || overlay.window_height != viewport.height {
        return base.clone();
    }
    let min_x = base.origin_x.min(overlay.origin_x).floor().max(0.0);
    let min_y = base.origin_y.min(overlay.origin_y).floor().max(0.0);
    let max_x = (base.origin_x + base.width as f32)
        .max(overlay.origin_x + overlay.width as f32)
        .min(viewport.width as f32);
    let max_y = (base.origin_y + base.height as f32)
        .max(overlay.origin_y + overlay.height as f32)
        .min(viewport.height as f32);
    if max_x <= min_x || max_y <= min_y {
        return overlay.clone();
    }
    let width = (max_x - min_x).ceil() as u32;
    let height = (max_y - min_y).ceil() as u32;
    let mut pixels = vec![0u8; width as usize * height as usize * 4];

    for layer in [base, overlay] {
        let offset_x = (layer.origin_x - min_x).round().max(0.0) as u32;
        let offset_y = (layer.origin_y - min_y).round().max(0.0) as u32;
        for row in 0..layer.height {
            let ty = offset_y + row;
            if ty >= height {
                break;
            }
            for col in 0..layer.width {
                let tx = offset_x + col;
                if tx >= width {
                    break;
                }
                let src = (row as usize * layer.width as usize + col as usize) * 4;
                let dst = (ty as usize * width as usize + tx as usize) * 4;
                let alpha = f32::from(layer.pixels[src + 3]) / 255.0;
                if alpha <= 0.0 {
                    continue;
                }
                let inv = 1.0 - alpha;
                for c in 0..4 {
                    let v = f32::from(layer.pixels[src + c]) + f32::from(pixels[dst + c]) * inv;
                    pixels[dst + c] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    let mut targets = Vec::with_capacity(base.targets.len() + overlay.targets.len());
    targets.extend(base.targets.iter().cloned());
    targets.extend(overlay.targets.iter().cloned());

    HudLayer {
        width,
        height,
        pixels,
        origin_x: min_x,
        origin_y: min_y,
        window_width: viewport.width,
        window_height: viewport.height,
        targets,
    }
}
