//! Native GPUI statistics & 42-cell monthly heatmap calendar page for `bongocat-ui`.
//!
//! Full parity with BongoCat-cnt v2.0.0:
//! - Today's 5 stat cards (keys, clicks, active, gamepad presses, stick time)
//! - Floating pill visibility switch & 4-corner position picker
//! - Safe 2-click "Reset All" confirmation (never wipes history on a misclick)
//! - Export JSON snapshot & Open Data Directory buttons
//! - 42-cell (6x7) monthly calendar with inline keyboard/mouse & gamepad stats

use super::*;
use bongocat_cnt::{
    CalendarMonthView, DEFAULT_PILL_SCALE_PERCENT, MAX_PILL_SCALE_PERCENT, MIN_PILL_SCALE_PERCENT,
    StatsDisplay, StatsSummary,
    hud::{format_number, format_time},
};
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{InputEvent, NumberInput};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::{Subscription, relative};

const PILL_SCALE_DETENTS: &[f32] = &[50.0, 75.0, 100.0, 125.0, 150.0, 180.0];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CntStatsSnapshot {
    pub(crate) summary: Option<StatsSummary>,
    pub(crate) calendar: Option<CalendarMonthView>,
    pub(crate) latest_backup: Option<PathBuf>,
}

impl CntStatsSnapshot {
    pub(crate) fn fetch(service: &bongocat_cnt::CntService, year: i32, month: u32) -> Self {
        let summary = service.stats.summary().ok();
        let calendar = service.calendar_month(year, month).ok();
        let latest_backup = service
            .stats
            .latest_importable_backup(&service.paths.data_dir);
        Self {
            summary,
            calendar,
            latest_backup,
        }
    }
}

pub(crate) struct CntStatsPageState {
    pub(crate) summary: Option<StatsSummary>,
    pub(crate) calendar: Option<CalendarMonthView>,
    pub(crate) latest_backup: Option<PathBuf>,
    pub(crate) calendar_year: i32,
    pub(crate) calendar_month: u32,
    pub(crate) selected_date: Option<String>,
    pub(crate) hovered_date: Option<String>,
    pub(crate) confirm_reset: bool,
    pub(crate) confirm_restore: bool,
    pub(crate) busy: bool,
    pub(crate) notice: Option<String>,
    pub(crate) last_error: Option<String>,
    pub(crate) initialized_date: bool,
    pub(crate) pill_scale_slider: Option<Entity<SliderState>>,
    pub(crate) pill_scale_input: Option<Entity<InputState>>,
    pub(crate) pill_scale_syncing: bool,
    pub(crate) pill_scale_last_synced: Option<u16>,
    _pill_scale_slider_sub: Option<Subscription>,
    _pill_scale_input_sub: Option<Subscription>,
}

impl Default for CntStatsPageState {
    fn default() -> Self {
        Self {
            summary: None,
            calendar: None,
            latest_backup: None,
            calendar_year: 2026,
            calendar_month: 1,
            selected_date: None,
            hovered_date: None,
            confirm_reset: false,
            confirm_restore: false,
            busy: false,
            notice: None,
            last_error: None,
            initialized_date: false,
            pill_scale_slider: None,
            pill_scale_input: None,
            pill_scale_syncing: false,
            pill_scale_last_synced: None,
            _pill_scale_slider_sub: None,
            _pill_scale_input_sub: None,
        }
    }
}

fn update_display_field(
    view: &mut SettingsView,
    svc: &bongocat_cnt::CntService,
    mutate: impl FnOnce(&mut StatsDisplay),
) {
    let mut next = view
        .cnt_stats
        .summary
        .as_ref()
        .map(|s| s.display.clone())
        .unwrap_or_default();
    mutate(&mut next);
    if let Err(error) = svc.stats.set_display(next) {
        view.cnt_stats.last_error = Some(error);
    } else {
        view.cnt_stats.last_error = None;
        view.cnt_stats.refresh_from(svc);
    }
}

impl CntStatsPageState {
    pub(crate) fn prev_month(&mut self) {
        if self.calendar_month <= 1 {
            self.calendar_month = 12;
            self.calendar_year -= 1;
        } else {
            self.calendar_month -= 1;
        }
    }

    pub(crate) fn next_month(&mut self) {
        if self.calendar_month >= 12 {
            self.calendar_month = 1;
            self.calendar_year += 1;
        } else {
            self.calendar_month += 1;
        }
    }

    pub(crate) fn jump_today(&mut self) {
        if let Some(summary) = &self.summary
            && let Some((y, m)) = parse_year_month(&summary.today_date)
        {
            self.calendar_year = y;
            self.calendar_month = m;
            self.selected_date = Some(summary.today_date.clone());
        }
    }

