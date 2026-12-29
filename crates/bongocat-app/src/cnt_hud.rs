//! Sleek, ultra-compact native RGBA8 HUD renderer for `bongocat-cnt`.
//!
//! Renders:
//! 1. Ultra-compact translucent stat pill (`~19px` tall, `4px` corner inset)
//!    with crisp anti-aliased mini vector icons (keyboard/mouse/gamepad/stick)
//!    and a rainbow `.pill-glow` border when buddies are online.
//! 2. Compact dark-glass details popover (2 pages: today / top-3 online buddies
//!    with quick `👍` react buttons).
//! 3. Animated comic speech-bubble reaction toast floating above BongoCat's head
//!    with a downward-pointing tail, spring pop-in, QQ-style `×N` orange-gold
//!    combo badge, beat bounce + sparkle dots, and gentle fade-out.

use bongocat_cnt::{
    PeerInfo, StatsSummary,
    hud::{format_number, format_time},
};
use bongocat_plugin_hud::{HudFont, HudLayer, HudRect, HudTarget, HudViewport};

const CORNER_MARGIN: f32 = 4.0;
const PILL_FONT_SIZE: f32 = 10.5;
const DETAIL_FONT_SIZE: f32 = 9.5;
const BUBBLE_EMOJI_SIZE: f32 = 14.0;
const BUBBLE_TEXT_SIZE: f32 = 11.0;
const BUBBLE_BADGE_SIZE: f32 = 10.0;

pub(crate) struct CntHudBubble<'a> {
    pub(crate) nickname: &'a str,
    pub(crate) emoji: &'a str,
    pub(crate) combo: u16,
    pub(crate) age_secs: f32,
    pub(crate) beat_age_secs: f32,
    pub(crate) ttl_remaining_secs: f32,
}

pub(crate) const PICKER_EMOJIS: [(&str, [f32; 3]); 7] = [
    ("🐱", [1.0, 0.72, 0.30]),
    ("❤️", [1.0, 0.30, 0.43]),
    ("👍", [1.0, 0.76, 0.28]),
    ("😂", [1.0, 0.85, 0.30]),
    ("🎉", [1.0, 0.48, 0.78]),
    ("🤩", [1.0, 0.79, 0.23]),
    ("🔥", [1.0, 0.42, 0.17]),
];

pub(crate) struct FloatingEmojiView<'a> {
    pub(crate) emoji: &'a str,
    pub(crate) age_secs: f32,
    pub(crate) drift: f32,
}

pub(crate) struct HornView {
    pub(crate) age_secs: f32,
    pub(crate) ttl_remaining_secs: f32,
}

pub(crate) struct CntHudScene<'a> {
    pub(crate) summary: &'a StatsSummary,
    pub(crate) peers: &'a [PeerInfo],
    pub(crate) is_gamepad: bool,
    pub(crate) details_open: bool,
    pub(crate) details_page: u8,
    pub(crate) emoji_bar_peer: Option<&'a str>,
    pub(crate) tray_emojis: &'a [String],
    pub(crate) tray_page: usize,
    pub(crate) bubble: Option<CntHudBubble<'a>>,
    pub(crate) horn: Option<HornView>,
    pub(crate) floating_emojis: &'a [FloatingEmojiView<'a>],
}

const TRAY_PAGE_SIZE: usize = 7;

struct RenderedPart {
    origin_x: f32, // device px
    origin_y: f32, // device px
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    targets: Vec<HudTarget>,
}

pub(crate) fn render_cnt_hud(
    font: &HudFont,
    viewport: HudViewport,
    plugin_id: &str,
    scene: &CntHudScene<'_>,
) -> Option<HudLayer> {
    if !viewport.is_usable() {
        return None;
    }
    let scale = viewport.scale;
    let logical_w = (viewport.width as f32 / scale).max(1.0);
    let logical_h = (viewport.height as f32 / scale).max(1.0);

    let mut parts: Vec<RenderedPart> = Vec::with_capacity(3);
    let show_pill = scene.summary.display.visible;
    let online_count = scene.peers.iter().filter(|p| p.online).count();

    if show_pill {
        let (pill_part, pill_rect) = render_pill(
            font,
            viewport,
            plugin_id,
            scene.summary,
            scene.is_gamepad,
            online_count,
            logical_w,
            logical_h,
        );
        if scene.details_open
            && let Some(detail_part) = render_details(
                font,
                viewport,
                plugin_id,
                scene,
                pill_rect,
                logical_w,
                logical_h,
            )
        {
            parts.push(detail_part);
        }
        parts.push(pill_part);
    }

    if let Some(bubble) = &scene.bubble
        && let Some(bubble_part) = render_bubble(font, viewport, bubble, logical_w, logical_h)
    {
        parts.push(bubble_part);
    }

    if let Some(fountain_part) = render_fountain_and_horn(
        font,
        viewport,
        scene.horn.as_ref(),
        scene.floating_emojis,
        logical_w,
        logical_h,
    ) {
        parts.push(fountain_part);
    }

    if parts.is_empty() {
        return None;
    }

    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x: f32 = 0.0;
    let mut max_y: f32 = 0.0;
    for part in &parts {
        min_x = min_x.min(part.origin_x.floor().max(0.0));
        min_y = min_y.min(part.origin_y.floor().max(0.0));
        max_x = max_x.max((part.origin_x + part.width as f32).min(viewport.width as f32));
        max_y = max_y.max((part.origin_y + part.height as f32).min(viewport.height as f32));
    }
    if max_x <= min_x || max_y <= min_y {
        return None;
    }

    let width = (max_x - min_x).ceil() as u32;
    let height = (max_y - min_y).ceil() as u32;
    let mut canvas = MiniCanvas::new(width, height);
    let mut targets = Vec::new();
    for part in parts {
        let ox = (part.origin_x - min_x).round().max(0.0) as i64;
        let oy = (part.origin_y - min_y).round().max(0.0) as i64;
        canvas.blit_premul(ox, oy, part.width, part.height, &part.pixels);
        targets.extend(part.targets);
    }

    Some(HudLayer {
        width,
        height,
        pixels: canvas.pixels,
        origin_x: min_x,
        origin_y: min_y,
        window_width: viewport.width,
        window_height: viewport.height,
        targets,
    })
}

