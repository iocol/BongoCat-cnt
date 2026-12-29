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
    BuddyConfig, BuddyStatus,
    hud::{format_number, format_offline_duration, format_time},
};
use gpui_kit::component::Sizable;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub(crate) struct CntBuddyPageState {
    pub(crate) status: Option<BuddyStatus>,
    pub(crate) connecting: bool,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
    pub(crate) server_url_input: Option<Entity<InputState>>,
    pub(crate) room_id_input: Option<Entity<InputState>>,
    pub(crate) room_secret_input: Option<Entity<InputState>>,
    pub(crate) nickname_input: Option<Entity<InputState>>,
}

impl CntBuddyPageState {
    pub(crate) fn refresh_from(&mut self, service: &bongocat_cnt::CntService) -> bool {
        let mut changed = false;
        let next_connecting = service.buddy.is_connecting();
        if self.connecting != next_connecting {
            self.connecting = next_connecting;
            changed = true;
        }
        let next_error = service.buddy.last_error();
        if self.error != next_error {
            self.error = next_error;
            changed = true;
        }
        if let Ok(status) = service.buddy.get_status() {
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
                self.status = Some(status);
                changed = true;
            }
        }
        changed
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

    let status_badge = div()
        .rounded_md()
        .border_1()
        .border_color(tokens.border)
        .bg(tokens.overlay)
        .px_3()
        .py_2()
        .flex()
        .items_center()
        .justify_between()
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
                    format!("{} 位好友", peers.len())
                } else {
                    format!("{} peers", peers.len())
                }),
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
        let now_secs = now_unix_secs();
        for (idx, peer) in peers.into_iter().enumerate() {
            let remove_svc = service.clone();
            let remove_id = peer.client_id.clone();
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

            peers_card = peers_card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded_sm()
                    .bg(tokens.overlay)
                    .px_3()
                    .py_2()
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
                    .child(
                        Button::new(SharedString::from(format!("cnt-peer-rm-{}", peer.client_id)))
                            .label(if is_zh { "移除" } else { "Remove" })
                            .small()
                            .danger()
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
                    ),
            );
        }
    }

    let mut root = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(status_badge)
        .child(form_card)
        .child(peers_card);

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
