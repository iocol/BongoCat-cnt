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
const BUBBLE_EMOJI_SIZE: f32 = 13.0;
const BUBBLE_TEXT_SIZE: f32 = 10.5;
const BUBBLE_BADGE_SIZE: f32 = 9.5;
const CARD_SHUFFLE_ENTER_SECS: f32 = 0.38;
const CARD_SHUFFLE_EXIT_SECS: f32 = 0.42;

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

pub(crate) struct CntHudScene<'a> {
    pub(crate) summary: &'a StatsSummary,
    pub(crate) peers: &'a [PeerInfo],
    pub(crate) is_gamepad: bool,
    pub(crate) details_open: bool,
    pub(crate) details_page: u8,
    pub(crate) emoji_bar_peer: Option<&'a str>,
    pub(crate) bubble: Option<CntHudBubble<'a>>,
    pub(crate) floating_emojis: &'a [FloatingEmojiView<'a>],
}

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

    if show_pill || scene.bubble.is_some() {
        // Match `1.1.5` layout: pill ALWAYS sits above the buddy/details card!
        // For bottom corners with details open, lift the pill so the card sits flush at bottom:4px.
        let details_gap = 3.0_f32;
        let details_h_estimate = if show_pill && scene.details_open {
            let is_buddies = scene.details_page % 2 == 1;
            let online_n = scene.peers.iter().filter(|p| p.online).count().min(3);
            if is_buddies && online_n > 0 {
                online_n as f32 * 31.0 + (online_n.saturating_sub(1)) as f32 * 3.0
            } else {
                let rows_count = if is_buddies { 1 } else { 3 };
                5.0 * 2.0 + rows_count as f32 * 14.5 + 4.0 + 17.0
            }
        } else {
            0.0
        };
        let bottom_offset = if show_pill && scene.details_open {
            details_h_estimate + details_gap
        } else {
            0.0
        };
        let (pill_parts, pill_rect) = render_pill_deck(
            font,
            viewport,
            plugin_id,
            scene.summary,
            scene.is_gamepad,
            online_count,
            show_pill,
            scene.bubble.as_ref(),
            logical_w,
            logical_h,
            bottom_offset,
        );
        if show_pill
            && scene.details_open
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
        parts.extend(pill_parts);
    }

    if let Some(fountain_part) =
        render_fountain(font, viewport, scene.floating_emojis, logical_w, logical_h)
    {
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
fn render_pill_deck(
    font: &HudFont,
    viewport: HudViewport,
    plugin_id: &str,
    summary: &StatsSummary,
    is_gamepad: bool,
    online_count: usize,
    show_pill: bool,
    bubble: Option<&CntHudBubble<'_>>,
    logical_w: f32,
    logical_h: f32,
    bottom_offset: f32,
) -> (Vec<RenderedPart>, HudRect) {
    let scale = viewport.scale;
    let (mut stats_part, stats_rect) = render_pill(
        font,
        viewport,
        plugin_id,
        summary,
        is_gamepad,
        online_count,
        logical_w,
        logical_h,
        bottom_offset,
    );

    let Some(bubble) = bubble else {
        return (if show_pill { vec![stats_part] } else { Vec::new() }, stats_rect);
    };

    let (mut react_part, react_rect) = render_reaction_pill(
        font,
        viewport,
        plugin_id,
        summary,
        bubble,
        logical_w,
        logical_h,
        bottom_offset,
    );

    // Stacked 2-card shuffle ("叠卡抽换"):
    // Enter: stats card lifts/shrinks/dims behind while reaction card shuffles to front.
    // Hold:  reaction card stays solidly in front (no re-flip on combo increment).
    // Exit:  reaction card lifts/shrinks/fades behind while stats card draws back to front.
    #[derive(Clone, Copy)]
    struct CardPose {
        dx: f32,
        dy: f32,
        scale: f32,
        alpha: f32,
    }

    let (stats_pose, react_pose, react_on_top) = if bubble.age_secs < CARD_SHUFFLE_ENTER_SECS {
        let p = (bubble.age_secs / CARD_SHUFFLE_ENTER_SECS).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - p).powi(3);
        let arc = (p * std::f32::consts::PI).sin();
        let stats_p = CardPose {
            dx: 3.5 * arc + 2.5 * ease,
            dy: -8.5 * arc - 3.5 * ease,
            scale: 1.0 - 0.10 * ease,
            alpha: 1.0 - 0.56 * ease,
        };
        let react_p = CardPose {
            dx: -2.0 * (1.0 - ease),
            dy: 5.5 * (1.0 - ease) - 2.0 * arc,
            scale: 0.90 + 0.10 * ease,
            alpha: (0.28 + 0.72 * ease).clamp(0.0, 1.0),
        };
        (stats_p, react_p, p >= 0.5)
    } else if bubble.ttl_remaining_secs < CARD_SHUFFLE_EXIT_SECS {
        let q = (1.0 - bubble.ttl_remaining_secs / CARD_SHUFFLE_EXIT_SECS).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - q).powi(3);
        let arc = (q * std::f32::consts::PI).sin();
        let react_p = CardPose {
            dx: 3.5 * arc,
            dy: -8.5 * arc - 3.0 * ease,
            scale: 1.0 - 0.12 * ease,
            alpha: (1.0 - ease).clamp(0.0, 1.0),
        };
        let stats_p = CardPose {
            dx: 2.5 * (1.0 - ease),
            dy: -3.5 * (1.0 - ease) + 2.5 * arc,
            scale: 0.90 + 0.10 * ease,
            alpha: (0.44 + 0.56 * ease).clamp(0.0, 1.0),
        };
        (stats_p, react_p, q < 0.5)
    } else {
        (
            CardPose {
                dx: 2.5,
                dy: -3.5,
                scale: 0.90,
                alpha: 0.44,
            },
            CardPose {
                dx: 0.0,
                dy: 0.0,
                scale: 1.0,
                alpha: 1.0,
            },
            true,
        )
    };

    let apply_pose = |part: &mut RenderedPart, pose: CardPose| {
        if pose.alpha < 0.999 {
            for px in part.pixels.chunks_exact_mut(4) {
                for ch in px.iter_mut() {
                    *ch = (f32::from(*ch) * pose.alpha).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        if (pose.scale - 1.0).abs() > 0.005 {
            let new_w = ((part.width as f32) * pose.scale).round().max(1.0) as u32;
            let new_h = ((part.height as f32) * pose.scale).round().max(1.0) as u32;
            let scaled = resample_premul_bilinear(&part.pixels, part.width, part.height, new_w, new_h);
            let old_w = part.width as f32;
            let old_h = part.height as f32;
            part.origin_x += (old_w - new_w as f32) * 0.5;
            part.origin_y += (old_h - new_h as f32) * 0.5;
            part.width = new_w;
            part.height = new_h;
            part.pixels = scaled;
        }
        part.origin_x += pose.dx * scale;
        part.origin_y += pose.dy * scale;
    };

    let mut out = Vec::with_capacity(2);
    if !show_pill {
        // User hid the stats pill: show only the reaction card emerging/retracting.
        react_part.targets.clear();
        apply_pose(&mut react_part, react_pose);
        if react_pose.alpha > 0.01 {
            out.push(react_part);
        }
        return (out, stats_rect);
    }

    if react_on_top {
        stats_part.targets.clear();
        apply_pose(&mut stats_part, stats_pose);
        apply_pose(&mut react_part, react_pose);
        if stats_pose.alpha > 0.01 {
            out.push(stats_part);
        }
        if react_pose.alpha > 0.01 {
            out.push(react_part);
        }
        (out, HudRect::new(stats_rect.x, stats_rect.y, stats_rect.width.max(react_rect.width), stats_rect.height))
    } else {
        react_part.targets.clear();
        apply_pose(&mut react_part, react_pose);
        apply_pose(&mut stats_part, stats_pose);
        if react_pose.alpha > 0.01 {
            out.push(react_part);
        }
        if stats_pose.alpha > 0.01 {
            out.push(stats_part);
        }
        (out, stats_rect)
    }
}

fn resample_premul_bilinear(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut dst = vec![0u8; dw as usize * dh as usize * 4];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return dst;
    }
    let sx_ratio = sw as f32 / dw as f32;
    let sy_ratio = sh as f32 / dh as f32;
    for y in 0..dh {
        let sy = ((y as f32 + 0.5) * sy_ratio - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        for x in 0..dw {
            let sx = ((x as f32 + 0.5) * sx_ratio - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;
            let i00 = ((y0 * sw + x0) * 4) as usize;
            let i10 = ((y0 * sw + x1) * 4) as usize;
            let i01 = ((y1 * sw + x0) * 4) as usize;
            let i11 = ((y1 * sw + x1) * 4) as usize;
            let di = ((y * dw + x) * 4) as usize;
            for c in 0..4 {
                let top = f32::from(src[i00 + c]) * (1.0 - fx) + f32::from(src[i10 + c]) * fx;
                let bot = f32::from(src[i01 + c]) * (1.0 - fx) + f32::from(src[i11 + c]) * fx;
                dst[di + c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    dst
}

#[allow(clippy::too_many_arguments)]
fn render_reaction_pill(
    font: &HudFont,
    viewport: HudViewport,
    plugin_id: &str,
    summary: &StatsSummary,
    bubble: &CntHudBubble<'_>,
    logical_w: f32,
    logical_h: f32,
    bottom_offset: f32,
) -> (RenderedPart, HudRect) {
    let scale = viewport.scale;
    let color_emoji = color_emoji_bitmap(bubble.emoji, 13.5 * scale);
    let emoji_text = sanitize_bubble_emoji(bubble.emoji, font);
    let nick_text = truncate_chars(bubble.nickname, 8);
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
    let badge_w = if has_badge { badge_text_w + 8.0 } else { 0.0 };
    let badge_h = 13.0;

    let pad_x = 6.5;
    let pill_h = 18.5;
    let inner_w = emoji_w + 3.5 + nick_w + if has_badge { 4.5 + badge_w } else { 0.0 };
    let pill_w = (inner_w + pad_x * 2.0)
        .max(54.0)
        .min((logical_w - 8.0).max(54.0));

    let pos = summary.display.position.as_str();
    let x = match pos {
        "top-right" | "bottom-right" => (logical_w - pill_w - CORNER_MARGIN).max(2.0),
        _ => CORNER_MARGIN,
    };
    let y = match pos {
        "top-left" | "top-right" => CORNER_MARGIN,
        _ => (logical_h - pill_h - CORNER_MARGIN - bottom_offset).max(2.0),
    };

    let border_pad = 2.0;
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
    canvas.fill_rounded_rect(pill_rect, radius, [0.06, 0.07, 0.09, 0.80]);
    canvas.stroke_rainbow_pill(pill_rect, radius, (1.4 * scale).max(1.0), 0.94);

    let beat_t = (bubble.beat_age_secs / 0.24).clamp(0.0, 1.0);
    let emoji_hop = if bubble.beat_age_secs < 0.24 {
        -2.2 * (std::f32::consts::PI * beat_t).sin()
    } else {
        0.0
    };
    let center_y = (border_pad + pill_h * 0.5) * scale;
    let mut pen_x = border_pad + pad_x;

    if let Some((ew, eh, ergba)) = color_emoji {
        let oy = (center_y + emoji_hop * scale - eh as f32 * 0.5).round() as i64;
        canvas.blit_premul_alpha((pen_x * scale).round() as i64, oy, ew, eh, &ergba, 1.0);
    } else {
        let rgb = emoji_tint(bubble.emoji);
        canvas.draw_text_centered(
            font,
            &emoji_text,
            pen_x * scale,
            center_y + emoji_hop * scale,
            emoji_px,
            [rgb[0], rgb[1], rgb[2], 0.98],
        );
    }
    pen_x += emoji_w + 3.5;

    canvas.draw_text_centered(
        font,
        &nick_text,
        pen_x * scale,
        center_y,
        text_px,
        [1.0, 1.0, 1.0, 0.96],
    );
    pen_x += nick_w;

    if has_badge {
        pen_x += 4.5;
        let pulse = bubble.beat_age_secs < 0.22;
        let bh = badge_h * scale;
        let badge_rect = HudRect::new(pen_x * scale, center_y - bh * 0.5, badge_w * scale, bh);
        let badge_fill = if pulse {
            [1.0, 0.64, 0.20, 0.99]
        } else {
            [1.0, 0.46, 0.18, 0.96]
        };
        canvas.fill_rounded_rect(badge_rect, bh * 0.5, badge_fill);
        canvas.draw_text_centered(
            font,
            &badge_text,
            badge_rect.x + (badge_rect.width - badge_text_w * scale) * 0.5,
            center_y,
            badge_px,
            [1.0, 1.0, 1.0, 0.99],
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
fn render_pill(
    font: &HudFont,
    viewport: HudViewport,
    plugin_id: &str,
    summary: &StatsSummary,
    is_gamepad: bool,
    online_count: usize,
    logical_w: f32,
    logical_h: f32,
    bottom_offset: f32,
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
        _ => (logical_h - pill_h - CORNER_MARGIN - bottom_offset).max(2.0),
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
        // Match friend's `1.1.5` layout: sleek 2-line medal buddy cards directly BELOW the pill.
        // The emoji tray itself renders in its own native layered window directly below the cat!
        let card_row_h = 31.0;
        let row_gap = 3.0;
        let card_w = 138.0_f32.min((logical_w - 8.0).max(96.0));
        let cards_h =
            online.len() as f32 * card_row_h + (online.len().saturating_sub(1)) as f32 * row_gap;

        let total_w = card_w;
        let total_h = cards_h;

        let pos = scene.summary.display.position.as_str();
        let x = match pos {
            "top-right" | "bottom-right" => (pill_rect.right() - total_w).max(CORNER_MARGIN),
            _ => pill_rect
                .x
                .min((logical_w - total_w - CORNER_MARGIN).max(CORNER_MARGIN)),
        };
        let y = (pill_rect.bottom() + 3.0).min((logical_h - total_h - CORNER_MARGIN).max(4.0));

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

        for (idx, peer) in online.iter().enumerate() {
            let cy_top = idx as f32 * (card_row_h + row_gap);
            let is_selected = scene.emoji_bar_peer == Some(peer.client_id.as_str());
            let r = HudRect::new(0.0, cy_top * scale, card_w * scale, card_row_h * scale);
            let fill_color = if is_selected {
                [0.22, 0.17, 0.07, 0.86]
            } else {
                [0.10, 0.11, 0.14, 0.72]
            };
            canvas.fill_rounded_rect(r, 8.0 * scale, fill_color);
            let (border_color, border_w) = if is_selected {
                ([1.0, 0.80, 0.28, 0.96], (1.6 * scale).max(1.5))
            } else {
                ([1.0, 1.0, 1.0, 0.16], scale)
            };
            canvas.stroke_rounded_rect(r, 8.0 * scale, border_color, border_w);

            // Line 1: Medal badge + nickname + clock icon + active time
            let line1_y = (cy_top + 9.5) * scale;
            let medal_cx = 11.5 * scale;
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
            canvas.draw_text_centered(font, &name, 19.5 * scale, line1_y, 9.5 * scale, gold_text);

            let time_text = format_time(peer.today.active_sec);
            let tw = font.measure_text(&time_text, 9.0 * scale);
            let time_x = (card_w - 7.5) * scale - tw;
            canvas.draw_text_centered(font, &time_text, time_x, line1_y, 9.0 * scale, white_text);
            canvas.draw_clock_icon(time_x - 10.5 * scale, line1_y, scale, muted_icon);

            // Line 2: Mini keyboard icon + keys + mini mouse icon + clicks
            let line2_y = (cy_top + 22.0) * scale;
            let mut pen_x = 8.0;
            canvas.draw_keyboard_icon(pen_x * scale, line2_y, scale * 0.9, muted_icon);
            pen_x += 12.5;
            let k_text = format_number(peer.today.key_presses);
            canvas.draw_text_centered(font, &k_text, pen_x * scale, line2_y, 9.5 * scale, white_text);
            pen_x += font.measure_text(&k_text, 9.5 * scale) / scale + 8.0;
            canvas.draw_mouse_icon(pen_x * scale, line2_y, scale * 0.85, muted_icon);
            pen_x += 8.8;
            let m_text = format_number(peer.today.mouse_clicks);
            canvas.draw_text_centered(font, &m_text, pen_x * scale, line2_y, 9.5 * scale, white_text);

            if is_selected {
                let badge_w = 15.0 * scale;
                let badge_h = 11.5 * scale;
                let bx = (card_w - 6.0) * scale - badge_w;
                let by = line2_y - badge_h * 0.5;
                canvas.fill_rounded_rect(
                    HudRect::new(bx, by, badge_w, badge_h),
                    4.0 * scale,
                    [1.0, 0.78, 0.24, 0.95],
                );
                let bw = font.measure_text("发", 8.0 * scale);
                canvas.draw_text_centered(
                    font,
                    "发",
                    bx + (badge_w - bw) * 0.5,
                    line2_y,
                    8.0 * scale,
                    [0.12, 0.10, 0.06, 0.98],
                );
            }

            targets.push(HudTarget {
                plugin: plugin_id.to_owned(),
                id: format!("peer_select:{}", peer.client_id),
                rect: HudRect::new(x * scale, (y + cy_top) * scale, card_w * scale, card_row_h * scale),
            });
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
    let y = (pill_rect.bottom() + 3.0).min((logical_h - card_h - CORNER_MARGIN).max(4.0));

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

/// Renders `BongoCat-cnt v1.1.5`'s swaying rising full-color emoji fountain using
/// exact `bubble-rise` piecewise keyframes (megaphone horn removed per request).
fn render_fountain(
    font: &HudFont,
    viewport: HudViewport,
    floating: &[FloatingEmojiView<'_>],
    logical_w: f32,
    logical_h: f32,
) -> Option<RenderedPart> {
    if floating.is_empty() {
        return None;
    }
    let scale = viewport.scale;
    let base_font = (logical_h * 0.22).clamp(16.0, 34.0);
    let glyph_h = base_font * 1.1;
    let anchor_bottom = (logical_h * 0.42).clamp(36.0, 58.0);
    let rise = (logical_h - anchor_bottom - glyph_h - 8.0).max(40.0);
    let max_sway = 12.0_f32;
    let edge_pad = 4.0_f32;
    let base_cx = (base_font * 0.62 + max_sway + edge_pad).min((logical_w * 0.42).max(28.0));

    let area_w_log = (base_cx + max_sway + base_font * 0.65 + edge_pad)
        .min(logical_w)
        .max(64.0);
    let bmp_w = (area_w_log * scale).ceil().max(1.0) as u32;
    let bmp_h = viewport.height;
    let mut canvas = MiniCanvas::new(bmp_w, bmp_h);
    let pad_px = 2.0 * scale;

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
        let cx = (base_cx + x_sway * item.drift) * scale;
        let cy = (logical_h - anchor_bottom - rise * y_frac) * scale;

        if let Some((ew, eh, ergba)) = color_emoji_bitmap(item.emoji, draw_px) {
            let max_ox = (bmp_w as f32 - ew as f32 - pad_px).max(pad_px);
            let ox = (cx - ew as f32 * 0.5).clamp(pad_px, max_ox);
            canvas.blit_premul_alpha(
                ox.round() as i64,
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
            let max_ox = (bmp_w as f32 - lw - pad_px).max(pad_px);
            let ox = (cx - lw * 0.5).clamp(pad_px, max_ox);
            canvas.draw_text_centered(
                font,
                &label,
                ox,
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
        let baseline = (center_y + ascent * 0.36).round();
        let is_light_ink = (color[0] * 0.299 + color[1] * 0.587 + color[2] * 0.114) > 0.45;
        let mut glyphs = Vec::with_capacity(text.len());
        let mut pen = x;
        for ch in text.chars() {
            if !font.has_glyph(ch) {
                continue;
            }
            let (xmin, ymin, w, h, advance, bitmap) = font.rasterize_glyph(ch, size);
            if !bitmap.is_empty() && bitmap.len() >= w.saturating_mul(h) {
                let gx = (pen + xmin as f32).round() as i64;
                let gy = (baseline - ymin as f32 - h as f32).round() as i64;
                glyphs.push((gx, gy, w, h, bitmap));
            }
            pen += advance;
        }
        if is_light_ink {
            for &(gx, gy, w, h, ref bitmap) in &glyphs {
                for row in 0..h {
                    for col in 0..w {
                        let cov = f32::from(bitmap[row * w + col]) / 255.0;
                        if cov <= 0.0 {
                            continue;
                        }
                        self.blend(
                            gx + col as i64,
                            gy + row as i64 + 1,
                            [0.0, 0.0, 0.0, 0.34 * color[3] * cov],
                        );
                    }
                }
            }
        }
        for &(gx, gy, w, h, ref bitmap) in &glyphs {
            for row in 0..h {
                for col in 0..w {
                    let cov = f32::from(bitmap[row * w + col]) / 255.0;
                    if cov <= 0.0 {
                        continue;
                    }
                    let mut painted = color;
                    painted[3] *= cov;
                    self.blend(gx + col as i64, gy + row as i64, painted);
                }
            }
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