#[allow(clippy::too_many_arguments)]
fn render_pill(
    font: &HudFont,
    viewport: HudViewport,
    plugin_id: &str,
    summary: &StatsSummary,
    is_gamepad: bool,
    online_count: usize,
    logical_w: f32,
    logical_h: f32,
) -> (RenderedPart, HudRect) {
    let scale = viewport.scale;
    let left_text = if is_gamepad {
        format_number(summary.today_gamepad_presses)
    } else {
        format_number(summary.today_key_presses)
    };
    let right_text = if is_gamepad {
        format_time(summary.today_gamepad_stick_seconds)
    } else {
        format_number(summary.today_mouse_clicks)
    };

    let font_px = PILL_FONT_SIZE * scale;
    let left_icon_w = if is_gamepad { 11.5 } else { 11.0 };
    let right_icon_w = if is_gamepad { 9.0 } else { 7.5 };
    let left_text_w = font.measure_text(&left_text, font_px) / scale;
    let right_text_w = font.measure_text(&right_text, font_px) / scale;
    let online_dot_space = if online_count > 0 { 7.0 } else { 0.0 };

    let pad_x = 6.5;
    let pill_h = 18.5;
    let inner_gap = 2.5;
    let pair_gap = 6.0;
    let content_w =
        left_icon_w + inner_gap + left_text_w + pair_gap + right_icon_w + inner_gap + right_text_w + online_dot_space;
    let pill_w = (content_w + pad_x * 2.0).max(48.0).min((logical_w - 8.0).max(48.0));

    let pos = summary.display.position.as_str();
    let x = match pos {
        "top-right" | "bottom-right" => (logical_w - pill_w - CORNER_MARGIN).max(2.0),
        _ => CORNER_MARGIN,
    };
    let y = match pos {
        "top-left" | "top-right" => CORNER_MARGIN,
        _ => (logical_h - pill_h - CORNER_MARGIN).max(2.0),
    };

    let border_pad = if online_count > 0 { 2.0 } else { 1.0 };
    let bmp_w = ((pill_w + border_pad * 2.0) * scale).ceil().max(1.0) as u32;
    let bmp_h = ((pill_h + border_pad * 2.0) * scale).ceil().max(1.0) as u32;
    let mut canvas = MiniCanvas::new(bmp_w, bmp_h);

    let pill_rect = HudRect::new(
        border_pad * scale,
        border_pad * scale,
        pill_w * scale,
        pill_h * scale,
    );
    let radius = pill_rect.height * 0.5;

    // Smoky translucent fill matching friend's compact stat-pill.
    canvas.fill_rounded_rect(pill_rect, radius, [0.06, 0.07, 0.09, 0.52]);
    if online_count > 0 {
        canvas.stroke_rainbow_pill(pill_rect, radius, (1.4 * scale).max(1.0), 0.92);
    } else {
        canvas.stroke_rounded_rect(
            pill_rect,
            radius,
            [1.0, 1.0, 1.0, 0.16],
            (0.9 * scale).max(1.0),
        );
    }

    let icon_color = [1.0, 1.0, 1.0, 0.88];
    let text_color = [1.0, 1.0, 1.0, 0.94];
    let mut pen_x = border_pad + pad_x;
    let center_y = border_pad + pill_h * 0.5;

    if is_gamepad {
        canvas.draw_gamepad_icon(pen_x * scale, center_y * scale, scale, icon_color);
    } else {
        canvas.draw_keyboard_icon(pen_x * scale, center_y * scale, scale, icon_color);
    }
    pen_x += left_icon_w + inner_gap;
    canvas.draw_text_centered(font, &left_text, pen_x * scale, center_y * scale, font_px, text_color);
    pen_x += left_text_w + pair_gap;

    if is_gamepad {
        canvas.draw_stick_icon(pen_x * scale, center_y * scale, scale, icon_color);
    } else {
        canvas.draw_mouse_icon(pen_x * scale, center_y * scale, scale, icon_color);
    }
    pen_x += right_icon_w + inner_gap;
    canvas.draw_text_centered(font, &right_text, pen_x * scale, center_y * scale, font_px, text_color);
    pen_x += right_text_w;

    if online_count > 0 {
        canvas.fill_circle(
            (pen_x + 4.5) * scale,
            center_y * scale,
            2.2 * scale,
            [0.36, 0.90, 0.69, 0.95],
        );
    }

    let logical_rect = HudRect::new(x, y, pill_w, pill_h);
    let device_target = HudRect::new(x * scale, y * scale, pill_w * scale, pill_h * scale);
    let part = RenderedPart {
        origin_x: (x - border_pad) * scale,
        origin_y: (y - border_pad) * scale,
        width: bmp_w,
        height: bmp_h,
        pixels: canvas.pixels,
        targets: vec![HudTarget {
            plugin: plugin_id.to_owned(),
            id: "pill_toggle".to_owned(),
            rect: device_target,
        }],
    };
    (part, logical_rect)
}

