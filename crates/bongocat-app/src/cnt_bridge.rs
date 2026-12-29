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
    hud::{ReactionBeat, format_detail_lines, format_pill_text, schedule_reaction_beats},
};
use bongocat_plugin_hud::{
    HudCompositor, HudConsumer, HudInteraction, HudLayer, HudProducer, HudViewport,
    HudViewportReader, HudViewportReporter, PluginHudFrame, latest_hud_channel,
    latest_viewport_channel, load_platform_font,
};
use bongocat_plugin_sdk::{ActionIcon, Anchor, PluginView, UiNode};
use bongocat_runtime::RuntimeClient;

pub(crate) const CNT_PLUGIN_ID: &str = "com.bongocat.cnt";
const REACTION_TOAST_DURATION: Duration = Duration::from_secs(8);
const REACTION_PULSE_DURATION: Duration = Duration::from_millis(180);
const MAX_REACTION_QUEUE: usize = 32;

#[derive(Clone, Debug)]
struct ActiveReaction {
    from_client_id: String,
    from_nickname: String,
    emoji: String,
    combo: u16,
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
    last_pulse_active: bool,
    details_open: bool,
    details_page: u8,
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
            last_pulse_active: false,
            details_open: false,
            details_page: 0,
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
    compositor: Option<HudCompositor>,
    last_viewport: HudViewport,
    last_upstream_layer: Option<HudLayer>,
    last_reaction_expired: bool,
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
                    state.buddy_status = Some(status);
                    state.dirty = true;
                }
                CntEvent::BuddyPeers(peers) => {
                    state.peers = peers;
                    state.dirty = true;
                }
                CntEvent::BuddyRelationship(_) => {}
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

        let compositor = load_platform_font().ok().map(HudCompositor::new);

        let bridge = Self {
            service,
            live,
            proxy_producer,
            proxy_viewport_reader,
            proxy_interaction_receiver,
            upstream,
            compositor,
            last_viewport: HudViewport::unusable(),
            last_upstream_layer: None,
            last_reaction_expired: true,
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

    /// Returns true while a combo beat is waiting to play or pulsing on screen.
    pub(crate) fn has_pending_reaction_beats(&self) -> bool {
        let now = Instant::now();
        self.live.lock().ok().is_some_and(|state| {
            !state.reaction_queue.is_empty()
                || state
                    .active_reaction
                    .as_ref()
                    .is_some_and(|r| r.beat_pulse_until > now)
        })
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
                    match interaction.id.as_str() {
                        "pill_toggle" => {
                            state.details_open = !state.details_open;
                            state.dirty = true;
                        }
                        "page_next" => {
                            state.details_page = state.details_page.wrapping_add(1) % 2;
                            state.dirty = true;
                        }
                        "details_close" => {
                            state.details_open = false;
                            state.dirty = true;
                        }
                        id if id.starts_with("react:") => {
                            let target_id = id["react:".len()..].to_owned();
                            let peer_name = state
                                .peers
                                .iter()
                                .find(|p| p.client_id == target_id)
                                .map(|p| p.nickname.clone())
                                .unwrap_or_else(|| "好友".to_owned());
                            match self.service.buddy.send_reaction(target_id, "👍".to_owned()) {
                                Ok(combo) => {
                                    let now = Instant::now();
                                    state.active_reaction = Some(ActiveReaction {
                                        from_client_id: "self".to_owned(),
                                        from_nickname: format!("已发给 {peer_name}"),
                                        emoji: "👍".to_owned(),
                                        combo,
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
                state.active_reaction = Some(ActiveReaction {
                    from_client_id: beat.from_client_id,
                    from_nickname: beat.from_nickname,
                    emoji: beat.emoji,
                    combo: beat.combo,
                    beat_pulse_until: now + REACTION_PULSE_DURATION,
                    expires_at: now + REACTION_TOAST_DURATION,
                });
                state.dirty = true;
            }
            let active_reaction = state
                .active_reaction
                .as_ref()
                .filter(|r| r.expires_at > now)
                .cloned();
            let pulse_active = active_reaction
                .as_ref()
                .is_some_and(|r| r.beat_pulse_until > now);
            if pulse_active != state.last_pulse_active {
                state.last_pulse_active = pulse_active;
                state.dirty = true;
            }
            let expired_now = active_reaction.is_none();
            if expired_now && state.active_reaction.is_some() {
                state.active_reaction = None;
                state.dirty = true;
            }
            let expired_transition = expired_now != self.last_reaction_expired;
            self.last_reaction_expired = expired_now;
            let need_compose = state.dirty
                || viewport_changed
                || upstream_layer_changed
                || expired_transition;
            if !need_compose {
                return;
            }
            state.dirty = false;
            (
                (
                    state.summary.clone(),
                    state.peers.clone(),
                    active_reaction,
                    pulse_active,
                    state.details_open,
                    state.details_page,
                    state.is_gamepad_mode,
                ),
                expired_transition,
            )
        };
        let _ = reaction_expired_transition;

        if !viewport.is_usable() {
            return;
        }

        let (summary, peers, active_reaction, pulse_active, details_open, details_page, is_gamepad) =
            snapshot;
        let Some(summary) = summary else {
            return;
        };
        let show_pill = summary.display.visible;
        let cnt_layer = if let Some(compositor) = &self.compositor
            && (show_pill || active_reaction.is_some())
        {
            let font = compositor.font();
            let mut nodes = Vec::new();
            if show_pill {
                let online_count = peers.iter().filter(|p| p.online).count();
                let mut pill_raw = format_pill_text(&summary, is_gamepad);
                if online_count > 0 {
                    pill_raw.push_str(&format!(" · {online_count}在线"));
                }
                let pill_text = sanitize_for_font(&pill_raw, font);
                let pill_icon = if online_count > 0 {
                    ActionIcon::Play
                } else {
                    ActionIcon::Restart
                };
                nodes.push(UiNode::button("pill_toggle", pill_text, pill_icon));
                if details_open {
                    for line in format_detail_lines(&summary, &peers, details_page, is_gamepad) {
                        nodes.push(UiNode::Text {
                            text: sanitize_for_font(&line, font),
                        });
                    }
                    if details_page % 2 == 1 {
                        let mut online_peers: Vec<&PeerInfo> =
                            peers.iter().filter(|peer| peer.online).collect();
                        online_peers.sort_by(|left, right| {
                            let right_total = right.today.key_presses + right.today.mouse_clicks;
                            let left_total = left.today.key_presses + left.today.mouse_clicks;
                            right_total.cmp(&left_total)
                        });
                        for peer in online_peers.into_iter().take(3) {
                            nodes.push(UiNode::button(
                                format!("react:{}", peer.client_id),
                                sanitize_reaction_text(&format!("👍 {}", peer.nickname), font),
                                ActionIcon::Play,
                            ));
                        }
                    }
                    let page_label = if details_page % 2 == 0 {
                        "好友榜"
                    } else {
                        "今日统计"
                    };
                    nodes.push(UiNode::button("page_next", page_label, ActionIcon::Restart));
                    nodes.push(UiNode::button("details_close", "收起", ActionIcon::Pause));
                }
            }
            if let Some(reaction) = active_reaction {
                let raw_label = if reaction.combo >= 2 {
                    if pulse_active {
                        format!(
                            "★ {} ×{}  {}",
                            reaction.emoji, reaction.combo, reaction.from_nickname
                        )
                    } else {
                        format!(
                            "{} ×{}  {}",
                            reaction.emoji, reaction.combo, reaction.from_nickname
                        )
                    }
                } else {
                    format!("{} {}", reaction.emoji, reaction.from_nickname)
                };
                let label = sanitize_reaction_text(&raw_label, font);
                nodes.push(UiNode::Text { text: label });
            }
            let view = PluginView {
                anchor: parse_anchor(&summary.display.position),
                nodes,
            };
            compositor
                .compose(viewport, &[PluginHudFrame::new(CNT_PLUGIN_ID, view)])
                .ok()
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

fn parse_anchor(position: &str) -> Anchor {
    match position {
        "top-left" => Anchor::TopLeft,
        "bottom-left" => Anchor::BottomLeft,
        "bottom-right" => Anchor::BottomRight,
        _ => Anchor::TopRight,
    }
}

/// Replaces emoji that `msyh.ttc` / fallback system fonts lack with crisp CJK/ASCII
/// labels so the pet-window capsule never renders tofu boxes.
fn sanitize_for_font(text: &str, font: &bongocat_plugin_hud::HudFont) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if font.has_glyph(ch) {
            out.push(ch);
            continue;
        }
        let replacement = match ch {
            '⌨' => "键",
            '🖱' => "鼠",
            '🎮' => "柄",
            '🕹' => "杆",
            '⏱' => "时",
            '🥇' => "1.",
            '🥈' => "2.",
            '🥉' => "3.",
            '\u{fe0f}' => "",
            _ => continue,
        };
        out.push_str(replacement);
    }
    out
}

/// Preserves real emoji glyphs rasterized by Windows GDI (`Segoe UI Emoji`),
/// falling back to crisp Chinese labels only if the system font lacks a glyph.
fn sanitize_reaction_text(text: &str, font: &bongocat_plugin_hud::HudFont) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\u{fe0f}' {
            continue;
        }
        if font.has_glyph(ch) {
            out.push(ch);
            continue;
        }
        let replacement = match ch {
            '👍' => "[赞]",
            '❤' => "[心]",
            '😂' => "[笑]",
            '🔥' => "[火]",
            '🎉' => "[庆]",
            '🐱' => "[猫]",
            _ => continue,
        };
        out.push_str(replacement);
    }
    out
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