    pub(crate) fn apply_snapshot(&mut self, snapshot: CntStatsSnapshot) -> bool {
        let mut changed = false;
        if let Some(summary) = snapshot.summary {
            if !self.initialized_date
                && let Some((y, m)) = parse_year_month(&summary.today_date)
            {
                self.calendar_year = y;
                self.calendar_month = m;
                self.selected_date = Some(summary.today_date.clone());
                self.initialized_date = true;
                changed = true;
            }
            if self.summary.as_ref() != Some(&summary) {
                self.summary = Some(summary);
                changed = true;
            }
        }
        if let Some(calendar) = snapshot.calendar
            && self.calendar.as_ref() != Some(&calendar)
        {
            self.calendar = Some(calendar);
            changed = true;
        }
        if self.latest_backup != snapshot.latest_backup {
            self.latest_backup = snapshot.latest_backup;
            changed = true;
        }
        changed
    }

    pub(crate) fn refresh_from(&mut self, service: &bongocat_cnt::CntService) -> bool {
        let mut snapshot =
            CntStatsSnapshot::fetch(service, self.calendar_year, self.calendar_month);
        if !self.initialized_date
            && let Some(summary) = &snapshot.summary
            && let Some((y, m)) = parse_year_month(&summary.today_date)
        {
            self.calendar_year = y;
            self.calendar_month = m;
            self.selected_date = Some(summary.today_date.clone());
            self.initialized_date = true;
            snapshot.calendar = service.calendar_month(y, m).ok();
        }
        self.apply_snapshot(snapshot)
    }
}

fn parse_year_month(date: &str) -> Option<(i32, u32)> {
    let mut parts = date.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    Some((year, month))
}

fn zh(language: SettingsLanguage) -> bool {
    matches!(language, SettingsLanguage::ChineseSimplified)
}

fn intensity_color(intensity: u8, tokens: &Tokens, is_dark: bool) -> Hsla {
    match intensity {
        0 => tokens.overlay,
        1 => gpui_kit::hsla(142.0 / 360.0, 0.45, if is_dark { 0.22 } else { 0.86 }, 1.0),
        2 => gpui_kit::hsla(142.0 / 360.0, 0.55, if is_dark { 0.30 } else { 0.72 }, 1.0),
        3 => gpui_kit::hsla(142.0 / 360.0, 0.65, if is_dark { 0.38 } else { 0.54 }, 1.0),
        _ => gpui_kit::hsla(142.0 / 360.0, 0.72, if is_dark { 0.46 } else { 0.38 }, 1.0),
    }
}

