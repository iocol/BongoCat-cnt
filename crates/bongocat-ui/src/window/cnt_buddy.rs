//! Native GPUI Buddy relay settings page for `bongocat-ui`.
//!
//! Full parity with BongoCat-cnt v2.0.0:
//! - 3-state connection status (disconnected / connecting / connected · client_id)
//! - Live relay/auth error polling from `BuddyState::last_error()`
//! - Password-masked Room Secret input with built-in eye toggle
//! - All 4 config inputs locked while connected or connecting
//! - Numbered peer list with online/offline badge, today stats, offline duration, and Remove

use super::*;
use bongocat_cnt::{
    BuddyConfig, BuddyStatus, EmojiCategory, MAX_EMOJIS, RelationshipSnapshot, emoji_catalog,
    emoji_zh_name,
    hud::{format_number, format_offline_duration, format_time},
};
use gpui_kit::{
    Animation, AnimationExt, ScrollHandle,
    component::{Sizable, scroll::ScrollableElement},
};
use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
struct EmojiDragPayload {
    from_index: usize,
    emoji: String,
}

impl Render for EmojiDragPayload {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(40.0))
            .h(px(40.0))
            .rounded_md()
            .shadow_lg()
            .flex()
            .items_center()
            .justify_center()
            .text_xl()
            .child(self.emoji.clone())
    }
}

const PRESET_EMOJIS_LIMIT: usize = 12;

#[derive(Clone, Debug)]
pub(crate) struct CntBuddySnapshot {
    pub(crate) connecting: bool,
    pub(crate) error: Option<String>,
    pub(crate) relationship: RelationshipSnapshot,
    pub(crate) status: Option<BuddyStatus>,
}

impl CntBuddySnapshot {
    pub(crate) fn fetch(service: &bongocat_cnt::CntService) -> Self {
        Self {
            connecting: service.buddy.is_connecting(),
            error: service.buddy.last_error(),
            relationship: service.buddy.relationship(),
            status: service.buddy.get_status().ok(),
        }
    }
}

#[derive(Default)]
pub(crate) struct CntBuddyPageState {
    pub(crate) status: Option<BuddyStatus>,
    pub(crate) relationship: RelationshipSnapshot,
    pub(crate) connecting: bool,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
    pub(crate) server_url_input: Option<Entity<InputState>>,
    pub(crate) room_id_input: Option<Entity<InputState>>,
    pub(crate) room_secret_input: Option<Entity<InputState>>,
    pub(crate) nickname_input: Option<Entity<InputState>>,
    pub(crate) custom_emoji_input: Option<Entity<InputState>>,
    pub(crate) palette_emoji_input: Option<Entity<InputState>>,
    pub(crate) invite_device_input: Option<Entity<InputState>>,
    pub(crate) emoji_managing: bool,
    pub(crate) emoji_selected: BTreeSet<usize>,
    pub(crate) emoji_drag_over: Option<usize>,
    pub(crate) emoji_library_open: bool,
    pub(crate) emoji_library_category: EmojiCategory,
    pub(crate) emoji_library_scroll: ScrollHandle,
    pub(crate) emoji_hovered_tip: Option<String>,
    pub(crate) rel_advanced_open: bool,
}

impl CntBuddyPageState {
    pub(crate) fn apply_snapshot(&mut self, snapshot: CntBuddySnapshot) -> bool {
        let mut changed = false;
        if self.connecting != snapshot.connecting {
            self.connecting = snapshot.connecting;
            changed = true;
        }
        if self.error != snapshot.error {
            self.error = snapshot.error;
            changed = true;
        }
        if self.relationship != snapshot.relationship {
            self.relationship = snapshot.relationship;
            changed = true;
        }
        if let Some(status) = snapshot.status {
            let status_changed = self.status.as_ref().map(|s| {
                (
                    s.connected,
                    &s.client_id,
                    &s.nickname,
                    s.peers.len(),
                    s.peers
                        .iter()
                        .map(|p| (&p.client_id, p.online, &p.today, p.last_seen_at))
                        .collect::<Vec<_>>(),
                )
            }) != Some((
                status.connected,
                &status.client_id,
                &status.nickname,
                status.peers.len(),
                status
                    .peers
                    .iter()
                    .map(|p| (&p.client_id, p.online, &p.today, p.last_seen_at))
                    .collect::<Vec<_>>(),
            ));
            if status_changed {
                if status.connected
                    && matches!(
                        self.notice.as_deref(),
                        Some("正在连接...") | Some("Connecting...")
                    )
                {
                    self.notice = None;
                }
                self.status = Some(status);
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn refresh_from(&mut self, service: &bongocat_cnt::CntService) -> bool {
        self.apply_snapshot(CntBuddySnapshot::fetch(service))
    }

    fn ensure_inputs(
        &mut self,
        service: &bongocat_cnt::CntService,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) {
        if self.server_url_input.is_some() {
            return;
        }
        let cfg = service.buddy.get_config().unwrap_or_default();
        self.server_url_input = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("wss://your-relay.example/ws")
                .default_value(cfg.server_url)
        }));
        self.room_id_input = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("room-id")
                .default_value(cfg.room_id)
        }));
        let secret_state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("room-secret")
                .default_value(cfg.room_secret)
        });
        secret_state.update(cx, |state, cx| state.set_masked(true, window, cx));
        self.room_secret_input = Some(secret_state);
        self.nickname_input = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Nickname")
                .default_value(cfg.nickname)
        }));
        self.custom_emoji_input = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("自定义表情 (如 🎉)")
                .default_value("🐱")
        }));
        self.palette_emoji_input = Some(cx.new(|cx| {
            InputState::new(window, cx).placeholder("添加表情 (如 🚀)")
        }));
        self.invite_device_input = Some(cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入对方设备 ID")
        }));
    }

    fn read_config(&self, cx: &App) -> BuddyConfig {
        let get = |entity: &Option<Entity<InputState>>| {
            entity
                .as_ref()
                .map(|input| input.read(cx).value().to_string())
                .unwrap_or_default()
        };
        BuddyConfig {
            server_url: get(&self.server_url_input),
            room_id: get(&self.room_id_input),
            room_secret: get(&self.room_secret_input),
            nickname: get(&self.nickname_input),
        }
    }
}