fn render_details(
    font: &HudFont,
    viewport: HudViewport,
    plugin_id: &str,
    scene: &CntHudScene<'_>,
    pill_rect: HudRect,
    logical_w: f32,
    logical_h: f32,
) -> Option<RenderedPart> {
    let scale = viewport.scale;
    let font_px = DETAIL_FONT_SIZE * scale;
    let is_buddies = scene.details_page % 2 == 1;
    let pad_x = 7.0;
    let pad_y = 5.0;

    let mut online: Vec<&PeerInfo> = scene.peers.iter().filter(|p| p.online).collect();
    online.sort_by(|a, b| {
        (b.today.key_presses + b.today.mouse_clicks)
            .cmp(&(a.today.key_presses + a.today.mouse_clicks))
    });
    online.truncate(3);

    if is_buddies && !online.is_empty() {
        // Match friend's sleek 2-line medal buddy card + clickable 7-emoji bar directly below!
        let card_row_h = 31.0;
        let row_gap = 3.0;
        let card_w = 132.0_f32.min((logical_w - 8.0).max(96.0));
        let cards_h = online.len() as f32 * card_row_h + (online.len().saturating_sub(1)) as f32 * row_gap;

        let show_emoji_bar = scene
            .emoji_bar_peer
            .is_some_and(|sel| online.iter().any(|p| p.client_id == sel))
            && !scene.tray_emojis.is_empty();
        let emoji_tile = 22.0_f32;
        let emoji_gap = 3.0_f32;
        let emoji_pad_x = 5.0_f32;
        let emoji_pad_y = 4.0_f32;
        let has_pages = scene.tray_emojis.len() > TRAY_PAGE_SIZE;
        let page_count = scene.tray_emojis.len().div_ceil(TRAY_PAGE_SIZE).max(1);
        let cur_page = scene.tray_page.min(page_count - 1);
        let start_idx = cur_page * TRAY_PAGE_SIZE;
        let end_idx = (start_idx + TRAY_PAGE_SIZE).min(scene.tray_emojis.len());
        let visible_count = end_idx.saturating_sub(start_idx).max(1);
        let nav_w = if has_pages { 12.0 } else { 0.0 };
        let nav_gap = if has_pages { 3.0 } else { 0.0 };
        let progress_h = if has_pages { 3.5 } else { 0.0 };

        let bar_w = visible_count as f32 * emoji_tile
            + visible_count.saturating_sub(1) as f32 * emoji_gap
            + emoji_pad_x * 2.0
            + (nav_w + nav_gap) * 2.0;
        let bar_h = emoji_tile + emoji_pad_y * 2.0 + progress_h;
        let bar_gap = 3.0_f32;

        let total_w = if show_emoji_bar {
            card_w.max(bar_w)
        } else {
            card_w
        }
        .min((logical_w - 8.0).max(96.0));
        let total_h = cards_h + if show_emoji_bar { bar_gap + bar_h } else { 0.0 };

        let pos = scene.summary.display.position.as_str();
        let x = match pos {
            "top-right" | "bottom-right" => (pill_rect.right() - total_w).max(CORNER_MARGIN),
            _ => pill_rect
                .x
                .min((logical_w - total_w - CORNER_MARGIN).max(CORNER_MARGIN)),
        };
        let y = match pos {
            "top-left" | "top-right" => {
                (pill_rect.bottom() + 4.0).min((logical_h - total_h - 4.0).max(4.0))
            }
            _ => (pill_rect.y - total_h - 4.0).max(4.0),
        };

        let bmp_w = (total_w * scale).ceil().max(1.0) as u32;
        let bmp_h = (total_h * scale).ceil().max(1.0) as u32;
        let mut canvas = MiniCanvas::new(bmp_w, bmp_h);
        let mut targets = Vec::new();

        let medal_colors: [[f32; 4]; 3] = [
            [0.96, 0.72, 0.19, 0.98], // gold
            [0.75, 0.78, 0.83, 0.98], // silver
            [0.80, 0.50, 0.29, 0.98], // bronze
        ];
        let gold_text = [0.97, 0.84, 0.38, 0.98];
        let white_text = [1.0, 1.0, 1.0, 0.93];
        let muted_icon = [1.0, 1.0, 1.0, 0.82];

        let card_x = match pos {
            "top-right" | "bottom-right" => total_w - card_w,
            _ => 0.0,
        };

        for (idx, peer) in online.iter().enumerate() {
            let cy_top = idx as f32 * (card_row_h + row_gap);
            let is_selected = scene.emoji_bar_peer == Some(peer.client_id.as_str());
            let r = HudRect::new(
                card_x * scale,
                cy_top * scale,
                card_w * scale,
                card_row_h * scale,
            );
            canvas.fill_rounded_rect(r, 8.0 * scale, [0.10, 0.11, 0.14, 0.72]);
            let border_color = if is_selected {
                [1.0, 0.76, 0.32, 0.65]
            } else {
                [1.0, 1.0, 1.0, 0.16]
            };
            canvas.stroke_rounded_rect(r, 8.0 * scale, border_color, scale);

            // Line 1: Medal badge + nickname + clock icon + active time
            let line1_y = (cy_top + 9.5) * scale;
            let medal_cx = (card_x + 11.5) * scale;
            canvas.fill_circle(medal_cx, line1_y, 5.2 * scale, medal_colors[idx.min(2)]);
            let rank = format!("{}", idx + 1);
            let rw = font.measure_text(&rank, 7.5 * scale);
            canvas.draw_text_centered(
                font,
                &rank,
                medal_cx - rw * 0.5,
                line1_y,
                7.5 * scale,
                [0.14, 0.12, 0.08, 0.98],
            );

            let name = truncate_chars(&peer.nickname, 6);
            canvas.draw_text_centered(
                font,
                &name,
                (card_x + 19.5) * scale,
                line1_y,
                9.5 * scale,
                gold_text,
            );

            let time_text = format_time(peer.today.active_sec);
            let tw = font.measure_text(&time_text, 9.0 * scale);
            let time_x = (card_x + card_w - 7.5) * scale - tw;
            canvas.draw_text_centered(font, &time_text, time_x, line1_y, 9.0 * scale, white_text);
            canvas.draw_clock_icon(time_x - 10.5 * scale, line1_y, scale, muted_icon);

            // Line 2: Mini keyboard icon + keys + mini mouse icon + clicks
            let line2_y = (cy_top + 22.0) * scale;
            let mut pen_x = card_x + 8.0;
            canvas.draw_keyboard_icon(pen_x * scale, line2_y, scale * 0.9, muted_icon);
            pen_x += 12.5;
            let k_text = format_number(peer.today.key_presses);
            canvas.draw_text_centered(font, &k_text, pen_x * scale, line2_y, 9.5 * scale, white_text);
            pen_x += font.measure_text(&k_text, 9.5 * scale) / scale + 8.0;
            canvas.draw_mouse_icon(pen_x * scale, line2_y, scale * 0.85, muted_icon);
            pen_x += 8.8;
            let m_text = format_number(peer.today.mouse_clicks);
            canvas.draw_text_centered(font, &m_text, pen_x * scale, line2_y, 9.5 * scale, white_text);

            targets.push(HudTarget {
                plugin: plugin_id.to_owned(),
                id: format!("peer_select:{}", peer.client_id),
                rect: HudRect::new(
                    (x + card_x) * scale,
                    (y + cy_top) * scale,
                    card_w * scale,
                    card_row_h * scale,
                ),
            });
        }

        if show_emoji_bar {
            let bar_y = cards_h + bar_gap;
            let bar_x = match pos {
                "top-right" | "bottom-right" => (total_w - bar_w).max(0.0),
                _ => 0.0,
            };
            let actual_bar_w = bar_w.min(total_w);
            let bar_rect = HudRect::new(
                bar_x * scale,
                bar_y * scale,
                actual_bar_w * scale,
                bar_h * scale,
            );
            canvas.fill_rounded_rect(bar_rect, 8.0 * scale, [0.08, 0.10, 0.13, 0.88]);
            canvas.stroke_rounded_rect(bar_rect, 8.0 * scale, [1.0, 1.0, 1.0, 0.14], scale);

            let mut tile_start_x = bar_x + emoji_pad_x;
            if has_pages {
                let prev_rect = HudRect::new(
                    tile_start_x * scale,
                    (bar_y + emoji_pad_y) * scale,
                    nav_w * scale,
                    emoji_tile * scale,
                );
                let prev_color = if cur_page > 0 {
                    [1.0, 1.0, 1.0, 0.86]
                } else {
                    [1.0, 1.0, 1.0, 0.30]
                };
                let lw = font.measure_text("<", 9.0 * scale);
                canvas.draw_text_centered(
                    font,
                    "<",
                    prev_rect.x + (prev_rect.width - lw) * 0.5,
                    prev_rect.y + prev_rect.height * 0.5,
                    9.0 * scale,
                    prev_color,
                );
                targets.push(HudTarget {
                    plugin: plugin_id.to_owned(),
                    id: "tray_prev".to_owned(),
                    rect: HudRect::new(
                        (x + tile_start_x) * scale,
                        (y + bar_y + emoji_pad_y) * scale,
                        nav_w * scale,
                        emoji_tile * scale,
                    ),
                });
                tile_start_x += nav_w + nav_gap;
            }

            for (slot_idx, global_idx) in (start_idx..end_idx).enumerate() {
                let emoji = &scene.tray_emojis[global_idx];
                let tx = tile_start_x + slot_idx as f32 * (emoji_tile + emoji_gap);
                let ty = bar_y + emoji_pad_y;
                if tx + emoji_tile > bar_x + actual_bar_w {
                    break;
                }
                let trect = HudRect::new(
                    tx * scale,
                    ty * scale,
                    emoji_tile * scale,
                    emoji_tile * scale,
                );
                canvas.fill_rounded_rect(trect, 5.0 * scale, [1.0, 1.0, 1.0, 0.08]);
                if let Some((ew, eh, ergba)) = color_emoji_bitmap(emoji, 14.5 * scale) {
                    let ox = (trect.x + (trect.width - ew as f32) * 0.5).round() as i64;
                    let oy = (trect.y + (trect.height - eh as f32) * 0.5).round() as i64;
                    canvas.blit_premul_alpha(ox, oy, ew, eh, &ergba, 1.0);
                } else {
                    let label = sanitize_bubble_emoji(emoji, font);
                    let rgb = emoji_tint(emoji);
                    let ep = 12.5 * scale;
                    let lw = font.measure_text(&label, ep);
                    canvas.draw_text_centered(
                        font,
                        &label,
                        trect.x + (trect.width - lw) * 0.5,
                        trect.y + trect.height * 0.5,
                        ep,
                        [rgb[0], rgb[1], rgb[2], 0.98],
                    );
                }
                targets.push(HudTarget {
                    plugin: plugin_id.to_owned(),
                    id: format!("react_emoji:{global_idx}"),
                    rect: HudRect::new(
                        (x + tx) * scale,
                        (y + ty) * scale,
                        emoji_tile * scale,
                        emoji_tile * scale,
                    ),
                });
            }

            if has_pages {
                let next_x = bar_x + actual_bar_w - emoji_pad_x - nav_w;
                let next_rect = HudRect::new(
                    next_x * scale,
                    (bar_y + emoji_pad_y) * scale,
                    nav_w * scale,
                    emoji_tile * scale,
                );
                let next_color = if cur_page + 1 < page_count {
                    [1.0, 1.0, 1.0, 0.86]
                } else {
                    [1.0, 1.0, 1.0, 0.30]
                };
                let rw = font.measure_text(">", 9.0 * scale);
                canvas.draw_text_centered(
                    font,
                    ">",
                    next_rect.x + (next_rect.width - rw) * 0.5,
                    next_rect.y + next_rect.height * 0.5,
                    9.0 * scale,
                    next_color,
                );
                targets.push(HudTarget {
                    plugin: plugin_id.to_owned(),
                    id: "tray_next".to_owned(),
                    rect: HudRect::new(
                        (x + next_x) * scale,
                        (y + bar_y + emoji_pad_y) * scale,
                        nav_w * scale,
                        emoji_tile * scale,
                    ),
                });

                // Sleek bottom scroll progress track matching 1.1.5 `.tray-progress`.
                let track_x = bar_x + emoji_pad_x;
                let track_w = (actual_bar_w - emoji_pad_x * 2.0).max(8.0);
                let track_y = bar_y + bar_h - 3.5;
                let track_h = 2.0;
                canvas.fill_rounded_rect(
                    HudRect::new(
                        track_x * scale,
                        track_y * scale,
                        track_w * scale,
                        track_h * scale,
                    ),
                    track_h * 0.5 * scale,
                    [1.0, 1.0, 1.0, 0.14],
                );
                let seg_w = track_w / page_count as f32;
                let fill_x = track_x + seg_w * cur_page as f32;
                canvas.fill_rounded_rect(
                    HudRect::new(
                        fill_x * scale,
                        track_y * scale,
                        seg_w * scale,
                        track_h * scale,
                    ),
                    track_h * 0.5 * scale,
                    [1.0, 1.0, 1.0, 0.65],
                );
            }
        }

        return Some(RenderedPart {
            origin_x: x * scale,
            origin_y: y * scale,
            width: bmp_w,
            height: bmp_h,
            pixels: canvas.pixels,
            targets,
        });
    }

    let row_h = 14.5;
    let btn_h = 17.0;
    let (rows_count, content_w): (usize, f32) = if is_buddies {
        (1, 108.0)
    } else {
        (3, 128.0)
    };

    let card_w = (content_w + pad_x * 2.0).min((logical_w - 8.0).max(96.0));
    let card_h = pad_y * 2.0 + rows_count as f32 * row_h + 4.0 + btn_h;

    let pos = scene.summary.display.position.as_str();
    let x = match pos {
        "top-right" | "bottom-right" => (pill_rect.right() - card_w).max(CORNER_MARGIN),
        _ => pill_rect
            .x
            .min((logical_w - card_w - CORNER_MARGIN).max(CORNER_MARGIN)),
    };
    let y = match pos {
        "top-left" | "top-right" => {
            (pill_rect.bottom() + 4.0).min((logical_h - card_h - 4.0).max(4.0))
        }
        _ => (pill_rect.y - card_h - 4.0).max(4.0),
    };

    let bmp_w = (card_w * scale).ceil().max(1.0) as u32;
    let bmp_h = (card_h * scale).ceil().max(1.0) as u32;
    let mut canvas = MiniCanvas::new(bmp_w, bmp_h);

    let rect = HudRect::new(0.0, 0.0, bmp_w as f32, bmp_h as f32);
    canvas.fill_rounded_rect(rect, 7.0 * scale, [0.07, 0.08, 0.10, 0.78]);
    canvas.stroke_rounded_rect(rect, 7.0 * scale, [1.0, 1.0, 1.0, 0.16], scale);

    let muted = [1.0, 1.0, 1.0, 0.68];
    let bright = [1.0, 1.0, 1.0, 0.94];
    let mut targets = Vec::new();

    if is_buddies {
        let cy = (pad_y + row_h * 0.5) * scale;
        canvas.draw_text_centered(font, "暂无在线好友", pad_x * scale, cy, font_px, muted);
    } else {
        let rows = if scene.is_gamepad {
            [
                ("手柄按键", format_number(scene.summary.today_gamepad_presses)),
                ("摇杆时长", format_time(scene.summary.today_gamepad_stick_seconds)),
                ("上次按键", format_number(scene.summary.last_gamepad_presses)),
            ]
        } else {
            [
                ("今日活跃", format_time(scene.summary.today_active_seconds)),
                ("上次按键", format_number(scene.summary.last_key_presses)),
                ("上次点击", format_number(scene.summary.last_mouse_clicks)),
            ]
        };
        for (idx, (label, value)) in rows.iter().enumerate() {
            let cy = (pad_y + idx as f32 * row_h + row_h * 0.5) * scale;
            canvas.draw_text_centered(font, label, pad_x * scale, cy, font_px, muted);
            let vw = font.measure_text(value, font_px);
            canvas.draw_text_centered(
                font,
                value,
                (card_w - pad_x) * scale - vw,
                cy,
                font_px,
                bright,
            );
        }
    }

    // Compact footer buttons: tab switch + close.
    let btn_y = pad_y + rows_count as f32 * row_h + 4.0;
    let tab_label = if is_buddies { "今日" } else { "好友榜" };
    let close_w = 24.0;
    let tab_w = (card_w - pad_x * 2.0 - close_w - 4.0).max(40.0);

    let tab_rect = HudRect::new(pad_x * scale, btn_y * scale, tab_w * scale, btn_h * scale);
    canvas.fill_rounded_rect(tab_rect, 4.5 * scale, [1.0, 1.0, 1.0, 0.14]);
    let tw = font.measure_text(tab_label, font_px);
    canvas.draw_text_centered(
        font,
        tab_label,
        tab_rect.x + (tab_rect.width - tw) * 0.5,
        tab_rect.y + tab_rect.height * 0.5,
        font_px,
        bright,
    );
    targets.push(HudTarget {
        plugin: plugin_id.to_owned(),
        id: "page_next".to_owned(),
        rect: HudRect::new((x + pad_x) * scale, (y + btn_y) * scale, tab_w * scale, btn_h * scale),
    });

    let close_x = card_w - pad_x - close_w;
    let close_rect = HudRect::new(close_x * scale, btn_y * scale, close_w * scale, btn_h * scale);
    canvas.fill_rounded_rect(close_rect, 4.5 * scale, [1.0, 1.0, 1.0, 0.08]);
    let cw = font.measure_text("×", font_px);
    canvas.draw_text_centered(
        font,
        "×",
        close_rect.x + (close_rect.width - cw) * 0.5,
        close_rect.y + close_rect.height * 0.5,
        font_px,
        muted,
    );
    targets.push(HudTarget {
        plugin: plugin_id.to_owned(),
        id: "details_close".to_owned(),
        rect: HudRect::new(
            (x + close_x) * scale,
            (y + btn_y) * scale,
            close_w * scale,
            btn_h * scale,
        ),
    });

    Some(RenderedPart {
        origin_x: x * scale,
        origin_y: y * scale,
        width: bmp_w,
        height: bmp_h,
        pixels: canvas.pixels,
        targets,
    })
}