pub(super) fn content(
    view: &mut SettingsView,
    language: SettingsLanguage,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> Div {
    let tokens = Tokens::from_theme(cx);
    let is_dark = cx.theme().mode.is_dark();
    let is_zh = zh(language);

    let Some(service) = view.cnt_service.clone() else {
        return div().flex().flex_col().gap_3().p_4().child(
            div()
                .text_sm()
                .text_color(tokens.muted)
                .child(if is_zh {
                    "统计服务未启用"
                } else {
                    "Stats service is unavailable"
                }),
        );
    };

    if view.cnt_stats.summary.is_none() {
        view.cnt_stats.refresh_from(&service);
    }

    let summary = view.cnt_stats.summary.clone();
    let display = summary
        .as_ref()
        .map(|s| s.display.clone())
        .unwrap_or_default();
    let clamped_pct = display
        .scale_percent
        .clamp(MIN_PILL_SCALE_PERCENT, MAX_PILL_SCALE_PERCENT);

    // Lazily initialize pill scale slider and paired number input.
    if view.cnt_stats.pill_scale_slider.is_none() || view.cnt_stats.pill_scale_input.is_none() {
        let initial_pct = clamped_pct;
        let slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(MIN_PILL_SCALE_PERCENT))
                .max(f32::from(MAX_PILL_SCALE_PERCENT))
                .step(1.0)
                .default_value(f32::from(initial_pct))
        });
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial_pct.to_string())
                .step(1.0)
                .min(f64::from(MIN_PILL_SCALE_PERCENT))
                .max(f64::from(MAX_PILL_SCALE_PERCENT))
        });

        let svc_slider = service.clone();
        let input_for_slider = input.clone();
        let slider_sub = cx.subscribe_in(
            &slider,
            window,
            move |view, slider_entity, event: &SliderEvent, window, cx| {
                if view.cnt_stats.pill_scale_syncing {
                    return;
                }
                let SliderEvent::Change(val) = event else {
                    return;
                };
                let raw = val.start();
                let snapped = super::render::snap_slider_detent(raw, PILL_SCALE_DETENTS, 4.0);
                let pct = (snapped.round() as i32)
                    .clamp(i32::from(MIN_PILL_SCALE_PERCENT), i32::from(MAX_PILL_SCALE_PERCENT))
                    as u16;
                view.cnt_stats.pill_scale_syncing = true;
                if (snapped - raw).abs() > 0.01 {
                    slider_entity.update(cx, |state, cx| {
                        state.set_value(f32::from(pct), window, cx);
                    });
                }
                input_for_slider.update(cx, |state, cx| {
                    state.set_value(SharedString::from(pct.to_string()), window, cx);
                });
                view.cnt_stats.pill_scale_last_synced = Some(pct);
                view.cnt_stats.pill_scale_syncing = false;
                update_display_field(view, &svc_slider, |d| d.scale_percent = pct);
                cx.notify();
            },
        );

        let svc_input = service.clone();
        let slider_for_input = slider.clone();
        let input_sub = cx.subscribe_in(
            &input,
            window,
            move |view, input_entity, event: &InputEvent, window, cx| {
                if view.cnt_stats.pill_scale_syncing {
                    return;
                }
                if !matches!(event, InputEvent::Change | InputEvent::PressEnter { .. } | InputEvent::Blur)
                {
                    return;
                }
                let raw_text = input_entity.read(cx).value();
                let cleaned = raw_text.trim().trim_end_matches('%').trim();
                let Ok(parsed) = cleaned.parse::<f64>() else {
                    return;
                };
                let pct = (parsed.round() as i32)
                    .clamp(i32::from(MIN_PILL_SCALE_PERCENT), i32::from(MAX_PILL_SCALE_PERCENT))
                    as u16;
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                    && raw_text.as_ref() != pct.to_string()
                {
                    view.cnt_stats.pill_scale_syncing = true;
                    input_entity.update(cx, |state, cx| {
                        state.set_value(SharedString::from(pct.to_string()), window, cx);
                    });
                    view.cnt_stats.pill_scale_syncing = false;
                }
                if view.cnt_stats.pill_scale_last_synced == Some(pct) {
                    return;
                }
                view.cnt_stats.pill_scale_syncing = true;
                slider_for_input.update(cx, |state, cx| {
                    state.set_value(f32::from(pct), window, cx);
                });
                view.cnt_stats.pill_scale_last_synced = Some(pct);
                view.cnt_stats.pill_scale_syncing = false;
                update_display_field(view, &svc_input, |d| d.scale_percent = pct);
                cx.notify();
            },
        );

        view.cnt_stats.pill_scale_slider = Some(slider);
        view.cnt_stats.pill_scale_input = Some(input);
        view.cnt_stats.pill_scale_last_synced = Some(initial_pct);
        view.cnt_stats._pill_scale_slider_sub = Some(slider_sub);
        view.cnt_stats._pill_scale_input_sub = Some(input_sub);
    }

    let pill_scale_slider = view.cnt_stats.pill_scale_slider.clone().unwrap();
    let pill_scale_input = view.cnt_stats.pill_scale_input.clone().unwrap();
    if !view.cnt_stats.pill_scale_syncing && view.cnt_stats.pill_scale_last_synced != Some(clamped_pct)
    {
        view.cnt_stats.pill_scale_syncing = true;
        pill_scale_slider.update(cx, |state, cx| {
            state.set_value(f32::from(clamped_pct), window, cx);
        });
        pill_scale_input.update(cx, |state, cx| {
            state.set_value(SharedString::from(clamped_pct.to_string()), window, cx);
        });
        view.cnt_stats.pill_scale_last_synced = Some(clamped_pct);
        view.cnt_stats.pill_scale_syncing = false;
    }

    let card = |label: SharedString, value: SharedString| {
        div()
            .flex_1()
            .min_w(px(108.0))
            .rounded_md()
            .border_1()
            .border_color(tokens.border)
            .bg(tokens.overlay)
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(tokens.muted).child(label))
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .text_color(tokens.text)
                    .child(value),
            )
    };

    let stats_row = if let Some(s) = &summary {
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(card(
                if is_zh { "今日按键" } else { "Keys Today" }.into(),
                format_number(s.today_key_presses).into(),
            ))
            .child(card(
                if is_zh { "鼠标点击" } else { "Mouse Clicks" }.into(),
                format_number(s.today_mouse_clicks).into(),
            ))
            .child(card(
                if is_zh { "活跃时长" } else { "Active Time" }.into(),
                format_time(s.today_active_seconds).into(),
            ))
            .child(card(
                if is_zh { "手柄按键" } else { "Gamepad" }.into(),
                format_number(s.today_gamepad_presses).into(),
            ))
            .child(card(
                if is_zh { "摇杆时长" } else { "Stick Time" }.into(),
                format_time(s.today_gamepad_stick_seconds).into(),
            ))
    } else {
        div()
    };

    let positions = [
        ("top-left", if is_zh { "左上" } else { "Top Left" }),
        ("top-right", if is_zh { "右上" } else { "Top Right" }),
        ("bottom-left", if is_zh { "左下" } else { "Bottom Left" }),
        ("bottom-right", if is_zh { "右下" } else { "Bottom Right" }),
    ];

    let mut pos_buttons = div().flex().gap_1();
    for (pos_key, pos_label) in positions {
        let active = display.position == pos_key;
        let svc = service.clone();
        let pos_owned = pos_key.to_owned();
        pos_buttons = pos_buttons.child(
            Button::new(SharedString::from(format!("cnt-pill-pos-{pos_key}")))
                .label(pos_label)
                .small()
                .with_variant(if active {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Secondary
                })
                .on_click(cx.listener(move |view, _, _, cx| {
                    let pos = pos_owned.clone();
                    update_display_field(view, &svc, |d| d.position = pos);
                    cx.notify();
                })),
        );
    }

    let toggle_svc = service.clone();
    let follow_svc = service.clone();
    let reset_scale_svc = service.clone();
    let toggle_visible = display.visible;
    let follow_pet_scale = display.follow_pet_scale;
    let export_svc = service.clone();
    let restore_svc = service.clone();
    let open_dir_path = service.paths.data_dir.clone();
    let reset_svc = service.clone();
    let confirm_reset = view.cnt_stats.confirm_reset;
    let confirm_restore = view.cnt_stats.confirm_restore;
    let busy = view.cnt_stats.busy;
    let latest_backup = view.cnt_stats.latest_backup.clone();

    let action_buttons = if confirm_reset {
        div()
            .flex()
            .gap_1()
            .child(
                Button::new("cnt-reset-confirm")
                    .label(if is_zh { "确认清空全部？" } else { "Confirm Clear?" })
                    .small()
                    .danger()
                    .disabled(busy)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.cnt_stats.busy {
                            return;
                        }
                        view.cnt_stats.confirm_reset = false;
                        view.cnt_stats.busy = true;
                        let svc = reset_svc.clone();
                        let year = view.cnt_stats.calendar_year;
                        let month = view.cnt_stats.calendar_month;
                        cx.notify();
                        cx.spawn(async move |this, cx| {
                            let result = cx
                                .background_executor()
                                .spawn(async move {
                                    svc.stats.reset()?;
                                    Ok::<_, String>(CntStatsSnapshot::fetch(&svc, year, month))
                                })
                                .await;
                            let _ = this.update(cx, |view, cx| {
                                view.cnt_stats.busy = false;
                                match result {
                                    Ok(snapshot) => {
                                        view.cnt_stats.last_error = None;
                                        view.cnt_stats.notice = Some(if is_zh {
                                            "已重置全部统计记录".to_owned()
                                        } else {
                                            "All statistics cleared".to_owned()
                                        });
                                        view.cnt_stats.apply_snapshot(snapshot);
                                    }
                                    Err(error) => {
                                        view.cnt_stats.last_error = Some(error);
                                        view.cnt_stats.notice = None;
                                    }
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    })),
            )
            .child(
                Button::new("cnt-reset-cancel")
                    .label(if is_zh { "取消" } else { "Cancel" })
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.cnt_stats.confirm_reset = false;
                        cx.notify();
                    })),
            )
    } else if confirm_restore {
        let backup_label = latest_backup
            .as_ref()
            .and_then(|p| p.file_name().and_then(|n| n.to_str()))
            .unwrap_or("stats.json")
            .to_owned();
        let confirm_path = latest_backup.clone();
        let confirm_filename = backup_label.clone();
        div()
            .flex()
            .gap_1()
            .child(
                Button::new("cnt-restore-confirm")
                    .label(if is_zh {
                        format!("确认恢复 {backup_label}？")
                    } else {
                        format!("Restore {backup_label}?")
                    })
                    .small()
                    .primary()
                    .disabled(busy)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.cnt_stats.busy {
                            return;
                        }
                        view.cnt_stats.confirm_restore = false;
                        let Some(path) = confirm_path.clone() else {
                            view.cnt_stats.last_error = Some(if is_zh {
                                "未找到可恢复的备份文件".to_owned()
                            } else {
                                "No backup file found".to_owned()
                            });
                            cx.notify();
                            return;
                        };
                        view.cnt_stats.busy = true;
                        let svc = restore_svc.clone();
                        let filename = confirm_filename.clone();
                        let year = view.cnt_stats.calendar_year;
                        let month = view.cnt_stats.calendar_month;
                        cx.notify();
                        cx.spawn(async move |this, cx| {
                            let result = cx
                                .background_executor()
                                .spawn(async move {
                                    let raw =
                                        std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
                                    svc.stats.import_json(&raw)?;
                                    Ok::<_, String>(CntStatsSnapshot::fetch(&svc, year, month))
                                })
                                .await;
                            let _ = this.update(cx, |view, cx| {
                                view.cnt_stats.busy = false;
                                match result {
                                    Ok(snapshot) => {
                                        view.cnt_stats.last_error = None;
                                        view.cnt_stats.notice = Some(if is_zh {
                                            format!("已恢复备份：{filename}")
                                        } else {
                                            format!("Restored backup: {filename}")
                                        });
                                        view.cnt_stats.apply_snapshot(snapshot);
                                    }
                                    Err(error) => {
                                        view.cnt_stats.notice = None;
                                        view.cnt_stats.last_error = Some(error);
                                    }
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    })),
            )
            .child(
                Button::new("cnt-restore-cancel")
                    .label(if is_zh { "取消" } else { "Cancel" })
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.cnt_stats.confirm_restore = false;
                        cx.notify();
                    })),
            )
    } else {
        let has_backup = latest_backup.is_some();
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(
                Button::new("cnt-export-json")
                    .label(if is_zh { "导出 JSON" } else { "Export JSON" })
                    .small()
                    .disabled(busy)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.cnt_stats.busy {
                            return;
                        }
                        view.cnt_stats.busy = true;
                        let svc = export_svc.clone();
                        let year = view.cnt_stats.calendar_year;
                        let month = view.cnt_stats.calendar_month;
                        cx.notify();
                        cx.spawn(async move |this, cx| {
                            let result = cx
                                .background_executor()
                                .spawn(async move {
                                    let json = svc.stats.export_json()?;
                                    let today_label = svc
                                        .stats
                                        .summary()
                                        .map(|s| s.today_date)
                                        .unwrap_or_else(|_| "stats".to_owned());
                                    let filename = format!("stats-export-{today_label}.json");
                                    let target = svc.paths.data_dir.join(&filename);
                                    std::fs::write(&target, json).map_err(|e| e.to_string())?;
                                    Ok::<_, String>((
                                        filename,
                                        CntStatsSnapshot::fetch(&svc, year, month),
                                    ))
                                })
                                .await;
                            let _ = this.update(cx, |view, cx| {
                                view.cnt_stats.busy = false;
                                match result {
                                    Ok((filename, snapshot)) => {
                                        view.cnt_stats.last_error = None;
                                        view.cnt_stats.notice = Some(if is_zh {
                                            format!("已导出：{filename}")
                                        } else {
                                            format!("Exported: {filename}")
                                        });
                                        view.cnt_stats.apply_snapshot(snapshot);
                                    }
                                    Err(error) => {
                                        view.cnt_stats.notice = None;
                                        view.cnt_stats.last_error = Some(error);
                                    }
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    })),
            )
            .child(
                Button::new("cnt-restore-backup")
                    .label(if is_zh { "从备份恢复" } else { "Restore Backup" })
                    .small()
                    .disabled(busy || !has_backup)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.cnt_stats.confirm_restore = true;
                        view.cnt_stats.confirm_reset = false;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("cnt-open-data-dir")
                    .label(if is_zh { "打开数据目录" } else { "Data Folder" })
                    .small()
                    .on_click(cx.listener(move |_view, _, _, cx| {
                        let path = open_dir_path.clone();
                        // Run off the GPUI UI thread: on Windows `ShellExecuteW` pumps
                        // the message queue and would re-enter GPUI's `App` borrow.
                        cx.spawn(async move |this, cx| {
                            let result = cx
                                .background_executor()
                                .spawn(async move { bongocat_platform::open_directory(&path) })
                                .await;
                            let _ = this.update(cx, |view, cx| {
                                if let Err(error) = result {
                                    view.cnt_stats.last_error = Some(error.to_string());
                                } else {
                                    view.cnt_stats.last_error = None;
                                }
                                cx.notify();
                            });
                        })
                        .detach();
                    })),
            )
            .child(
                Button::new("cnt-reset-all")
                    .label(if is_zh { "重置全部统计" } else { "Reset All" })
                    .small()
                    .danger()
                    .disabled(busy)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.cnt_stats.confirm_reset = true;
                        view.cnt_stats.confirm_restore = false;
                        cx.notify();
                    })),
            )
    };

    let controls_card = div()
        .rounded_md()
        .border_1()
        .border_color(tokens.border)
        .p_3()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(tokens.text)
                        .child(if is_zh {
                            "桌宠浮窗统计胶囊"
                        } else {
                            "Pet Window Stats Pill"
                        }),
                )
                .child(
                    Switch::new("cnt-pill-visible")
                        .checked(display.visible)
                        .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                            let visible = *checked;
                            update_display_field(view, &toggle_svc, |d| d.visible = visible);
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens.muted)
                        .child(if is_zh { "胶囊位置" } else { "Pill Position" }),
                )
                .child(pos_buttons),
        )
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
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(tokens.text)
                                .child(if is_zh {
                                    "跟随桌宠大小"
                                } else {
                                    "Follow Pet Size"
                                }),
                        )
                        .child(div().text_xs().text_color(tokens.muted).child(
                            if follow_pet_scale {
                                if is_zh {
                                    "开启时随桌宠缩放，下方滑块微调跟随比例"
                                } else {
                                    "Scales with the pet window; slider tunes the ratio"
                                }
                            } else if is_zh {
                                "已解锁为固定大小，不再随桌宠缩放"
                            } else {
                                "Unlocked to fixed size regardless of pet window"
                            },
                        )),
                )
                .child(
                    Switch::new("cnt-pill-follow-scale")
                        .checked(follow_pet_scale)
                        .on_click(cx.listener(move |view, checked: &bool, _, cx| {
                            let follow = *checked;
                            update_display_field(view, &follow_svc, |d| {
                                d.follow_pet_scale = follow
                            });
                            cx.notify();
                        })),
                ),
        )
        .child({
            let span = (f32::from(MAX_PILL_SCALE_PERCENT) - f32::from(MIN_PILL_SCALE_PERCENT))
                .max(1.0);
            let mut ticks = div().relative().w_full().h(px(6.0));
            for &detent in PILL_SCALE_DETENTS {
                let frac = ((detent - f32::from(MIN_PILL_SCALE_PERCENT)) / span).clamp(0.0, 1.0);
                ticks = ticks.child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .left(relative(frac))
                        .w(px(3.0))
                        .h(px(3.0))
                        .ml(px(-1.5))
                        .rounded_full()
                        .bg(tokens.muted.opacity(0.45)),
                );
            }
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().text_xs().text_color(tokens.muted).child(
                    if follow_pet_scale {
                        if is_zh {
                            "跟随比例微调"
                        } else {
                            "Follow Ratio"
                        }
                    } else if is_zh {
                        "固定胶囊大小"
                    } else {
                        "Fixed Pill Size"
                    },
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(172.0))
                                .flex()
                                .flex_col()
                                .pt(px(4.0))
                                .child(Slider::new(&pill_scale_slider).horizontal())
                                .child(ticks),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    NumberInput::new(&pill_scale_input)
                                        .small()
                                        .w(px(96.0)),
                                )
                                .child(div().text_xs().text_color(tokens.muted).child("%")),
                        )
                        .child(
                            Button::new("cnt-pill-scale-reset")
                                .label("100%")
                                .small()
                                .disabled(clamped_pct == DEFAULT_PILL_SCALE_PERCENT)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.cnt_stats.pill_scale_syncing = true;
                                    if let Some(slider) = &view.cnt_stats.pill_scale_slider {
                                        slider.update(cx, |state, cx| {
                                            state.set_value(
                                                f32::from(DEFAULT_PILL_SCALE_PERCENT),
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                    if let Some(input) = &view.cnt_stats.pill_scale_input {
                                        input.update(cx, |state, cx| {
                                            state.set_value(
                                                SharedString::from(
                                                    DEFAULT_PILL_SCALE_PERCENT.to_string(),
                                                ),
                                                window,
                                                cx,
                                            );
                                        });
                                    }
                                    view.cnt_stats.pill_scale_last_synced =
                                        Some(DEFAULT_PILL_SCALE_PERCENT);
                                    view.cnt_stats.pill_scale_syncing = false;
                                    update_display_field(view, &reset_scale_svc, |d| {
                                        d.scale_percent = DEFAULT_PILL_SCALE_PERCENT
                                    });
                                    cx.notify();
                                })),
                        ),
                )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(tokens.muted)
                        .child(if toggle_visible {
                            if is_zh {
                                "点击桌宠上的胶囊可展开 2 页详情（今日统计 / 在线好友榜）"
                            } else {
                                "Click the pet pill to toggle 2-page details (today / online buddies)"
                            }
                        } else if is_zh {
                            "胶囊已隐藏，统计仍会在后台持续记录"
                        } else {
                            "Pill hidden; counting continues in background"
                        }),
                )
                .child(action_buttons),
        );

    let prev_svc = service.clone();
    let today_svc = service.clone();
    let next_svc = service.clone();
    let year = view.cnt_stats.calendar_year;
    let month = view.cnt_stats.calendar_month;

    let mut calendar_card = div()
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
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .text_color(tokens.text)
                        .child(if is_zh {
                            format!("{year}年{month}月 热力日历")
                        } else {
                            format!("{year}-{month:02} Heatmap Calendar")
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(
                            Button::new("cnt-cal-prev")
                                .label("<")
                                .small()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.cnt_stats.prev_month();
                                    view.cnt_stats.refresh_from(&prev_svc);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("cnt-cal-today")
                                .label(if is_zh { "今天" } else { "Today" })
                                .small()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.cnt_stats.jump_today();
                                    view.cnt_stats.refresh_from(&today_svc);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("cnt-cal-next")
                                .label(">")
                                .small()
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.cnt_stats.next_month();
                                    view.cnt_stats.refresh_from(&next_svc);
                                    cx.notify();
                                })),
                        ),
                ),
        );

    if let Some(cal) = &view.cnt_stats.calendar {
        let mut month_summary = if is_zh {
            format!(
                "本月按键 {} · 点击 {} · 活跃 {} · 记录 {} 天",
                format_number(cal.total_keys),
                format_number(cal.total_clicks),
                format_time(cal.total_active_seconds),
                cal.days_with_record
            )
        } else {
            format!(
                "Month: {} keys · {} clicks · {} active · {} days",
                format_number(cal.total_keys),
                format_number(cal.total_clicks),
                format_time(cal.total_active_seconds),
                cal.days_with_record
            )
        };
        if cal.total_gamepad_presses > 0 || cal.total_gamepad_stick_seconds > 0 {
            month_summary.push_str(&if is_zh {
                format!(
                    " · 手柄 {} · 摇杆 {}",
                    format_number(cal.total_gamepad_presses),
                    format_time(cal.total_gamepad_stick_seconds)
                )
            } else {
                format!(
                    " · {} gp · {} stick",
                    format_number(cal.total_gamepad_presses),
                    format_time(cal.total_gamepad_stick_seconds)
                )
            });
        }
        calendar_card = calendar_card.child(
            div()
                .text_xs()
                .text_color(tokens.muted)
                .child(month_summary),
        );

        let weekdays = if is_zh {
            ["日", "一", "二", "三", "四", "五", "六"]
        } else {
            ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
        };
        let mut header_row = div().flex().gap_1();
        for name in weekdays {
            header_row = header_row.child(
                div()
                    .flex_1()
                    .text_center()
                    .text_xs()
                    .text_color(tokens.muted)
                    .child(name),
            );
        }
        calendar_card = calendar_card.child(header_row);

        let selected = view.cnt_stats.selected_date.clone();
        let hovered_date = view.cnt_stats.hovered_date.clone();
        let spring_policy = cx.theme().motion_tokens().spring_control;
        for week in cal.cells.chunks(7) {
            let mut row = div().flex().gap_2();
            for cell in week {
                let bg = intensity_color(cell.intensity, &tokens, is_dark);
                let is_selected = selected.as_deref() == Some(cell.date.as_str());
                let is_hovered = hovered_date.as_deref() == Some(cell.date.as_str());
                let border_color = if is_selected || is_hovered {
                    tokens.accent
                } else if cell.is_today {
                    tokens.text
                } else {
                    tokens.border
                };
                let skirt_color = if is_selected {
                    tokens.accent
                } else if is_dark {
                    gpui_kit::hsla(0.0, 0.0, 0.06, 0.88)
                } else {
                    gpui_kit::hsla(220.0 / 360.0, 0.14, 0.72, 0.95)
                };
                let text_color = if cell.intensity >= 3 {
                    gpui_kit::hsla(0.0, 0.0, 1.0, 1.0)
                } else {
                    tokens.text
                };
                let sub_color = if cell.intensity >= 3 {
                    gpui_kit::hsla(0.0, 0.0, 0.94, 0.92)
                } else {
                    tokens.muted
                };
                let has_km =
                    cell.key_presses > 0 || cell.mouse_clicks > 0 || cell.active_seconds > 0;
                let has_gp = cell.gamepad_presses > 0 || cell.gamepad_stick_seconds > 0;
                let cell_date = cell.date.clone();
                let hover_date = cell.date.clone();
                let opacity = if cell.in_month { 1.0 } else { 0.38 };

                // Spring-driven pop-out scale (~1.09x) + lift without shifting neighbors.
                let lift = gpui_kit::base::spring(
                    ("cnt-cal-keycap", cell.date.clone()),
                    if is_hovered { 1.0_f32 } else { 0.0_f32 },
                    spring_policy,
                    window,
                    cx,
                );
                let expand_x = 4.0 * lift;
                let expand_y = 4.5 * lift;

                let mut keycap_face = div()
                    .w_full()
                    .h_full()
                    .rounded_md()
                    .border_1()
                    .border_color(border_color)
                    .bg(bg)
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(text_color)
                            .child(cell.day.to_string()),
                    );

                if has_km || has_gp {
                    let mut cols = div().flex().gap_1().text_xs();
                    if has_km {
                        let km_col = div()
                            .flex()
                            .flex_col()
                            .text_color(sub_color)
                            .child(format!("键{}", format_number(cell.key_presses)))
                            .child(format!("鼠{}", format_number(cell.mouse_clicks)))
                            .child(format!("时{}", format_time(cell.active_seconds)));
                        cols = cols.child(km_col);
                    }
                    if has_gp {
                        let gp_col = div()
                            .flex()
                            .flex_col()
                            .text_color(sub_color)
                            .child(format!("柄{}", format_number(cell.gamepad_presses)))
                            .child(format!("杆{}", format_time(cell.gamepad_stick_seconds)));
                        cols = cols.child(gp_col);
                    }
                    keycap_face = keycap_face.child(cols);
                }

                // Mechanical keyboard keycap shell: darker bottom skirt + raised top face.
                let keycap = div()
                    .id(SharedString::from(format!("cnt-cell-{}", cell.date)))
                    .absolute()
                    .left(px(-expand_x))
                    .right(px(-expand_x))
                    .top(px(-expand_y - 2.0 * lift))
                    .bottom(px(-expand_y + 2.0 * lift))
                    .rounded_lg()
                    .bg(skirt_color)
                    .pb(px(4.0))
                    .opacity(opacity)
                    .cursor_pointer()
                    .shadow_sm()
                    .when(lift > 0.05, |el| el.shadow_lg())
                    .active(|el| el.pb(px(1.5)).pt(px(2.5)))
                    .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                        if *hovered {
                            if view.cnt_stats.hovered_date.as_deref() != Some(hover_date.as_str()) {
                                view.cnt_stats.hovered_date = Some(hover_date.clone());
                                cx.notify();
                            }
                        } else if view.cnt_stats.hovered_date.as_deref() == Some(hover_date.as_str())
                        {
                            view.cnt_stats.hovered_date = None;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.cnt_stats.selected_date = Some(cell_date.clone());
                        cx.notify();
                    }))
                    .child(keycap_face);

                row = row.child(div().flex_1().h(px(74.0)).relative().child(keycap));
            }
            calendar_card = calendar_card.child(row);
        }

        if let Some(selected_date) = selected.as_deref()
            && let Some(cell) = cal.cells.iter().find(|c| c.date == selected_date)
        {
            let mut detail = if is_zh {
                format!(
                    "{}：按键 {} · 点击 {} · 活跃 {}",
                    cell.date,
                    format_number(cell.key_presses),
                    format_number(cell.mouse_clicks),
                    format_time(cell.active_seconds)
                )
            } else {
                format!(
                    "{}: {} keys · {} clicks · {} active",
                    cell.date,
                    format_number(cell.key_presses),
                    format_number(cell.mouse_clicks),
                    format_time(cell.active_seconds)
                )
            };
            if cell.gamepad_presses > 0 || cell.gamepad_stick_seconds > 0 {
                detail.push_str(&if is_zh {
                    format!(
                        " · 手柄 {} · 摇杆 {}",
                        format_number(cell.gamepad_presses),
                        format_time(cell.gamepad_stick_seconds)
                    )
                } else {
                    format!(
                        " · {} gp · {} stick",
                        format_number(cell.gamepad_presses),
                        format_time(cell.gamepad_stick_seconds)
                    )
                });
            }
            calendar_card = calendar_card.child(
                div()
                    .mt_1()
                    .rounded_sm()
                    .bg(tokens.overlay)
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(tokens.text)
                    .child(detail),
            );
        }
    }

    let mut root = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(stats_row)
        .child(controls_card)
        .child(calendar_card);

    if let Some(notice) = &view.cnt_stats.notice {
        root = root.child(
            div()
                .text_xs()
                .text_color(tokens.muted)
                .child(notice.clone()),
        );
    }
    if let Some(error) = &view.cnt_stats.last_error {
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