fn zh(language: SettingsLanguage) -> bool {
    matches!(language, SettingsLanguage::ChineseSimplified)
}

fn short_id(id: &str) -> String {
    if id.chars().count() <= 14 {
        id.to_owned()
    } else {
        let prefix: String = id.chars().take(12).collect();
        format!("{prefix}...")
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(super) fn content(
    view: &mut SettingsView,
    window: &mut Window,
    language: SettingsLanguage,
    cx: &mut Context<SettingsView>,
) -> Div {
    let tokens = Tokens::from_theme(cx);
    let is_zh = zh(language);

    let Some(service) = view.cnt_service.clone() else {
        return div().flex().flex_col().gap_3().p_4().child(
            div()
                .text_sm()
                .text_color(tokens.muted)
                .child(if is_zh {
                    "好友联动服务未启用"
                } else {
                    "Buddy relay service is unavailable"
                }),
        );
    };

    view.cnt_buddy.ensure_inputs(&service, window, cx);
    if view.cnt_buddy.status.is_none() {
        view.cnt_buddy.refresh_from(&service);
    }

    let connected = view
        .cnt_buddy
        .status
        .as_ref()
        .is_some_and(|status| status.connected);
    let connecting = view.cnt_buddy.connecting && !connected;
    let locked = connected || connecting;
    let client_id = view
        .cnt_buddy
        .status
        .as_ref()
        .and_then(|status| status.client_id.clone());
    let peers = view
        .cnt_buddy
        .status
        .as_ref()
        .map(|status| status.peers.clone())
        .unwrap_or_default();

    let status_label: SharedString = if connected {
        if let Some(id) = client_id.as_deref() {
            if is_zh {
                format!("● 已连接 · {id}").into()
            } else {
                format!("● Connected · {id}").into()
            }
        } else if is_zh {
            "● 已连接到好友中继".into()
        } else {
            "● Connected to Buddy Relay".into()
        }
    } else if connecting {
        if is_zh {
            "◐ 正在连接...".into()
        } else {
            "◐ Connecting...".into()
        }
    } else if is_zh {
        "○ 未连接".into()
    } else {
        "○ Disconnected".into()
    };

    let own_device_id = service.buddy.device_id().to_owned();
    let copy_device_id = own_device_id.clone();
    let relationship = view.cnt_buddy.relationship.clone();
    let any_online = peers.iter().any(|p| p.online);

    let preview_svc = service.clone();
    let status_badge = div()
        .rounded_md()
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.overlay)
        .px_3()
        .py_2()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(tokens.text)
                        .child(status_label),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens.muted)
                        .child(if is_zh {
                            format!("设备 ID：{}", short_id(&own_device_id))
                        } else {
                            format!("Device ID: {}", short_id(&own_device_id))
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("cnt-buddy-preview-bubble")
                        .label(if is_zh { "预览气泡" } else { "Preview Bubble" })
                        .small()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let sink = preview_svc.sink();
                            sink(bongocat_cnt::CntEvent::BuddyReaction(
                                bongocat_cnt::BuddyReaction {
                                    from_client_id: "preview".to_owned(),
                                    from_nickname: if is_zh {
                                        "预览好友".to_owned()
                                    } else {
                                        "Preview".to_owned()
                                    },
                                    emoji: "🐱".to_owned(),
                                    received_at: now_unix_secs(),
                                    combo: 5,
                                    gap_ms: 200,
                                    rhythm_ms: vec![0, 180, 180, 300, 180],
                                },
                            ));
                            view.cnt_buddy.error = None;
                            view.cnt_buddy.notice = Some(if is_zh {
                                "已在桌宠上播放 1.1.5 喇叭 + 5 连发飘升预览".to_owned()
                            } else {
                                "Playing 1.1.5 horn + 5-beat fountain preview on pet".to_owned()
                            });
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("cnt-buddy-copy-id")
                        .label(if is_zh { "复制设备 ID" } else { "Copy ID" })
                        .small()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            match bongocat_platform::write_clipboard_text(&copy_device_id) {
                                Ok(()) => {
                                    view.cnt_buddy.error = None;
                                    view.cnt_buddy.notice = Some(if is_zh {
                                        "已复制设备 ID".to_owned()
                                    } else {
                                        "Device ID copied".to_owned()
                                    });
                                }
                                Err(error) => {
                                    view.cnt_buddy.error = Some(error.to_string());
                                }
                            }
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens.muted)
                        .child(if is_zh {
                            format!("{} 位好友", peers.len())
                        } else {
                            format!("{} peers", peers.len())
                        }),
                ),
        );

    let field_row = |label: &'static str, input: Option<Entity<InputState>>, secret: bool| {
        let mut row = div().flex().flex_col().gap_1().child(
            div().text_xs().text_color(tokens.muted).child(label),
        );
        if let Some(input) = input {
            let mut widget = Input::new(&input).disabled(locked);
            if secret {
                widget = widget.mask_toggle();
            }
            row = row.child(widget);
        }
        row
    };

    let save_svc = service.clone();
    let connect_svc = service.clone();
    let disconnect_svc = service.clone();

    let form_card = div()
        .rounded_md()
        .border_1()
        .border_color(tokens.border)
        .p_3()
        .flex()
        .flex_col()
        .gap_3()
        .child(field_row(
            if is_zh {
                "服务器地址 (wss://)"
            } else {
                "Server URL (wss://)"
            },
            view.cnt_buddy.server_url_input.clone(),
            false,
        ))
        .child(field_row(
            if is_zh { "房间 ID" } else { "Room ID" },
            view.cnt_buddy.room_id_input.clone(),
            false,
        ))
        .child(field_row(
            if is_zh { "房间密钥" } else { "Room Secret" },
            view.cnt_buddy.room_secret_input.clone(),
            true,
        ))
        .child(field_row(
            if is_zh { "我的昵称" } else { "Nickname" },
            view.cnt_buddy.nickname_input.clone(),
            false,
        ))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("cnt-buddy-save")
                        .label(if is_zh { "保存配置" } else { "Save Config" })
                        .small()
                        .disabled(locked)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let cfg = view.cnt_buddy.read_config(cx);
                            match save_svc.buddy.save_config(cfg) {
                                Ok(()) => {
                                    view.cnt_buddy.error = None;
                                    view.cnt_buddy.notice = Some(if is_zh {
                                        "配置已保存".to_owned()
                                    } else {
                                        "Config saved".to_owned()
                                    });
                                }
                                Err(error) => {
                                    view.cnt_buddy.notice = None;
                                    view.cnt_buddy.error = Some(error);
                                }
                            }
                            cx.notify();
                        })),
                )
                .child(if locked {
                    Button::new("cnt-buddy-disconnect")
                        .label(if is_zh { "断开连接" } else { "Disconnect" })
                        .small()
                        .danger()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let sink = disconnect_svc.sink();
                            match disconnect_svc.buddy.stop(&sink) {
                                Ok(()) => {
                                    view.cnt_buddy.error = None;
                                    view.cnt_buddy.notice = None;
                                    view.cnt_buddy.refresh_from(&disconnect_svc);
                                }
                                Err(error) => view.cnt_buddy.error = Some(error),
                            }
                            cx.notify();
                        }))
                } else {
                    Button::new("cnt-buddy-connect")
                        .label(if is_zh { "连接" } else { "Connect" })
                        .small()
                        .primary()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let cfg = view.cnt_buddy.read_config(cx);
                            let sink = connect_svc.sink();
                            match connect_svc.buddy.start_with_config(sink, cfg) {
                                Ok(()) => {
                                    view.cnt_buddy.error = None;
                                    view.cnt_buddy.notice = Some(if is_zh {
                                        "正在连接...".to_owned()
                                    } else {
                                        "Connecting...".to_owned()
                                    });
                                    view.cnt_buddy.refresh_from(&connect_svc);
                                }
                                Err(error) => {
                                    view.cnt_buddy.notice = None;
                                    view.cnt_buddy.error = Some(error);
                                }
                            }
                            cx.notify();
                        }))
                }),
        );

    let mut peers_card = div()
        .rounded_md()
        .border_1()
        .border_color(tokens.border)
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .text_color(tokens.text)
                .child(if is_zh {
                    format!("好友列表 ({})", peers.len())
                } else {
                    format!("Peers ({})", peers.len())
                }),
        );

    if peers.is_empty() {
        peers_card = peers_card.child(
            div()
                .text_xs()
                .text_color(tokens.muted)
                .child(if connected {
                    if is_zh {
                        "房间内暂无其他好友"
                    } else {
                        "No other peers in room"
                    }
                } else if is_zh {
                    "尚未连接好友中继"
                } else {
                    "Not connected to relay"
                }),
        );
    } else {
        if any_online
            && let Some(custom_input) = view.cnt_buddy.custom_emoji_input.clone()
        {
            peers_card = peers_card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(tokens.muted)
                                    .child(if is_zh { "自定义表情" } else { "Custom emoji" }),
                            )
                            .child(div().w(px(180.0)).child(Input::new(&custom_input))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(tokens.muted)
                            .child(if is_zh {
                                "连续点击表情可按点击节奏连发（如 👍 ×8）"
                            } else {
                                "Click repeatedly for QQ-style rhythm combo (e.g. 👍 ×8)"
                            }),
                    ),
            );
        }

        let now_secs = now_unix_secs();
        for (idx, peer) in peers.iter().enumerate() {
            let remove_svc = service.clone();
            let remove_id = peer.client_id.clone();
            let block_svc = service.clone();
            let block_id = peer.client_id.clone();
            let badge_bg = if peer.online {
                gpui_kit::hsla(142.0 / 360.0, 0.65, 0.36, 0.22)
            } else {
                tokens.overlay
            };
            let badge_fg = if peer.online {
                gpui_kit::hsla(142.0 / 360.0, 0.65, 0.45, 1.0)
            } else {
                tokens.muted
            };
            let mut stats_line = if is_zh {
                format!(
                    "键 {} · 鼠 {} · 时 {}",
                    format_number(peer.today.key_presses),
                    format_number(peer.today.mouse_clicks),
                    format_time(peer.today.active_sec)
                )
            } else {
                format!(
                    "{} keys · {} clicks · {}",
                    format_number(peer.today.key_presses),
                    format_number(peer.today.mouse_clicks),
                    format_time(peer.today.active_sec)
                )
            };
            if !peer.online {
                let dur = format_offline_duration(peer.last_seen_at, now_secs, is_zh);
                stats_line.push_str(&if is_zh {
                    format!(" · 离线 {dur}")
                } else {
                    format!(" · offline {dur}")
                });
            }

            let mut action_row = div().flex().items_center().gap_1();
            if connected {
                action_row = action_row.child(
                    Button::new(SharedString::from(format!("cnt-peer-block-{}", peer.client_id)))
                        .label(if is_zh { "拉黑" } else { "Block" })
                        .small()
                        .danger()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            let sink = block_svc.sink();
                            match block_svc.buddy.block_device(&sink, block_id.clone()) {
                                Ok(()) => {
                                    view.cnt_buddy.error = None;
                                    view.cnt_buddy.notice = Some(if is_zh {
                                        "已发送拉黑请求".to_owned()
                                    } else {
                                        "Block request sent".to_owned()
                                    });
                                    view.cnt_buddy.refresh_from(&block_svc);
                                }
                                Err(error) => view.cnt_buddy.error = Some(error),
                            }
                            cx.notify();
                        })),
                );
            }
            action_row = action_row.child(
                Button::new(SharedString::from(format!("cnt-peer-rm-{}", peer.client_id)))
                    .label(if is_zh { "移除" } else { "Remove" })
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        let sink = remove_svc.sink();
                        if let Err(error) =
                            remove_svc.buddy.remove_peer(&sink, remove_id.clone())
                        {
                            view.cnt_buddy.error = Some(error);
                        } else {
                            view.cnt_buddy.refresh_from(&remove_svc);
                        }
                        cx.notify();
                    })),
            );

            let mut row_card = div()
                .flex()
                .flex_col()
                .rounded_sm()
                .bg(tokens.overlay)
                .px_3()
                .py_2()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_medium()
                                                .text_color(tokens.text)
                                                .child(format!("{}. {}", idx + 1, peer.nickname)),
                                        )
                                        .child(
                                            div()
                                                .rounded_sm()
                                                .px_1p5()
                                                .py_0p5()
                                                .bg(badge_bg)
                                                .text_xs()
                                                .text_color(badge_fg)
                                                .child(if peer.online {
                                                    if is_zh { "在线" } else { "Online" }
                                                } else if is_zh {
                                                    "离线"
                                                } else {
                                                    "Offline"
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(tokens.muted)
                                        .child(stats_line),
                                ),
                        )
                        .child(action_row),
                );

            if peer.online && connected {
                let mut react_row = div().flex().flex_wrap().items_center().gap_1();
                let user_emojis = service.emojis.list();
                for emoji in user_emojis.into_iter().take(PRESET_EMOJIS_LIMIT) {
                    let react_svc = service.clone();
                    let target_id = peer.client_id.clone();
                    let peer_nick = peer.nickname.clone();
                    let emoji_owned = emoji;
                    react_row = react_row.child(
                        Button::new(SharedString::from(format!(
                            "cnt-react-{}-{emoji_owned}",
                            peer.client_id
                        )))
                        .label(emoji_owned.clone())
                        .small()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            match react_svc
                                .buddy
                                .send_reaction(target_id.clone(), emoji_owned.clone())
                            {
                                Ok(combo) => {
                                    view.cnt_buddy.error = None;
                                    view.cnt_buddy.notice = Some(if combo >= 2 {
                                        if is_zh {
                                            format!("已向 {peer_nick} 连发 {emoji_owned} ×{combo}")
                                        } else {
                                            format!("Sent {emoji_owned} ×{combo} to {peer_nick}")
                                        }
                                    } else if is_zh {
                                        format!("已向 {peer_nick} 发送 {emoji_owned}")
                                    } else {
                                        format!("Sent {emoji_owned} to {peer_nick}")
                                    });
                                }
                                Err(error) => {
                                    view.cnt_buddy.notice = None;
                                    view.cnt_buddy.error = Some(error);
                                }
                            }
                            cx.notify();
                        })),
                    );
                }

                let custom_svc = service.clone();
                let custom_target = peer.client_id.clone();
                let custom_nick = peer.nickname.clone();
                react_row = react_row.child(
                    Button::new(SharedString::from(format!(
                        "cnt-react-custom-{}",
                        peer.client_id
                    )))
                    .label(if is_zh { "发自定义" } else { "Send Custom" })
                    .small()
                    .primary()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        let emoji = view
                            .cnt_buddy
                            .custom_emoji_input
                            .as_ref()
                            .map(|input| input.read(cx).value().to_string())
                            .unwrap_or_default();
                        match custom_svc
                            .buddy
                            .send_reaction(custom_target.clone(), emoji.clone())
                        {
                            Ok(combo) => {
                                view.cnt_buddy.error = None;
                                view.cnt_buddy.notice = Some(if combo >= 2 {
                                    if is_zh {
                                        format!("已向 {custom_nick} 连发 {} ×{combo}", emoji.trim())
                                    } else {
                                        format!("Sent {} ×{combo} to {custom_nick}", emoji.trim())
                                    }
                                } else if is_zh {
                                    format!("已向 {custom_nick} 发送 {}", emoji.trim())
                                } else {
                                    format!("Sent {} to {custom_nick}", emoji.trim())
                                });
                            }
                            Err(error) => {
                                view.cnt_buddy.notice = None;
                                view.cnt_buddy.error = Some(error);
                            }
                        }
                        cx.notify();
                    })),
                );
                row_card = row_card.child(react_row);
            }

            peers_card = peers_card.child(row_card);
        }
    }

    let peer_name_for = |device_id: &str| -> String {
        peers
            .iter()
            .find(|p| p.client_id == device_id)
            .map(|p| format!("{} ({})", p.nickname, short_id(device_id)))
            .unwrap_or_else(|| short_id(device_id))
    };

    let invite_svc = service.clone();
    let rel_advanced_open = view.cnt_buddy.rel_advanced_open;
    let advanced_count = relationship.friends.len() + relationship.outgoing_invites.len();
    let mut rel_card = div()
        .rounded_md()
        .border_1()
        .border_color(tokens.border)
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(tokens.text)
                        .child(if is_zh {
                            "好友关系与黑名单"
                        } else {
                            "Relationships & Blocklist"
                        }),
                )
                .child(
                    Button::new("cnt-rel-advanced-toggle")
                        .label(if is_zh {
                            let arrow = if rel_advanced_open { "▾" } else { "▸" };
                            if advanced_count > 0 {
                                format!("高级：跨房好友邀请与授权 ({advanced_count}) {arrow}")
                            } else {
                                format!("高级：跨房好友邀请与授权 {arrow}")
                            }
                        } else {
                            let arrow = if rel_advanced_open { "▾" } else { "▸" };
                            if advanced_count > 0 {
                                format!("Advanced: Cross-Room Invites & Friends ({advanced_count}) {arrow}")
                            } else {
                                format!("Advanced: Cross-Room Invites & Friends {arrow}")
                            }
                        })
                        .small()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.cnt_buddy.rel_advanced_open = !view.cnt_buddy.rel_advanced_open;
                            cx.notify();
                        })),
                ),
        );

    let has_incoming_invites = !relationship.incoming_invites.is_empty();
    if has_incoming_invites {
        rel_card = rel_card.child(
            div()
                .text_xs()
                .font_medium()
                .text_color(tokens.muted)
                .child(if is_zh { "待处理邀请" } else { "Incoming Invites" }),
        );
        for dev_id in relationship.incoming_invites {
            let accept_svc = service.clone();
            let accept_id = dev_id.clone();
            let blk_svc = service.clone();
            let blk_id = dev_id.clone();
            rel_card = rel_card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded_sm()
                    .bg(tokens.overlay)
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(tokens.text)
                            .child(peer_name_for(&dev_id)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new(SharedString::from(format!("cnt-inv-acc-{dev_id}")))
                                    .label(if is_zh { "接受" } else { "Accept" })
                                    .small()
                                    .primary()
                                    .disabled(!connected)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        if let Err(error) =
                                            accept_svc.buddy.accept_friend(accept_id.clone())
                                        {
                                            view.cnt_buddy.error = Some(error);
                                        } else {
                                            view.cnt_buddy.error = None;
                                            view.cnt_buddy.notice = Some(if is_zh {
                                                "已接受好友邀请".to_owned()
                                            } else {
                                                "Friend invite accepted".to_owned()
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("cnt-inv-blk-{dev_id}")))
                                    .label(if is_zh { "拉黑" } else { "Block" })
                                    .small()
                                    .danger()
                                    .disabled(!connected)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        let sink = blk_svc.sink();
                                        if let Err(error) =
                                            blk_svc.buddy.block_device(&sink, blk_id.clone())
                                        {
                                            view.cnt_buddy.error = Some(error);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
    }

    if !relationship.blocked.is_empty() {
        rel_card = rel_card.child(
            div()
                .text_xs()
                .font_medium()
                .text_color(tokens.muted)
                .child(if is_zh { "黑名单" } else { "Blocklist" }),
        );
        for dev_id in relationship.blocked {
            let unblk_svc = service.clone();
            let unblk_id = dev_id.clone();
            rel_card = rel_card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded_sm()
                    .bg(tokens.overlay)
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(tokens.text)
                            .child(short_id(&dev_id)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("cnt-unblk-{dev_id}")))
                            .label(if is_zh { "解除" } else { "Unblock" })
                            .small()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if let Err(error) =
                                    unblk_svc.buddy.unblock_device(unblk_id.clone())
                                {
                                    view.cnt_buddy.error = Some(error);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
    } else if !has_incoming_invites && !rel_advanced_open {
        rel_card = rel_card.child(
            div()
                .text_xs()
                .text_color(tokens.muted)
                .child(if is_zh {
                    "当前无待处理邀请或黑名单设备。点击好友卡片上的「拉黑」即可立即屏蔽。"
                } else {
                    "No pending invites or blocked devices. Use Block on any peer card to mute immediately."
                }),
        );
    }

    if rel_advanced_open {
        if let Some(invite_input) = view.cnt_buddy.invite_device_input.clone() {
            rel_card = rel_card.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&invite_input).disabled(!connected)))
                    .child(
                        Button::new("cnt-rel-invite-send")
                            .label(if is_zh { "发送好友邀请" } else { "Send Invite" })
                            .small()
                            .primary()
                            .disabled(!connected)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                let target = view
                                    .cnt_buddy
                                    .invite_device_input
                                    .as_ref()
                                    .map(|input| input.read(cx).value().to_string())
                                    .unwrap_or_default();
                                match invite_svc.buddy.request_friend(target.clone()) {
                                    Ok(()) => {
                                        view.cnt_buddy.error = None;
                                        view.cnt_buddy.notice = Some(if is_zh {
                                            format!("已发送好友邀请：{}", short_id(target.trim()))
                                        } else {
                                            format!("Invite sent: {}", short_id(target.trim()))
                                        });
                                    }
                                    Err(error) => {
                                        view.cnt_buddy.notice = None;
                                        view.cnt_buddy.error = Some(error);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            );
        }

        if !relationship.outgoing_invites.is_empty() {
            rel_card = rel_card.child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(tokens.muted)
                    .child(if is_zh { "已发出的邀请" } else { "Outgoing Invites" }),
            );
            for dev_id in relationship.outgoing_invites {
                rel_card = rel_card.child(
                    div()
                        .rounded_sm()
                        .bg(tokens.overlay)
                        .px_3()
                        .py_1p5()
                        .text_xs()
                        .text_color(tokens.muted)
                        .child(peer_name_for(&dev_id)),
                );
            }
        }

        if !relationship.friends.is_empty() {
            rel_card = rel_card.child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(tokens.muted)
                    .child(if is_zh { "已授权跨房好友" } else { "Authorized Friends" }),
            );
            for dev_id in relationship.friends {
                let rm_svc = service.clone();
                let rm_id = dev_id.clone();
                let blk_svc = service.clone();
                let blk_id = dev_id.clone();
                rel_card = rel_card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .rounded_sm()
                        .bg(tokens.overlay)
                        .px_3()
                        .py_1p5()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(tokens.text)
                                .child(peer_name_for(&dev_id)),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(
                                    Button::new(SharedString::from(format!("cnt-fr-rm-{dev_id}")))
                                        .label(if is_zh { "解除好友" } else { "Unfriend" })
                                        .small()
                                        .disabled(!connected)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            if let Err(error) =
                                                rm_svc.buddy.remove_friend(rm_id.clone())
                                            {
                                                view.cnt_buddy.error = Some(error);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("cnt-fr-blk-{dev_id}")))
                                        .label(if is_zh { "拉黑" } else { "Block" })
                                        .small()
                                        .danger()
                                        .disabled(!connected)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            let sink = blk_svc.sink();
                                            if let Err(error) =
                                                blk_svc.buddy.block_device(&sink, blk_id.clone())
                                            {
                                                view.cnt_buddy.error = Some(error);
                                            }
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
        }
    }

    let palette_items = service.emojis.list();
    let palette_set: BTreeSet<String> = palette_items.iter().cloned().collect();
    let total_palette = palette_items.len();
    let managing = view.cnt_buddy.emoji_managing;
    let selected_emojis = view.cnt_buddy.emoji_selected.clone();
    let selected_count = selected_emojis.len();
    let drag_over_idx = view.cnt_buddy.emoji_drag_over;
    let library_open = view.cnt_buddy.emoji_library_open;
    let library_cat = view.cnt_buddy.emoji_library_category;
    let hovered_tip = view.cnt_buddy.emoji_hovered_tip.clone();
    let all_selected = total_palette > 0 && selected_count == total_palette;

    let add_emoji_svc = service.clone();
    let reset_emoji_svc = service.clone();
    let remove_many_svc = service.clone();

    let mut header_actions = div().flex().items_center().gap_1p5();
    if !managing {
        header_actions = header_actions.child(
            Button::new("cnt-em-reset")
                .label(if is_zh { "恢复默认" } else { "Reset" })
                .small()
                .on_click(cx.listener(move |view, _, _, cx| {
                    match reset_emoji_svc.emojis.reset_default() {
                        Ok(_) => {
                            view.cnt_buddy.emoji_selected.clear();
                            view.cnt_buddy.error = None;
                            view.cnt_buddy.notice = Some(if is_zh {
                                "已恢复默认表情列表".to_owned()
                            } else {
                                "Emoji palette reset".to_owned()
                            });
                        }
                        Err(e) => view.cnt_buddy.error = Some(e),
                    }
                    cx.notify();
                })),
        );
    } else {
        if total_palette > 0 {
            header_actions = header_actions.child(
                Button::new("cnt-em-select-all")
                    .label(if all_selected {
                        if is_zh { "取消全选" } else { "None" }
                    } else if is_zh {
                        "全选"
                    } else {
                        "All"
                    })
                    .small()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if all_selected {
                            view.cnt_buddy.emoji_selected.clear();
                        } else {
                            view.cnt_buddy.emoji_selected = (0..total_palette).collect();
                        }
                        cx.notify();
                    })),
            );
        }
        let rm_indices: Vec<usize> = selected_emojis.iter().copied().collect();
        header_actions = header_actions.child(
            Button::new("cnt-em-remove-batch")
                .label(if is_zh {
                    format!("删除 ({selected_count})")
                } else {
                    format!("Delete ({selected_count})")
                })
                .small()
                .danger()
                .disabled(selected_count == 0)
                .on_click(cx.listener(move |view, _, _, cx| {
                    match remove_many_svc.emojis.remove_many(&rm_indices) {
                        Ok(_) => {
                            view.cnt_buddy.emoji_selected.clear();
                            view.cnt_buddy.error = None;
                            view.cnt_buddy.notice = Some(if is_zh {
                                "已删除选中表情".to_owned()
                            } else {
                                "Removed selected emojis".to_owned()
                            });
                        }
                        Err(e) => view.cnt_buddy.error = Some(e),
                    }
                    cx.notify();
                })),
        );
    }
    header_actions = header_actions.child({
        let btn = Button::new("cnt-em-manage")
            .label(if managing {
                if is_zh { "完成" } else { "Done" }
            } else if is_zh {
                "管理"
            } else {
                "Manage"
            })
            .small();
        let btn = if managing { btn.primary() } else { btn };
        btn.on_click(cx.listener(move |view, _, _, cx| {
            view.cnt_buddy.emoji_managing = !view.cnt_buddy.emoji_managing;
            view.cnt_buddy.emoji_selected.clear();
            view.cnt_buddy.emoji_drag_over = None;
            cx.notify();
        }))
    });

    let mut emoji_grid = div().flex().flex_wrap().gap_2();
    for (idx, em) in palette_items.into_iter().enumerate() {
        let is_sel = managing && selected_emojis.contains(&idx);
        let is_drop_target = managing && drag_over_idx == Some(idx);
        let tip_label = emoji_zh_name(&em)
            .map(|n| format!("{em} {n}"))
            .unwrap_or_else(|| em.clone());
        let drop_svc = service.clone();
        let drag_emoji = em.clone();
        let border_col = if is_sel || is_drop_target {
            tokens.accent
        } else {
            tokens.border
        };
        let bg_col = if is_sel {
            tokens.accent.opacity(0.16)
        } else {
            tokens.overlay
        };
        let mut tile = div()
            .id(SharedString::from(format!("cnt-em-tile-{idx}")))
            .relative()
            .w(px(46.0))
            .h(px(46.0))
            .rounded_md()
            .border_1()
            .border_color(border_col)
            .bg(bg_col)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .when(is_sel || is_drop_target, |el| el.border_2())
            .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                if *hovered {
                    if view.cnt_buddy.emoji_hovered_tip.as_deref() != Some(tip_label.as_str()) {
                        view.cnt_buddy.emoji_hovered_tip = Some(tip_label.clone());
                        cx.notify();
                    }
                } else if view.cnt_buddy.emoji_hovered_tip.as_deref() == Some(tip_label.as_str()) {
                    view.cnt_buddy.emoji_hovered_tip = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.cnt_buddy.emoji_managing {
                    if !view.cnt_buddy.emoji_selected.remove(&idx) {
                        view.cnt_buddy.emoji_selected.insert(idx);
                    }
                    cx.notify();
                }
            }))
            .child(div().text_xl().child(em.clone()));

        if managing {
            let check_bg = if is_sel {
                tokens.accent
            } else {
                tokens.overlay
            };
            tile = tile
                .child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .left(px(2.0))
                        .w(px(14.0))
                        .h(px(14.0))
                        .rounded_sm()
                        .border_1()
                        .border_color(if is_sel { tokens.accent } else { tokens.border })
                        .bg(check_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(gpui_kit::hsla(0.0, 0.0, 1.0, 1.0))
                        .child(if is_sel { "✓" } else { "" }),
                )
                .on_drag(
                    EmojiDragPayload {
                        from_index: idx,
                        emoji: drag_emoji,
                    },
                    |payload, _, _, cx| cx.new(|_| payload.clone()),
                )
                .drag_over::<EmojiDragPayload>(move |el, _, _, _| {
                    el.border_2().border_color(tokens.accent)
                })
                .on_drop(cx.listener(move |view, payload: &EmojiDragPayload, _, cx| {
                    view.cnt_buddy.emoji_drag_over = None;
                    if let Err(e) = drop_svc.emojis.move_to(payload.from_index, idx) {
                        view.cnt_buddy.error = Some(e);
                    } else {
                        view.cnt_buddy.emoji_selected.clear();
                    }
                    cx.notify();
                }));

            // Staggered organic micro-wobble animation matching v1.1.5 edit mode!
            let phase = (idx as f32) * 0.73;
            let animated = tile.with_animation(
                SharedString::from(format!("cnt-em-wobble-{idx}")),
                Animation::new(Duration::from_millis(420)).repeat(),
                move |el, delta| {
                    let angle = delta * std::f32::consts::TAU + phase;
                    el.ml(px(angle.sin() * 1.4)).mt(px(angle.cos() * 0.8))
                },
            );
            emoji_grid = emoji_grid.child(div().w(px(46.0)).h(px(46.0)).child(animated));
        } else {
            emoji_grid = emoji_grid.child(tile);
        }
    }

    if total_palette < MAX_EMOJIS {
        emoji_grid = emoji_grid.child(
            div()
                .id("cnt-em-open-lib")
                .w(px(46.0))
                .h(px(46.0))
                .rounded_md()
                .border_1()
                .border_dashed()
                .border_color(if library_open {
                    tokens.accent
                } else {
                    tokens.border
                })
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_lg()
                .text_color(if library_open {
                    tokens.accent
                } else {
                    tokens.muted
                })
                .on_click(cx.listener(|view, _, _, cx| {
                    view.cnt_buddy.emoji_library_open = !view.cnt_buddy.emoji_library_open;
                    cx.notify();
                }))
                .child(if library_open { "×" } else { "+" }),
        );
    }

    let mut emoji_card = div()
        .rounded_md()
        .border_1()
        .border_color(tokens.border)
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(tokens.text)
                                .child(if is_zh {
                                    format!("🎨 表情管理 ({total_palette}/{MAX_EMOJIS})")
                                } else {
                                    format!("Emoji Manager ({total_palette}/{MAX_EMOJIS})")
                                }),
                        )
                        .when_some(hovered_tip, |el, tip| {
                            el.child(
                                div()
                                    .rounded_sm()
                                    .bg(tokens.overlay)
                                    .px_2()
                                    .py(px(2.0))
                                    .text_xs()
                                    .text_color(tokens.muted)
                                    .child(tip),
                            )
                        }),
                )
                .child(header_actions),
        )
        .child(emoji_grid);

    if managing {
        emoji_card = emoji_card.child(
            div()
                .text_xs()
                .text_color(tokens.muted)
                .child(if is_zh {
                    "提示：拖动表情可调整顺序，点击勾选后可批量删除"
                } else {
                    "Tip: Drag tiles to reorder, click to select for batch delete"
                }),
        );
    }

    if library_open {
        let cat = emoji_catalog();
        let cat_entries = cat.by_category(library_cat);
        let lib_scroll = view.cnt_buddy.emoji_library_scroll.clone();
        let mut cat_tabs = div().flex().flex_wrap().gap_1p5();
        for c in EmojiCategory::ALL {
            let active = c == library_cat;
            cat_tabs = cat_tabs.child(
                div()
                    .id(SharedString::from(format!("cnt-lib-cat-{}", c.label_en())))
                    .rounded_full()
                    .border_1()
                    .border_color(if active { tokens.accent } else { tokens.border })
                    .bg(if active {
                        tokens.accent.opacity(0.16)
                    } else {
                        tokens.overlay
                    })
                    .px_2p5()
                    .py(px(3.0))
                    .text_xs()
                    .text_color(if active { tokens.accent } else { tokens.muted })
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.cnt_buddy.emoji_library_category = c;
                        view.cnt_buddy
                            .emoji_library_scroll
                            .set_offset(point(px(0.0), px(0.0)));
                        cx.notify();
                    }))
                    .child(if is_zh { c.label_zh() } else { c.label_en() }),
            );
        }

        let mut lib_grid = div().flex().flex_wrap().gap_1p5();
        for (li, entry_emoji) in cat_entries.iter().enumerate() {
            let added = palette_set.contains(entry_emoji.as_str());
            let em_owned = entry_emoji.clone();
            let tip_label = emoji_zh_name(entry_emoji)
                .map(|n| format!("{entry_emoji} {n}"))
                .unwrap_or_else(|| entry_emoji.clone());
            let click_svc = service.clone();
            let tile = div()
                .id(SharedString::from(format!("cnt-lib-em-{}-{li}", library_cat.label_en())))
                .w(px(38.0))
                .h(px(38.0))
                .rounded_md()
                .bg(tokens.overlay)
                .flex()
                .items_center()
                .justify_center()
                .text_lg()
                .when(added, |el| el.opacity(0.32))
                .when(!added, |el| el.cursor_pointer())
                .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                    if *hovered {
                        if view.cnt_buddy.emoji_hovered_tip.as_deref() != Some(tip_label.as_str()) {
                            view.cnt_buddy.emoji_hovered_tip = Some(tip_label.clone());
                            cx.notify();
                        }
                    } else if view.cnt_buddy.emoji_hovered_tip.as_deref() == Some(tip_label.as_str())
                    {
                        view.cnt_buddy.emoji_hovered_tip = None;
                        cx.notify();
                    }
                }))
                .when(!added, |el| {
                    el.on_click(cx.listener(move |view, _, _, cx| {
                        match click_svc.emojis.add(&em_owned) {
                            Ok(_) => {
                                view.cnt_buddy.error = None;
                                view.cnt_buddy.notice = Some(if is_zh {
                                    format!("已添加表情：{em_owned}")
                                } else {
                                    format!("Added emoji: {em_owned}")
                                });
                            }
                            Err(e) => view.cnt_buddy.error = Some(e),
                        }
                        cx.notify();
                    }))
                })
                .child(entry_emoji.clone());
            lib_grid = lib_grid.child(tile);
        }

        let mut lib_panel = div()
            .rounded_md()
            .border_1()
            .border_color(tokens.border)
            .p_2p5()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(tokens.text)
                            .child(if is_zh {
                                format!(
                                    "表情库 · 共 {} 个（当前分类 {} 个）",
                                    cat.total_count(),
                                    cat_entries.len()
                                )
                            } else {
                                format!(
                                    "Emoji Library · {} total ({} in category)",
                                    cat.total_count(),
                                    cat_entries.len()
                                )
                            }),
                    )
                    .child(
                        Button::new("cnt-lib-close")
                            .label(if is_zh { "收起" } else { "Close" })
                            .small()
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.cnt_buddy.emoji_library_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(cat_tabs)
            .child(
                div()
                    .id("cnt-lib-scroll-guard")
                    .relative()
                    .w_full()
                    .h(px(280.0))
                    .on_scroll_wheel(|_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .id("cnt-lib-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&lib_scroll)
                            .pr(px(12.0))
                            .child(lib_grid),
                    )
                    .vertical_scrollbar(&lib_scroll),
            );

        if let Some(palette_input) = view.cnt_buddy.palette_emoji_input.clone() {
            lib_panel = lib_panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(180.0)).child(Input::new(&palette_input)))
                    .child(
                        Button::new("cnt-em-add")
                            .label(if is_zh { "手动添加" } else { "Add Custom" })
                            .small()
                            .primary()
                            .on_click(cx.listener(move |view, _, _, cx| {
                                let val = view
                                    .cnt_buddy
                                    .palette_emoji_input
                                    .as_ref()
                                    .map(|i| i.read(cx).value().to_string())
                                    .unwrap_or_default();
                                match add_emoji_svc.emojis.add(&val) {
                                    Ok(_) => {
                                        view.cnt_buddy.error = None;
                                        view.cnt_buddy.notice = Some(if is_zh {
                                            format!("已添加表情：{}", val.trim())
                                        } else {
                                            format!("Added emoji: {}", val.trim())
                                        });
                                    }
                                    Err(e) => view.cnt_buddy.error = Some(e),
                                }
                                cx.notify();
                            })),
                    ),
            );
        }

        emoji_card = emoji_card.child(lib_panel);
    }

    let mut root = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(status_badge)
        .child(form_card)
        .child(peers_card)
        .child(rel_card)
        .child(emoji_card);

    if let Some(notice) = &view.cnt_buddy.notice {
        root = root.child(
            div()
                .text_xs()
                .text_color(tokens.muted)
                .child(notice.clone()),
        );
    }
    if let Some(error) = &view.cnt_buddy.error {
        root = root.child(
            div()
                .rounded_md()
                .border_1()
                .border_color(tokens.danger)
                .px_3()
                .py_2()
                .text_xs()
                .text_color(tokens.danger)
                .child(error.clone()),
        );
    }

    root
}