fn render_bubble(
    font: &HudFont,
    viewport: HudViewport,
    bubble: &CntHudBubble<'_>,
    logical_w: f32,
    _logical_h: f32,
) -> Option<RenderedPart> {
    let scale = viewport.scale;

    // 4-phase animation: spring pop-in, beat bounce, steady hold, gentle float fade-out.
    let alpha_in = (bubble.age_secs / 0.18).clamp(0.0, 1.0);
    let alpha_out = (bubble.ttl_remaining_secs / 0.45).clamp(0.0, 1.0);
    let alpha = alpha_in.min(alpha_out);
    if alpha <= 0.01 {
        return None;
    }

    let pop_y = if bubble.age_secs < 0.28 {
        let t = bubble.age_secs / 0.28;
        if t < 0.6 {
            let p = t / 0.6;
            10.0 * (1.0 - p) - 3.0 * p
        } else {
            let p = (t - 0.6) / 0.4;
            -3.0 * (1.0 - p)
        }
    } else {
        0.0
    };
    let beat_t = (bubble.beat_age_secs / 0.26).clamp(0.0, 1.0);
    let beat_hop = if bubble.beat_age_secs < 0.26 {
        -5.0 * (std::f32::consts::PI * beat_t).sin()
    } else {
        0.0
    };
    let fade_float = if bubble.ttl_remaining_secs < 0.45 {
        -8.0 * (1.0 - alpha_out)
    } else {
        0.0
    };
    let y_offset = pop_y + beat_hop + fade_float;

    let color_emoji = color_emoji_bitmap(bubble.emoji, 15.5 * scale);
    let emoji_text = sanitize_bubble_emoji(bubble.emoji, font);
    let nick_text = truncate_chars(bubble.nickname, 12);
    let emoji_px = BUBBLE_EMOJI_SIZE * scale;
    let text_px = BUBBLE_TEXT_SIZE * scale;
    let badge_px = BUBBLE_BADGE_SIZE * scale;

    let emoji_w = if let Some((ew, _, _)) = &color_emoji {
        *ew as f32 / scale
    } else {
        font.measure_text(&emoji_text, emoji_px) / scale
    };
    let nick_w = font.measure_text(&nick_text, text_px) / scale;
    let has_badge = bubble.combo >= 2;
    let badge_text = if has_badge {
        format!("×{}", bubble.combo)
    } else {
        String::new()
    };
    let badge_text_w = if has_badge {
        font.measure_text(&badge_text, badge_px) / scale
    } else {
        0.0
    };
    let badge_w = if has_badge { badge_text_w + 10.0 } else { 0.0 };
    let badge_h = 15.0;

    let pad_x = 10.0;
    let bubble_h = 25.0;
    let tail_h = 6.0;
    let tail_half_w = 5.5;
    let inner_w = emoji_w + 4.0 + nick_w + if has_badge { 5.0 + badge_w } else { 0.0 };
    let bubble_w = (inner_w + pad_x * 2.0)
        .max(60.0)
        .min((logical_w - 20.0).max(60.0));

    let sparkle_pad = 10.0;
    let shadow_pad = 4.0;
    let canvas_w_log = bubble_w + sparkle_pad * 2.0;
    let canvas_h_log = bubble_h + tail_h + sparkle_pad + shadow_pad;

    let bmp_w = (canvas_w_log * scale).ceil().max(1.0) as u32;
    let bmp_h = (canvas_h_log * scale).ceil().max(1.0) as u32;
    let mut canvas = MiniCanvas::new(bmp_w, bmp_h);

    let bx = sparkle_pad * scale;
    let by = sparkle_pad * scale;
    let bw = bubble_w * scale;
    let bh = bubble_h * scale;
    let radius = bh * 0.5;
    let cx = bx + bw * 0.5;
    let bubble_rect = HudRect::new(bx, by, bw, bh);

    // 2.0.0-style compact dark frosted pill at top-center (crisp over both light & dark walls).
    let shadow_rect = HudRect::new(bx, by + 1.4 * scale, bw, bh);
    canvas.fill_rounded_rect(shadow_rect, radius, [0.0, 0.0, 0.0, 0.22 * alpha]);

    let fill = [0.08, 0.08, 0.10, 0.78 * alpha];
    let border = [1.0, 1.0, 1.0, 0.16 * alpha];
    canvas.fill_rounded_rect(bubble_rect, radius, fill);
    canvas.stroke_rounded_rect(bubble_rect, radius, border, (1.0 * scale).max(1.0));

    // Content: full-color emoji, crisp white nickname, and QQ-style combo badge.
    let center_y = by + bh * 0.5;
    let mut pen_x = sparkle_pad + pad_x;
    if let Some((ew, eh, ergba)) = color_emoji {
        let oy = (center_y - eh as f32 * 0.5).round() as i64;
        canvas.blit_premul_alpha((pen_x * scale).round() as i64, oy, ew, eh, &ergba, alpha);
    } else {
        let emoji_rgb = emoji_tint(bubble.emoji);
        canvas.draw_text_centered(
            font,
            &emoji_text,
            pen_x * scale,
            center_y,
            emoji_px,
            [emoji_rgb[0], emoji_rgb[1], emoji_rgb[2], 0.98 * alpha],
        );
    }
    pen_x += emoji_w + 4.0;
    canvas.draw_text_centered(
        font,
        &nick_text,
        pen_x * scale,
        center_y,
        text_px,
        [1.0, 1.0, 1.0, 0.94 * alpha],
    );
    pen_x += nick_w;

    if has_badge {
        pen_x += 5.0;
        let pulse = bubble.beat_age_secs < 0.22;
        let badge_rect = HudRect::new(
            pen_x * scale,
            center_y - (badge_h * 0.5) * scale,
            badge_w * scale,
            badge_h * scale,
        );
        let badge_fill = if pulse {
            [1.0, 0.62, 0.18, 0.98 * alpha]
        } else {
            [1.0, 0.46, 0.18, 0.96 * alpha]
        };
        canvas.fill_rounded_rect(badge_rect, badge_rect.height * 0.5, badge_fill);
        canvas.draw_text_centered(
            font,
            &badge_text,
            badge_rect.x + (badge_rect.width - badge_text_w * scale) * 0.5,
            center_y,
            badge_px,
            [1.0, 1.0, 1.0, 0.99 * alpha],
        );

        // 3 playful sparkle dots bursting upward on each combo beat!
        if bubble.beat_age_secs < 0.28 {
            let p = (bubble.beat_age_secs / 0.28).clamp(0.0, 1.0);
            let sp_alpha = (1.0 - p) * alpha;
            let anchor_x = badge_rect.x + badge_rect.width * 0.5;
            let anchor_y = badge_rect.y;
            let dots = [
                (-9.0, -7.0, 2.0, [1.0, 0.42, 0.62, sp_alpha]),
                (0.0, -10.0, 2.2, [1.0, 0.85, 0.24, sp_alpha]),
                (9.0, -6.5, 1.8, [0.42, 0.77, 0.96, sp_alpha]),
            ];
            for (dx, dy, r, color) in dots {
                canvas.fill_circle(
                    anchor_x + dx * p * scale,
                    anchor_y + dy * p * scale,
                    r * scale * (1.0 - 0.35 * p),
                    color,
                );
            }
        }
    }

    let origin_x_log = ((logical_w - canvas_w_log) * 0.5).max(0.0);
    let origin_y_log = (12.0 - sparkle_pad + y_offset).max(0.0);

    let _ = (tail_h, tail_half_w, cx);
    Some(RenderedPart {
        origin_x: origin_x_log * scale,
        origin_y: origin_y_log * scale,
        width: bmp_w,
        height: bmp_h,
        pixels: canvas.pixels,
        targets: Vec::new(),
    })
}

/// Renders `BongoCat-cnt v1.1.5`'s signature megaphone horn (`📢`) and swaying
/// rising full-color emoji fountain using exact `bubble-rise` piecewise keyframes.
fn render_fountain_and_horn(
    font: &HudFont,
    viewport: HudViewport,
    horn: Option<&HornView>,
    floating: &[FloatingEmojiView<'_>],
    logical_w: f32,
    logical_h: f32,
) -> Option<RenderedPart> {
    if horn.is_none() && floating.is_empty() {
        return None;
    }
    let scale = viewport.scale;
    let base_font = (logical_h * 0.22).clamp(16.0, 34.0);
    let glyph_h = base_font * 1.1;
    let anchor_bottom = (logical_h * 0.42).clamp(36.0, 58.0);
    let rise = (logical_h - anchor_bottom - glyph_h - 8.0).max(40.0);
    let horn_size = (base_font * 0.78).round().max(14.0);

    let area_w_log = (base_font + 44.0).min(logical_w).max(48.0);
    let bmp_w = (area_w_log * scale).ceil().max(1.0) as u32;
    let bmp_h = viewport.height;
    let mut canvas = MiniCanvas::new(bmp_w, bmp_h);

    if let Some(h) = horn {
        let a_in = (h.age_secs / 0.20).clamp(0.0, 1.0);
        let a_out = (h.ttl_remaining_secs / 0.30).clamp(0.0, 1.0);
        let alpha = a_in.min(a_out);
        if alpha > 0.01 {
            let pop_scale = 0.4 + 0.6 * a_in;
            let draw_px = (horn_size * pop_scale * scale).max(8.0);
            let horn_cx = (4.0 + horn_size * 0.5) * scale;
            let horn_cy = (logical_h - anchor_bottom + 6.0) * scale;
            if let Some((ew, eh, ergba)) = color_emoji_bitmap("📢", draw_px) {
                canvas.blit_premul_alpha(
                    (horn_cx - ew as f32 * 0.5).round() as i64,
                    (horn_cy - eh as f32 * 0.5).round() as i64,
                    ew,
                    eh,
                    &ergba,
                    alpha,
                );
            } else {
                let lw = font.measure_text("!", draw_px);
                canvas.draw_text_centered(
                    font,
                    "!",
                    horn_cx - lw * 0.5,
                    horn_cy,
                    draw_px,
                    [1.0, 0.78, 0.26, alpha],
                );
            }
        }
    }

    for item in floating {
        let t = (item.age_secs / 2.8).clamp(0.0, 1.0);
        if t >= 1.0 {
            continue;
        }
        let (opacity, x_sway, y_frac, em_scale) = sample_bubble_rise_keyframe(t);
        if opacity <= 0.01 {
            continue;
        }
        let draw_px = (base_font * em_scale * scale).max(8.0);
        let cx = (18.0 + x_sway * item.drift) * scale;
        let cy = (logical_h - anchor_bottom - rise * y_frac) * scale;

        if let Some((ew, eh, ergba)) = color_emoji_bitmap(item.emoji, draw_px) {
            canvas.blit_premul_alpha(
                (cx - ew as f32 * 0.5).round() as i64,
                (cy - eh as f32 * 0.5).round() as i64,
                ew,
                eh,
                &ergba,
                opacity,
            );
        } else {
            let label = sanitize_bubble_emoji(item.emoji, font);
            let rgb = emoji_tint(item.emoji);
            let lw = font.measure_text(&label, draw_px);
            canvas.draw_text_centered(
                font,
                &label,
                cx - lw * 0.5,
                cy,
                draw_px,
                [rgb[0], rgb[1], rgb[2], opacity],
            );
        }
    }

    Some(RenderedPart {
        origin_x: 0.0,
        origin_y: 0.0,
        width: bmp_w,
        height: bmp_h,
        pixels: canvas.pixels,
        targets: Vec::new(),
    })
}

/// Exact piecewise interpolation of `BongoCat-cnt v1.1.5`'s `@keyframes bubble-rise`.
/// Returns `(opacity, x_sway_px, y_rise_fraction, scale)`.
fn sample_bubble_rise_keyframe(t: f32) -> (f32, f32, f32, f32) {
    const KEYS: [(f32, f32, f32, f32, f32); 10] = [
        // (t, opacity, x_sway_px, y_rise_frac, scale)
        (0.00, 0.0, 0.0, 0.000, 0.35),
        (0.08, 1.0, 6.0, 0.075, 0.90),
        (0.16, 1.0, -4.0, 0.200, 1.00),
        (0.26, 1.0, 10.0, 0.350, 1.02),
        (0.38, 1.0, -8.0, 0.520, 1.00),
        (0.50, 1.0, 5.0, 0.700, 0.99),
        (0.62, 1.0, -12.0, 0.880, 0.98),
        (0.74, 1.0, 7.0, 0.930, 0.97),
        (0.86, 0.9, -5.0, 0.970, 0.96),
        (1.00, 0.0, 2.0, 1.000, 0.94),
    ];
    if t <= 0.0 {
        return (KEYS[0].1, KEYS[0].2, KEYS[0].3, KEYS[0].4);
    }
    for win in KEYS.windows(2) {
        let a = win[0];
        let b = win[1];
        if t <= b.0 {
            let u = (t - a.0) / (b.0 - a.0);
            return (
                a.1 + (b.1 - a.1) * u,
                a.2 + (b.2 - a.2) * u,
                a.3 + (b.3 - a.3) * u,
                a.4 + (b.4 - a.4) * u,
            );
        }
    }
    let last = KEYS[KEYS.len() - 1];
    (last.1, last.2, last.3, last.4)
}

fn sanitize_bubble_emoji(text: &str, font: &HudFont) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\u{fe0f}' {
            continue;
        }
        if font.has_glyph(ch) {
            out.push(ch);
            continue;
        }
        let fallback = match ch {
            '👍' => "赞",
            '❤' => "心",
            '😂' => "笑",
            '🔥' => "火",
            '🎉' => "庆",
            '🐱' => "喵",
            _ => continue,
        };
        out.push_str(fallback);
    }
    if out.is_empty() {
        "喵".to_owned()
    } else {
        out
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

struct MiniCanvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl MiniCanvas {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0u8; width as usize * height as usize * 4],
        }
    }

    fn blend(&mut self, x: i64, y: i64, color: [f32; 4]) {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return;
        }
        let alpha = color[3].clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return;
        }
        let idx = (y as usize * self.width as usize + x as usize) * 4;
        let inv = 1.0 - alpha;
        for c in 0..3 {
            let src = color[c].clamp(0.0, 1.0) * alpha;
            let dst = f32::from(self.pixels[idx + c]) / 255.0;
            self.pixels[idx + c] = ((src + dst * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        let dst_a = f32::from(self.pixels[idx + 3]) / 255.0;
        self.pixels[idx + 3] = ((alpha + dst_a * inv).clamp(0.0, 1.0) * 255.0).round() as u8;
    }

    fn blit_premul(&mut self, ox: i64, oy: i64, w: u32, h: u32, src: &[u8]) {
        self.blit_premul_alpha(ox, oy, w, h, src, 1.0);
    }

    fn blit_premul_alpha(
        &mut self,
        ox: i64,
        oy: i64,
        w: u32,
        h: u32,
        src: &[u8],
        alpha_mul: f32,
    ) {
        let mul = alpha_mul.clamp(0.0, 1.0);
        if mul <= 0.0 || src.len() < (w as usize).saturating_mul(h as usize).saturating_mul(4) {
            return;
        }
        for row in 0..h {
            let ty = oy + i64::from(row);
            if ty < 0 || ty >= i64::from(self.height) {
                continue;
            }
            for col in 0..w {
                let tx = ox + i64::from(col);
                if tx < 0 || tx >= i64::from(self.width) {
                    continue;
                }
                let si = (row as usize * w as usize + col as usize) * 4;
                let sa = (f32::from(src[si + 3]) / 255.0) * mul;
                if sa <= 0.0 {
                    continue;
                }
                let di = (ty as usize * self.width as usize + tx as usize) * 4;
                let inv = 1.0 - sa;
                for c in 0..4 {
                    let v = f32::from(src[si + c]) * mul + f32::from(self.pixels[di + c]) * inv;
                    self.pixels[di + c] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }

    fn fill_rounded_rect(&mut self, rect: HudRect, radius: f32, color: [f32; 4]) {
        let x0 = rect.x.floor() as i64;
        let y0 = rect.y.floor() as i64;
        let x1 = rect.right().ceil() as i64;
        let y1 = rect.bottom().ceil() as i64;
        for y in y0..y1 {
            for x in x0..x1 {
                let cov = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
                if cov > 0.0 {
                    let mut painted = color;
                    painted[3] *= cov;
                    self.blend(x, y, painted);
                }
            }
        }
    }

    fn stroke_rounded_rect(&mut self, rect: HudRect, radius: f32, color: [f32; 4], width: f32) {
        let inner = HudRect::new(
            rect.x + width,
            rect.y + width,
            (rect.width - width * 2.0).max(0.0),
            (rect.height - width * 2.0).max(0.0),
        );
        let x0 = rect.x.floor() as i64;
        let y0 = rect.y.floor() as i64;
        let x1 = rect.right().ceil() as i64;
        let y1 = rect.bottom().ceil() as i64;
        for y in y0..y1 {
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let outer = rounded_coverage(px, py, rect, radius);
                let hole = rounded_coverage(px, py, inner, (radius - width).max(0.0));
                let cov = (outer - hole).max(0.0);
                if cov > 0.0 {
                    let mut painted = color;
                    painted[3] *= cov;
                    self.blend(x, y, painted);
                }
            }
        }
    }

    fn stroke_rainbow_pill(&mut self, rect: HudRect, radius: f32, width: f32, alpha: f32) {
        let outer_rect = HudRect::new(
            rect.x - width * 0.5,
            rect.y - width * 0.5,
            rect.width + width,
            rect.height + width,
        );
        let inner_rect = HudRect::new(
            rect.x + width * 0.5,
            rect.y + width * 0.5,
            (rect.width - width).max(0.0),
            (rect.height - width).max(0.0),
        );
        let cx = rect.x + rect.width * 0.5;
        let cy = rect.y + rect.height * 0.5;
        let x0 = outer_rect.x.floor() as i64;
        let y0 = outer_rect.y.floor() as i64;
        let x1 = outer_rect.right().ceil() as i64;
        let y1 = outer_rect.bottom().ceil() as i64;
        for y in y0..y1 {
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let outer = rounded_coverage(px, py, outer_rect, radius + width * 0.5);
                let hole = rounded_coverage(px, py, inner_rect, (radius - width * 0.5).max(0.0));
                let cov = (outer - hole).max(0.0);
                if cov > 0.0 {
                    let angle = (py - cy).atan2(px - cx);
                    let t = (angle + std::f32::consts::PI) / (2.0 * std::f32::consts::PI);
                    let rgb = rainbow_color(t);
                    self.blend(x, y, [rgb[0], rgb[1], rgb[2], alpha * cov]);
                }
            }
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: [f32; 4]) {
        let x0 = (cx - radius - 1.0).floor() as i64;
        let y0 = (cy - radius - 1.0).floor() as i64;
        let x1 = (cx + radius + 1.0).ceil() as i64;
        let y1 = (cy + radius + 1.0).ceil() as i64;
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let mut painted = color;
                    painted[3] *= cov;
                    self.blend(x, y, painted);
                }
            }
        }
    }

    fn draw_text_centered(
        &mut self,
        font: &HudFont,
        text: &str,
        x: f32,
        center_y: f32,
        size: f32,
        color: [f32; 4],
    ) {
        let ascent = font.ascent(size);
        let baseline = center_y + ascent * 0.36;
        let mut pen = x;
        for ch in text.chars() {
            if !font.has_glyph(ch) {
                continue;
            }
            let (xmin, ymin, w, h, advance, bitmap) = font.rasterize_glyph(ch, size);
            if !bitmap.is_empty() && bitmap.len() >= w.saturating_mul(h) {
                for row in 0..h {
                    for col in 0..w {
                        let cov = f32::from(bitmap[row * w + col]) / 255.0;
                        if cov <= 0.0 {
                            continue;
                        }
                        let px = pen + xmin as f32 + col as f32;
                        let py = baseline - ymin as f32 - h as f32 + row as f32;
                        let mut painted = color;
                        painted[3] *= cov;
                        self.blend(px.round() as i64, py.round() as i64, painted);
                    }
                }
            }
            pen += advance;
        }
    }

    /// Crisp `11x8` mini keyboard outline + key dots (matches friend's pill icon).
    fn draw_keyboard_icon(&mut self, x: f32, center_y: f32, scale: f32, color: [f32; 4]) {
        let w = 11.0 * scale;
        let h = 7.6 * scale;
        let rect = HudRect::new(x, center_y - h * 0.5, w, h);
        self.stroke_rounded_rect(rect, 1.4 * scale, color, (0.95 * scale).max(1.0));
        let dot = (1.1 * scale).max(1.0);
        for row in [0.34_f32, 0.64] {
            for col in [0.24_f32, 0.50, 0.76] {
                let dr = HudRect::new(
                    rect.x + w * col - dot * 0.5,
                    rect.y + h * row - dot * 0.5,
                    dot,
                    dot,
                );
                self.fill_rounded_rect(dr, dot * 0.3, color);
            }
        }
    }

    /// Crisp `7.5x10.5` mini mouse outline + scroll wheel tick.
    fn draw_mouse_icon(&mut self, x: f32, center_y: f32, scale: f32, color: [f32; 4]) {
        let w = 7.2 * scale;
        let h = 10.2 * scale;
        let rect = HudRect::new(x, center_y - h * 0.5, w, h);
        self.stroke_rounded_rect(rect, w * 0.48, color, (0.95 * scale).max(1.0));
        let wheel_w = (1.1 * scale).max(1.0);
        let wheel_h = (2.4 * scale).max(1.5);
        self.fill_rounded_rect(
            HudRect::new(
                rect.x + (w - wheel_w) * 0.5,
                rect.y + 2.1 * scale,
                wheel_w,
                wheel_h,
            ),
            wheel_w * 0.5,
            color,
        );
    }

    /// Crisp `11.5x8` mini gamepad silhouette + D-pad/buttons.
    fn draw_gamepad_icon(&mut self, x: f32, center_y: f32, scale: f32, color: [f32; 4]) {
        let w = 11.5 * scale;
        let h = 7.6 * scale;
        let rect = HudRect::new(x, center_y - h * 0.5, w, h);
        self.stroke_rounded_rect(rect, h * 0.46, color, (0.95 * scale).max(1.0));
        self.fill_circle(rect.x + w * 0.30, rect.y + h * 0.52, 0.95 * scale, color);
        self.fill_circle(rect.x + w * 0.72, rect.y + h * 0.44, 0.75 * scale, color);
        self.fill_circle(rect.x + w * 0.64, rect.y + h * 0.62, 0.75 * scale, color);
    }

    /// Crisp `9x9` mini analog stick ring + center thumb dot.
    fn draw_stick_icon(&mut self, x: f32, center_y: f32, scale: f32, color: [f32; 4]) {
        let s = 8.4 * scale;
        let rect = HudRect::new(x, center_y - s * 0.5, s, s);
        self.stroke_rounded_rect(rect, s * 0.5, color, (0.95 * scale).max(1.0));
        self.fill_circle(rect.x + s * 0.5, rect.y + s * 0.5, 1.55 * scale, color);
    }

    /// Crisp `8.5x8.5` mini clock ring + two hands for active time.
    fn draw_clock_icon(&mut self, x: f32, center_y: f32, scale: f32, color: [f32; 4]) {
        let s = 8.2 * scale;
        let rect = HudRect::new(x, center_y - s * 0.5, s, s);
        self.stroke_rounded_rect(rect, s * 0.5, color, (0.9 * scale).max(1.0));
        let cx = rect.x + s * 0.5;
        let cy = rect.y + s * 0.5;
        let t = (0.9 * scale).max(1.0);
        self.fill_rounded_rect(HudRect::new(cx - t * 0.5, cy - 2.3 * scale, t, 2.5 * scale), t * 0.5, color);
        self.fill_rounded_rect(HudRect::new(cx - t * 0.3, cy - t * 0.5, 2.2 * scale, t), t * 0.5, color);
    }
}

fn color_emoji_bitmap(emoji: &str, size_px: f32) -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(target_os = "windows")]
    {
        bongocat_platform::rasterize_color_emoji(emoji, size_px)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (emoji, size_px);
        None
    }
}

fn emoji_tint(emoji: &str) -> [f32; 3] {
    for (candidate, rgb) in PICKER_EMOJIS {
        if emoji.contains(candidate) {
            return rgb;
        }
    }
    [0.95, 0.58, 0.18]
}

fn rounded_coverage(px: f32, py: f32, rect: HudRect, radius: f32) -> f32 {
    if px < rect.x || py < rect.y || px >= rect.right() || py >= rect.bottom() {
        return 0.0;
    }
    let radius = radius.min(rect.width * 0.5).min(rect.height * 0.5).max(0.0);
    if radius <= 0.0 {
        return 1.0;
    }
    let corners = [
        (rect.x + radius, rect.y + radius, -1.0, -1.0),
        (rect.right() - radius, rect.y + radius, 1.0, -1.0),
        (rect.x + radius, rect.bottom() - radius, -1.0, 1.0),
        (rect.right() - radius, rect.bottom() - radius, 1.0, 1.0),
    ];
    for (cx, cy, sx, sy) in corners {
        let in_x = if sx < 0.0 { px < cx } else { px > cx };
        let in_y = if sy < 0.0 { py < cy } else { py > cy };
        if in_x && in_y {
            let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            return (radius + 0.5 - dist).clamp(0.0, 1.0);
        }
    }
    1.0
}

fn rainbow_color(t: f32) -> [f32; 3] {
    const STOPS: [[f32; 3]; 6] = [
        [1.0, 0.42, 0.62], // #ff6b9d
        [0.77, 0.44, 0.96], // #c471f5
        [0.42, 0.77, 0.96], // #6bc5f5
        [0.36, 0.90, 0.69], // #5ce6b0
        [1.0, 0.85, 0.24], // #ffd93d
        [1.0, 0.42, 0.62], // wrap
    ];
    let scaled = t.clamp(0.0, 1.0) * 5.0;
    let idx = (scaled.floor() as usize).min(4);
    let frac = scaled - idx as f32;
    [
        STOPS[idx][0] + (STOPS[idx + 1][0] - STOPS[idx][0]) * frac,
        STOPS[idx][1] + (STOPS[idx + 1][1] - STOPS[idx][1]) * frac,
        STOPS[idx][2] + (STOPS[idx + 1][2] - STOPS[idx][2]) * frac,
    ]
}
