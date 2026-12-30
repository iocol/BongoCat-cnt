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
const PILL_HEIGHT_BASE: f32 = 18.5;
const PILL_FONT_SIZE: f32 = 10.5;
const DETAIL_FONT_SIZE: f32 = 9.5;
const BUBBLE_EMOJI_SIZE: f32 = 13.0;
const BUBBLE_TEXT_SIZE: f32 = 10.5;
const BUBBLE_BADGE_SIZE: f32 = 9.5;
const CARD_SHUFFLE_ENTER_SECS: f32 = 0.38;
const CARD_SHUFFLE_EXIT_SECS: f32 = 0.42;

/// Scales the pill, details panel, and emoji tray proportionally to the cat window size.
///
/// Uses geometric mean of width/height ratios so square custom models stay legible
/// while matching the standard 280x168 reference exactly.
pub(crate) fn hud_ui_scale(logical_w: f32, logical_h: f32) -> f32 {
    let sx = (logical_w / 280.0).max(0.01);
    let sy = (logical_h / 168.0).max(0.01);
    let area_s = (sx * sy).sqrt();
    area_s.min(sx * 1.22).min(sy * 1.22).clamp(0.48, 1.25)
}

/// Computes final HUD/tray scale applying the user's follow-pet toggle and percentage.
pub(crate) fn effective_hud_ui_scale(
    logical_w: f32,
    logical_h: f32,
    display: &bongocat_cnt::StatsDisplay,
) -> f32 {
    let pct = display.scale_percent.clamp(
        bongocat_cnt::MIN_PILL_SCALE_PERCENT,
        bongocat_cnt::MAX_PILL_SCALE_PERCENT,
    );
    let factor = f32::from(pct) / 100.0;
    let raw = if display.follow_pet_scale {
        hud_ui_scale(logical_w, logical_h) * factor
    } else {
        factor
    };
    raw.clamp(0.45, 2.0)
}

#[derive(Clone, Copy, Debug)]
struct DetailsLayout {
    margin: f32,
    gap: f32,
    pad_x: f32,
    pad_y: f32,
    tab_bar_h: f32,
    tab_gap: f32,
    width: f32,
    height: f32,
    visible_peers: usize,
    online_total: usize,
    peer_row_h: f32,
    peer_gap: f32,
}

#[derive(Clone, Copy, Debug)]
struct MorphDetailsLayout {
    current: DetailsLayout,
    today: Option<DetailsLayout>,
    buddies: Option<DetailsLayout>,
    morph_t: f32,
}

fn compute_details_layout_for_page(
    scene: &CntHudScene<'_>,
    logical_w: f32,
    logical_h: f32,
    ui_s: f32,
    is_buddies: bool,
) -> Option<DetailsLayout> {
    if !scene.summary.display.visible || scene.details_anim <= 0.01 {
        return None;
    }
    let margin = (CORNER_MARGIN * ui_s).max(2.0);
    let gap = (3.0 * ui_s).max(2.0);
    let pill_h = PILL_HEIGHT_BASE * ui_s;
    let max_details_h = (logical_h - margin * 2.0 - pill_h - gap).max(0.0);
    let pad_x = 7.5 * ui_s;
    let pad_y = 5.0 * ui_s;
    let tab_bar_h = 14.5 * ui_s;
    let tab_gap = 3.5 * ui_s;
    let header_h = tab_bar_h + tab_gap;
    let max_w = (logical_w - margin * 2.0).max(60.0 * ui_s);
    let online_all = scene.peers.iter().filter(|p| p.online).count();
    let visible_cap = online_all.min(3);

    if is_buddies {
        let peer_row_h = 24.5 * ui_s;
        let peer_gap = 2.5 * ui_s;
        if visible_cap == 0 {
            let empty_h = pad_y * 2.0 + header_h + 13.0 * ui_s;
            if empty_h > max_details_h {
                return None;
            }
            return Some(DetailsLayout {
                margin,
                gap,
                pad_x,
                pad_y,
                tab_bar_h,
                tab_gap,
                width: (116.0 * ui_s).min(max_w),
                height: empty_h,
                visible_peers: 0,
                online_total: online_all,
                peer_row_h,
                peer_gap,
            });
        }
        let fit = ((max_details_h - pad_y * 2.0 - header_h + peer_gap) / (peer_row_h + peer_gap))
            .floor()
            .clamp(0.0, visible_cap as f32) as usize;
        if fit == 0 {
            return None;
        }
        let height =
            pad_y * 2.0 + header_h + fit as f32 * peer_row_h + (fit.saturating_sub(1)) as f32 * peer_gap;
        Some(DetailsLayout {
            margin,
            gap,
            pad_x,
            pad_y,
            tab_bar_h,
            tab_gap,
            width: (136.0 * ui_s).min(max_w),
            height,
            visible_peers: fit,
            online_total: online_all,
            peer_row_h,
            peer_gap,
        })
    } else {
        // Exact v1.1.5 Page 0 `.stats-detail` sections beneath the compact segmented tab bar.
        let title_h = 12.0 * ui_s;
        let row_h = 11.5 * ui_s;
        let section_gap = 3.0 * ui_s;
        let body_h = if scene.is_gamepad {
            title_h + row_h * 2.0 + section_gap + title_h + row_h
        } else {
            title_h + row_h + section_gap + title_h + row_h * 2.0
        };
        let height = pad_y * 2.0 + header_h + body_h;
        if height > max_details_h {
            return None;
        }
        Some(DetailsLayout {
            margin,
            gap,
            pad_x: 8.0 * ui_s,
            pad_y,
            tab_bar_h,
            tab_gap,
            width: (126.0 * ui_s).min(max_w),
            height,
            visible_peers: 0,
            online_total: online_all,
            peer_row_h: row_h,
            peer_gap: section_gap,
        })
    }
}

fn compute_morph_details_layout(
    scene: &CntHudScene<'_>,
    logical_w: f32,
    logical_h: f32,
    ui_s: f32,
) -> Option<MorphDetailsLayout> {
    let today = compute_details_layout_for_page(scene, logical_w, logical_h, ui_s, false);
    let buddies = compute_details_layout_for_page(scene, logical_w, logical_h, ui_s, true);
    let morph_t = scene.details_page_anim.clamp(0.0, 1.0);
    let current = match (today, buddies) {
        (Some(t), Some(b)) => DetailsLayout {
            margin: t.margin,
            gap: t.gap,
            pad_x: t.pad_x + (b.pad_x - t.pad_x) * morph_t,
            pad_y: t.pad_y,
            tab_bar_h: t.tab_bar_h,
            tab_gap: t.tab_gap,
            width: t.width + (b.width - t.width) * morph_t,
            height: t.height + (b.height - t.height) * morph_t,
            visible_peers: b.visible_peers,
            online_total: b.online_total,
            peer_row_h: if scene.details_page % 2 == 1 {
                b.peer_row_h
            } else {
                t.peer_row_h
            },
            peer_gap: if scene.details_page % 2 == 1 {
                b.peer_gap
            } else {
                t.peer_gap
            },
        },
        (Some(t), None) => t,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    Some(MorphDetailsLayout {
        current,
        today,
        buddies,
        morph_t,
    })
}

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
    pub(crate) details_page_anim: f32,
    pub(crate) buddy_scroll_offset: usize,
    pub(crate) details_anim: f32,
    pub(crate) emoji_bar_peer: Option<&'a str>,
    pub(crate) hovered_target: Option<&'a str>,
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
    let ui_s = effective_hud_ui_scale(logical_w, logical_h, &scene.summary.display);

    let mut parts: Vec<RenderedPart> = Vec::with_capacity(3);
    let show_pill = scene.summary.display.visible;
    let online_count = scene.peers.iter().filter(|p| p.online).count();

    if show_pill || scene.bubble.is_some() {
        let details_layout = compute_morph_details_layout(scene, logical_w, logical_h, ui_s);
        let details_anim = scene.details_anim.clamp(0.0, 1.0);
        let bottom_offset = details_layout
            .as_ref()
            .map_or(0.0, |morph| (morph.current.height + morph.current.gap) * details_anim);
        let pill_hovered = scene.hovered_target == Some("pill_toggle");
        let (pill_parts, pill_rect) = render_pill_deck(
            font,
            viewport,
            plugin_id,
            scene.summary,
            scene.is_gamepad,
            online_count,
            show_pill,
            pill_hovered,
            scene.bubble.as_ref(),
            logical_w,
            logical_h,
            ui_s,
            bottom_offset,
        );
        if let Some(layout) = details_layout
            && let Some(detail_part) = render_details(
                font,
                viewport,
                plugin_id,
                scene,
                pill_rect,
                logical_w,
                logical_h,
                ui_s,
                layout,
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
    pill_hovered: bool,
    bubble: Option<&CntHudBubble<'_>>,
    logical_w: f32,
    logical_h: f32,
    ui_s: f32,
    bottom_offset: f32,
) -> (Vec<RenderedPart>, HudRect) {
    let draw_scale = viewport.scale * ui_s;
    let (mut stats_part, stats_rect) = render_pill(
        font,
        viewport,
        plugin_id,
        summary,
        is_gamepad,
        online_count,
        pill_hovered,
        logical_w,
        logical_h,
        ui_s,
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
        pill_hovered,
        bubble,
        logical_w,
        logical_h,
        ui_s,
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
        part.origin_x += pose.dx * draw_scale;
        part.origin_y += pose.dy * draw_scale;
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
    pill_hovered: bool,
    bubble: &CntHudBubble<'_>,
    logical_w: f32,
    logical_h: f32,
    ui_s: f32,
    bottom_offset: f32,
) -> (RenderedPart, HudRect) {
    let scale = viewport.scale;
    let draw_scale = scale * ui_s;
    let margin = (CORNER_MARGIN * ui_s).max(2.0);
    let color_emoji = color_emoji_bitmap(bubble.emoji, 13.5 * draw_scale);
    let emoji_text = sanitize_bubble_emoji(bubble.emoji, font);
    let nick_text = truncate_chars(bubble.nickname, 8);
    let emoji_px = BUBBLE_EMOJI_SIZE * draw_scale;
    let text_px = BUBBLE_TEXT_SIZE * draw_scale;
    let badge_px = BUBBLE_BADGE_SIZE * draw_scale;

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
    let badge_w = if has_badge {
        badge_text_w + 8.0 * ui_s
    } else {
        0.0
    };
    let badge_h = 13.0 * ui_s;

    let pad_x = 6.5 * ui_s;
    let pill_h = PILL_HEIGHT_BASE * ui_s;
    let inner_w = emoji_w + 3.5 * ui_s + nick_w + if has_badge { 4.5 * ui_s + badge_w } else { 0.0 };
    let max_pill_w = (logical_w - margin * 2.0).max(36.0 * ui_s);
    let pill_w = (inner_w + pad_x * 2.0).max(50.0 * ui_s).min(max_pill_w);

    let pos = summary.display.position.as_str();
    let x = match pos {
        "top-right" | "bottom-right" => (logical_w - pill_w - margin).max(2.0),
        _ => margin,
    };
    let y = match pos {
        "top-left" | "top-right" => margin,
        _ => (logical_h - pill_h - margin - bottom_offset).max(margin),
    };

    let border_pad = 2.0 * ui_s;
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
    let fill = if pill_hovered {
        [0.14, 0.16, 0.20, 0.90]
    } else {
        [0.06, 0.07, 0.09, 0.80]
    };
    canvas.fill_rounded_rect(pill_rect, radius, fill);
    canvas.stroke_rainbow_pill(
        pill_rect,
        radius,
        ((if pill_hovered { 1.7 } else { 1.4 }) * draw_scale).max(1.0),
        if pill_hovered { 1.0 } else { 0.94 },
    );

    let beat_t = (bubble.beat_age_secs / 0.24).clamp(0.0, 1.0);
    let emoji_hop = if bubble.beat_age_secs < 0.24 {
        -2.2 * ui_s * (std::f32::consts::PI * beat_t).sin()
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
    pen_x += emoji_w + 3.5 * ui_s;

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
        pen_x += 4.5 * ui_s;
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
#[allow(clippy::too_many_arguments)]
fn render_pill(
    font: &HudFont,
    viewport: HudViewport,
    plugin_id: &str,
    summary: &StatsSummary,
    is_gamepad: bool,
    online_count: usize,
    pill_hovered: bool,
    logical_w: f32,
    logical_h: f32,
    ui_s: f32,
    bottom_offset: f32,
) -> (RenderedPart, HudRect) {
    let scale = viewport.scale;
    let draw_scale = scale * ui_s;
    let margin = (CORNER_MARGIN * ui_s).max(2.0);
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

    let font_px = PILL_FONT_SIZE * draw_scale;
    let left_icon_w = if is_gamepad { 11.5 * ui_s } else { 11.0 * ui_s };
    let right_icon_w = if is_gamepad { 9.0 * ui_s } else { 7.5 * ui_s };
    let left_text_w = font.measure_text(&left_text, font_px) / scale;
    let right_text_w = font.measure_text(&right_text, font_px) / scale;
    let online_dot_space = if online_count > 0 { 7.0 * ui_s } else { 0.0 };

    let pad_x = 6.5 * ui_s;
    let pill_h = PILL_HEIGHT_BASE * ui_s;
    let inner_gap = 2.5 * ui_s;
    let pair_gap = 6.0 * ui_s;
    let content_w = left_icon_w
        + inner_gap
        + left_text_w
        + pair_gap
        + right_icon_w
        + inner_gap
        + right_text_w
        + online_dot_space;
    let max_pill_w = (logical_w - margin * 2.0).max(36.0 * ui_s);
    let pill_w = (content_w + pad_x * 2.0).max(46.0 * ui_s).min(max_pill_w);

    let pos = summary.display.position.as_str();
    let x = match pos {
        "top-right" | "bottom-right" => (logical_w - pill_w - margin).max(2.0),
        _ => margin,
    };
    let y = match pos {
        "top-left" | "top-right" => margin,
        _ => (logical_h - pill_h - margin - bottom_offset).max(margin),
    };

    let border_pad = if online_count > 0 {
        2.0 * ui_s
    } else {
        1.0 * ui_s
    };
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

    // Smoky translucent fill matching friend's compact stat-pill, with clear hover feedback.
    canvas.fill_rounded_rect(
        pill_rect,
        radius,
        if pill_hovered {
            [0.16, 0.18, 0.22, 0.78]
        } else {
            [0.06, 0.07, 0.09, 0.56]
        },
    );
    if online_count > 0 {
        canvas.stroke_rainbow_pill(
            pill_rect,
            radius,
            ((if pill_hovered { 1.65 } else { 1.35 }) * draw_scale).max(1.0),
            if pill_hovered { 1.0 } else { 0.92 },
        );
    } else {
        canvas.stroke_rounded_rect(
            pill_rect,
            radius,
            if pill_hovered {
                [1.0, 1.0, 1.0, 0.52]
            } else {
                [1.0, 1.0, 1.0, 0.16]
            },
            ((if pill_hovered { 1.15 } else { 0.9 }) * draw_scale).max(1.0),
        );
    }

    let icon_color = [1.0, 1.0, 1.0, 0.88];
    let text_color = [1.0, 1.0, 1.0, 0.94];
    let mut pen_x = border_pad + pad_x;
    let center_y = border_pad + pill_h * 0.5;

    if is_gamepad {
        canvas.draw_gamepad_icon(pen_x * scale, center_y * scale, draw_scale, icon_color);
    } else {
        canvas.draw_keyboard_icon(pen_x * scale, center_y * scale, draw_scale, icon_color);
    }
    pen_x += left_icon_w + inner_gap;
    canvas.draw_text_centered(font, &left_text, pen_x * scale, center_y * scale, font_px, text_color);
    pen_x += left_text_w + pair_gap;

    if is_gamepad {
        canvas.draw_stick_icon(pen_x * scale, center_y * scale, draw_scale, icon_color);
    } else {
        canvas.draw_mouse_icon(pen_x * scale, center_y * scale, draw_scale, icon_color);
    }
    pen_x += right_icon_w + inner_gap;
    canvas.draw_text_centered(font, &right_text, pen_x * scale, center_y * scale, font_px, text_color);
    pen_x += right_text_w;

    if online_count > 0 {
        canvas.fill_circle(
            (pen_x + 4.5 * ui_s) * scale,
            center_y * scale,
            (2.1 * draw_scale).max(1.1),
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

#[allow(clippy::too_many_arguments)]
fn render_buddies_body(
    font: &HudFont,
    scale: f32,
    ui_s: f32,
    draw_scale: f32,
    plugin_id: &str,
    scene: &CntHudScene<'_>,
    layout: DetailsLayout,
    panel_x: f32,
    panel_y: f32,
    body_top_log: f32,
    emit_targets: bool,
) -> (MiniCanvas, Vec<HudTarget>) {
    let total_w = layout.width;
    let body_h_log = (layout.height - body_top_log - layout.pad_y).max(1.0);
    let bmp_w = (total_w * scale).ceil().max(1.0) as u32;
    let bmp_h = (body_h_log * scale).ceil().max(1.0) as u32;
    let mut canvas = MiniCanvas::new(bmp_w, bmp_h);
    let mut targets = Vec::new();

    let mut online: Vec<&PeerInfo> = scene.peers.iter().filter(|p| p.online).collect();
    online.sort_by(|a, b| {
        (b.today.key_presses + b.today.mouse_clicks)
            .cmp(&(a.today.key_presses + a.today.mouse_clicks))
            .then_with(|| a.client_id.cmp(&b.client_id))
    });

    let total_online = online.len();
    let has_scroll = total_online > layout.visible_peers && layout.visible_peers > 0;
    let max_scroll = total_online.saturating_sub(layout.visible_peers);
    let start = scene.buddy_scroll_offset.min(max_scroll);
    let visible_peers = if layout.visible_peers > 0 {
        &online[start..(start + layout.visible_peers).min(total_online)]
    } else {
        &[]
    };

    if visible_peers.is_empty() {
        let cy = (6.5 * ui_s) * scale;
        canvas.draw_text_centered(
            font,
            "暂无好友数据",
            layout.pad_x * scale,
            cy,
            DETAIL_FONT_SIZE * draw_scale,
            [1.0, 1.0, 1.0, 0.72],
        );
        return (canvas, targets);
    }

    let medal_colors: [[f32; 4]; 3] = [
        [0.96, 0.72, 0.19, 0.98], // gold
        [0.75, 0.78, 0.83, 0.98], // silver
        [0.80, 0.50, 0.29, 0.98], // bronze
    ];
    let other_rank_color = [0.38, 0.42, 0.50, 0.92];
    let amber_name = [1.0, 0.65, 0.31, 0.96];
    let hover_name = [1.0, 0.90, 0.56, 1.0];
    let active_name = [1.0, 0.94, 0.66, 1.0];
    let white_text = [1.0, 1.0, 1.0, 0.92];
    let muted_icon = [1.0, 1.0, 1.0, 0.80];
    let scrollbar_reserve = if has_scroll { 5.0 * ui_s } else { 0.0 };
    let right_edge_log = total_w - layout.pad_x - scrollbar_reserve;

    for (idx, peer) in visible_peers.iter().enumerate() {
        let rank_num = start + idx + 1;
        let row_top = idx as f32 * (layout.peer_row_h + layout.peer_gap);
        let target_id = format!("peer_select:{}", peer.client_id);
        let is_selected = scene.emoji_bar_peer == Some(peer.client_id.as_str());
        let is_hovered = scene.hovered_target == Some(target_id.as_str());
        let row_pad_x = (layout.pad_x - 3.5 * ui_s).max(2.0);
        let row_w = (total_w - row_pad_x * 2.0 - scrollbar_reserve).max(24.0 * ui_s);
        let hi_rect = HudRect::new(
            row_pad_x * scale,
            (row_top - 1.0 * ui_s).max(0.0) * scale,
            row_w * scale,
            (layout.peer_row_h + 1.5 * ui_s) * scale,
        );
        if is_selected {
            canvas.fill_rounded_rect(hi_rect, 5.0 * draw_scale, [1.0, 0.78, 0.25, 0.24]);
            canvas.stroke_rounded_rect(
                hi_rect,
                5.0 * draw_scale,
                [1.0, 0.84, 0.32, 0.94],
                (1.2 * draw_scale).max(1.0),
            );
            let accent_w = (2.8 * draw_scale).max(2.0);
            canvas.fill_rounded_rect(
                HudRect::new(
                    hi_rect.x + (1.0 * draw_scale),
                    hi_rect.y + 3.0 * draw_scale,
                    accent_w,
                    (hi_rect.height - 6.0 * draw_scale).max(2.0),
                ),
                accent_w * 0.5,
                [1.0, 0.84, 0.30, 1.0],
            );
        } else if is_hovered {
            canvas.fill_rounded_rect(hi_rect, 5.0 * draw_scale, [1.0, 1.0, 1.0, 0.16]);
            canvas.stroke_rounded_rect(
                hi_rect,
                5.0 * draw_scale,
                [1.0, 0.88, 0.52, 0.82],
                (1.1 * draw_scale).max(1.0),
            );
            let accent_w = (2.4 * draw_scale).max(2.0);
            canvas.fill_rounded_rect(
                HudRect::new(
                    hi_rect.x + (1.0 * draw_scale),
                    hi_rect.y + 3.5 * draw_scale,
                    accent_w,
                    (hi_rect.height - 7.0 * draw_scale).max(2.0),
                ),
                accent_w * 0.5,
                [1.0, 0.86, 0.45, 0.92],
            );
        }

        // Line 1: Medal/rank badge + amber nickname + clock icon + active time
        let line1_y = (row_top + 6.5 * ui_s) * scale;
        let medal_cx = (layout.pad_x + 5.0 * ui_s) * scale;
        let (badge_fill, badge_text_color) = if rank_num <= 3 {
            (medal_colors[rank_num - 1], [0.14, 0.12, 0.08, 0.98])
        } else {
            (other_rank_color, [1.0, 1.0, 1.0, 0.96])
        };
        canvas.fill_circle(medal_cx, line1_y, (4.8 * draw_scale).max(2.4), badge_fill);
        let rank = format!("{rank_num}");
        let rank_px = 7.0 * draw_scale;
        let rw = font.measure_text(&rank, rank_px);
        canvas.draw_text_centered(
            font,
            &rank,
            medal_cx - rw * 0.5,
            line1_y,
            rank_px,
            badge_text_color,
        );

        let name = truncate_chars(&peer.nickname, 6);
        let name_px = 9.8 * draw_scale;
        let name_x_log = layout.pad_x + 12.5 * ui_s;
        canvas.draw_text_centered(
            font,
            &name,
            name_x_log * scale,
            line1_y,
            name_px,
            if is_selected {
                active_name
            } else if is_hovered {
                hover_name
            } else {
                amber_name
            },
        );

        let time_text = format_time(peer.today.active_sec);
        let time_px = 8.8 * draw_scale;
        let tw_log = font.measure_text(&time_text, time_px) / scale;
        let time_x_log = right_edge_log - tw_log;
        let clock_x_log = time_x_log - 10.0 * ui_s;
        canvas.draw_text_centered(
            font,
            &time_text,
            time_x_log * scale,
            line1_y,
            time_px,
            white_text,
        );
        canvas.draw_clock_icon(clock_x_log * scale, line1_y, draw_scale * 0.92, muted_icon);

        // Line 2: Mini keyboard icon + keys + mini mouse icon + clicks (+ "发" / "表情" hint)
        let line2_y = (row_top + 18.0 * ui_s) * scale;
        let mut pen_x = layout.pad_x + 1.0 * ui_s;
        canvas.draw_keyboard_icon(pen_x * scale, line2_y, draw_scale * 0.86, muted_icon);
        pen_x += 12.0 * ui_s;
        let stat_px = 9.0 * draw_scale;
        let k_text = format_number(peer.today.key_presses);
        canvas.draw_text_centered(font, &k_text, pen_x * scale, line2_y, stat_px, white_text);
        pen_x += font.measure_text(&k_text, stat_px) / scale + 7.5 * ui_s;
        canvas.draw_mouse_icon(pen_x * scale, line2_y, draw_scale * 0.82, muted_icon);
        pen_x += 8.4 * ui_s;
        let m_text = format_number(peer.today.mouse_clicks);
        canvas.draw_text_centered(font, &m_text, pen_x * scale, line2_y, stat_px, white_text);

        if is_selected {
            let badge_w = 13.5 * draw_scale;
            let badge_h = 10.0 * draw_scale;
            let bx = right_edge_log * scale - badge_w;
            let by = line2_y - badge_h * 0.5;
            canvas.fill_rounded_rect(
                HudRect::new(bx, by, badge_w, badge_h),
                3.5 * draw_scale,
                [1.0, 0.78, 0.24, 0.96],
            );
            let f_px = 7.4 * draw_scale;
            let bw = font.measure_text("发", f_px);
            canvas.draw_text_centered(
                font,
                "发",
                bx + (badge_w - bw) * 0.5,
                line2_y,
                f_px,
                [0.12, 0.10, 0.06, 0.98],
            );
        } else if is_hovered {
            let badge_w = 21.0 * draw_scale;
            let badge_h = 10.0 * draw_scale;
            let bx = right_edge_log * scale - badge_w;
            let by = line2_y - badge_h * 0.5;
            canvas.fill_rounded_rect(
                HudRect::new(bx, by, badge_w, badge_h),
                3.5 * draw_scale,
                [1.0, 1.0, 1.0, 0.20],
            );
            let f_px = 7.0 * draw_scale;
            let bw = font.measure_text("表情", f_px);
            canvas.draw_text_centered(
                font,
                "表情",
                bx + (badge_w - bw) * 0.5,
                line2_y,
                f_px,
                [1.0, 0.96, 0.84, 0.98],
            );
        }

        if emit_targets {
            targets.push(HudTarget {
                plugin: plugin_id.to_owned(),
                id: target_id,
                rect: HudRect::new(
                    (panel_x + row_pad_x) * scale,
                    (panel_y + body_top_log + row_top) * scale,
                    row_w * scale,
                    layout.peer_row_h * scale,
                ),
            });
        }
    }

    if has_scroll {
        let track_w = (2.6 * draw_scale).max(2.0);
        let track_x = (total_w - 4.0 * ui_s) * scale - track_w * 0.5;
        let track_h = (layout.visible_peers as f32 * layout.peer_row_h
            + layout.visible_peers.saturating_sub(1) as f32 * layout.peer_gap)
            * scale;
        canvas.fill_rounded_rect(
            HudRect::new(track_x, 0.0, track_w, track_h),
            track_w * 0.5,
            [1.0, 1.0, 1.0, 0.14],
        );
        let thumb_h = (track_h * (layout.visible_peers as f32 / total_online as f32))
            .max(10.0 * draw_scale)
            .min(track_h);
        let progress = if max_scroll > 0 {
            start as f32 / max_scroll as f32
        } else {
            0.0
        };
        let thumb_y = (track_h - thumb_h) * progress;
        canvas.fill_rounded_rect(
            HudRect::new(track_x, thumb_y, track_w, thumb_h),
            track_w * 0.5,
            [1.0, 1.0, 1.0, 0.65],
        );
    }

    (canvas, targets)
}

#[allow(clippy::too_many_arguments)]
fn render_today_body(
    font: &HudFont,
    scale: f32,
    ui_s: f32,
    draw_scale: f32,
    scene: &CntHudScene<'_>,
    layout: DetailsLayout,
    body_top_log: f32,
) -> MiniCanvas {
    let total_w = layout.width;
    let body_h_log = (layout.height - body_top_log - layout.pad_y).max(1.0);
    let bmp_w = (total_w * scale).ceil().max(1.0) as u32;
    let bmp_h = (body_h_log * scale).ceil().max(1.0) as u32;
    let mut canvas = MiniCanvas::new(bmp_w, bmp_h);

    let title_px = 9.5 * draw_scale;
    let row_px = 9.0 * draw_scale;
    let title_color = [1.0, 1.0, 1.0, 0.56];
    let label_color = [1.0, 1.0, 1.0, 0.72];
    let value_color = [1.0, 1.0, 1.0, 0.94];
    let title_h = 12.0 * ui_s;
    let row_h = 11.5 * ui_s;
    let section_gap = 3.0 * ui_s;
    let mut cy_log = 0.0;

    if scene.is_gamepad {
        canvas.draw_gamepad_icon(
            layout.pad_x * scale,
            (cy_log + title_h * 0.5) * scale,
            draw_scale * 0.82,
            title_color,
        );
        canvas.draw_text_centered(
            font,
            "今日手柄",
            (layout.pad_x + 12.5 * ui_s) * scale,
            (cy_log + title_h * 0.5) * scale,
            title_px,
            title_color,
        );
        cy_log += title_h;
        for (label, value) in [
            ("按键", format_number(scene.summary.today_gamepad_presses)),
            ("摇杆", format_time(scene.summary.today_gamepad_stick_seconds)),
        ] {
            let mid = (cy_log + row_h * 0.5) * scale;
            canvas.draw_text_centered(font, label, (layout.pad_x + 3.0 * ui_s) * scale, mid, row_px, label_color);
            let vw = font.measure_text(&value, row_px);
            canvas.draw_text_centered(font, &value, (total_w - layout.pad_x) * scale - vw, mid, row_px, value_color);
            cy_log += row_h;
        }
        cy_log += section_gap;
        canvas.draw_text_centered(
            font,
            "上次记录",
            layout.pad_x * scale,
            (cy_log + title_h * 0.5) * scale,
            title_px,
            title_color,
        );
        cy_log += title_h;
        let mid = (cy_log + row_h * 0.5) * scale;
        canvas.draw_text_centered(font, "按键", (layout.pad_x + 3.0 * ui_s) * scale, mid, row_px, label_color);
        let value = format_number(scene.summary.last_gamepad_presses);
        let vw = font.measure_text(&value, row_px);
        canvas.draw_text_centered(font, &value, (total_w - layout.pad_x) * scale - vw, mid, row_px, value_color);
    } else {
        canvas.draw_clock_icon(
            layout.pad_x * scale,
            (cy_log + title_h * 0.5) * scale,
            draw_scale * 0.88,
            title_color,
        );
        canvas.draw_text_centered(
            font,
            "今日活跃",
            (layout.pad_x + 10.5 * ui_s) * scale,
            (cy_log + title_h * 0.5) * scale,
            title_px,
            title_color,
        );
        cy_log += title_h;
        let active_val = format_time(scene.summary.today_active_seconds);
        canvas.draw_text_centered(
            font,
            &active_val,
            (layout.pad_x + 4.0 * ui_s) * scale,
            (cy_log + row_h * 0.5) * scale,
            title_px,
            value_color,
        );
        cy_log += row_h + section_gap;

        canvas.draw_text_centered(
            font,
            "上次记录",
            layout.pad_x * scale,
            (cy_log + title_h * 0.5) * scale,
            title_px,
            title_color,
        );
        cy_log += title_h;
        for (label, value) in [
            ("按键", format_number(scene.summary.last_key_presses)),
            ("点击", format_number(scene.summary.last_mouse_clicks)),
        ] {
            let mid = (cy_log + row_h * 0.5) * scale;
            canvas.draw_text_centered(font, label, (layout.pad_x + 3.0 * ui_s) * scale, mid, row_px, label_color);
            let vw = font.measure_text(&value, row_px);
            canvas.draw_text_centered(font, &value, (total_w - layout.pad_x) * scale - vw, mid, row_px, value_color);
            cy_log += row_h;
        }
    }

    canvas
}

fn lerp_color(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

#[allow(clippy::too_many_arguments)]
fn render_details(
    font: &HudFont,
    viewport: HudViewport,
    plugin_id: &str,
    scene: &CntHudScene<'_>,
    pill_rect: HudRect,
    logical_w: f32,
    logical_h: f32,
    ui_s: f32,
    morph: MorphDetailsLayout,
) -> Option<RenderedPart> {
    let layout = morph.current;
    let morph_t = morph.morph_t;
    let scale = viewport.scale;
    let draw_scale = scale * ui_s;
    let total_w = layout.width;
    let total_h = layout.height;

    let pos = scene.summary.display.position.as_str();
    let x = match pos {
        "top-right" | "bottom-right" => (pill_rect.right() - total_w).max(layout.margin),
        _ => pill_rect
            .x
            .min((logical_w - total_w - layout.margin).max(layout.margin)),
    };
    // Strictly below the pill — NEVER clamp upward into `pill_rect`!
    let y = pill_rect.bottom() + layout.gap;
    if total_h <= 0.0 || y + 10.0 * ui_s > logical_h {
        return None;
    }

    let bmp_w = (total_w * scale).ceil().max(1.0) as u32;
    let bmp_h = (total_h * scale).ceil().max(1.0) as u32;
    let mut canvas = MiniCanvas::new(bmp_w, bmp_h);
    let container_rect = HudRect::new(0.0, 0.0, bmp_w as f32, bmp_h as f32);
    let radius = 8.0 * draw_scale;
    canvas.fill_rounded_rect(container_rect, radius, [0.06, 0.07, 0.09, 0.74]);
    canvas.stroke_rounded_rect(
        container_rect,
        radius,
        [1.0, 1.0, 1.0, 0.14],
        (0.9 * draw_scale).max(1.0),
    );

    let full_device_rect = HudRect::new(x * scale, y * scale, total_w * scale, total_h * scale);
    let mut targets = vec![HudTarget {
        plugin: plugin_id.to_owned(),
        id: "details_body".to_owned(),
        rect: full_device_rect,
    }];

    // Compact segmented top tab bar (`今日 | 好友 N`) with smooth sliding active thumb.
    let inner_w = (total_w - layout.pad_x * 2.0).max(24.0 * ui_s);
    let track_rect = HudRect::new(
        layout.pad_x * scale,
        layout.pad_y * scale,
        inner_w * scale,
        layout.tab_bar_h * scale,
    );
    canvas.fill_rounded_rect(track_rect, 4.5 * draw_scale, [1.0, 1.0, 1.0, 0.07]);
    let tab_w = (inner_w - 2.0 * ui_s) * 0.5;
    let tab_h = (layout.tab_bar_h - 2.0 * ui_s).max(8.0 * ui_s);
    let buddies_label = if layout.online_total > 0 {
        format!("好友 {}", layout.online_total)
    } else {
        "好友".to_owned()
    };
    let tab_font_px = 8.8 * draw_scale;

    // Hover glow behind inactive tabs.
    for (idx, tab_id) in ["tab_today", "tab_buddies"].into_iter().enumerate() {
        let active_weight = if idx == 0 { 1.0 - morph_t } else { morph_t };
        if active_weight < 0.7 && scene.hovered_target == Some(tab_id) {
            let tx = layout.pad_x + 1.0 * ui_s + idx as f32 * tab_w;
            let ty = layout.pad_y + 1.0 * ui_s;
            let tr = HudRect::new(tx * scale, ty * scale, tab_w * scale, tab_h * scale);
            canvas.fill_rounded_rect(tr, 3.8 * draw_scale, [1.0, 0.88, 0.56, 0.24]);
            canvas.stroke_rounded_rect(
                tr,
                3.8 * draw_scale,
                [1.0, 0.84, 0.42, 0.72],
                (0.9 * draw_scale).max(1.0),
            );
        }
    }

    // Sliding active indicator thumb.
    let active_tx = layout.pad_x + 1.0 * ui_s + morph_t * tab_w;
    let active_ty = layout.pad_y + 1.0 * ui_s;
    let active_tr = HudRect::new(
        active_tx * scale,
        active_ty * scale,
        tab_w * scale,
        tab_h * scale,
    );
    canvas.fill_rounded_rect(active_tr, 3.8 * draw_scale, [1.0, 1.0, 1.0, 0.22]);
    canvas.stroke_rounded_rect(
        active_tr,
        3.8 * draw_scale,
        [1.0, 1.0, 1.0, 0.30],
        (0.8 * draw_scale).max(1.0),
    );

    // Tab labels + hit targets.
    for (idx, (tab_id, label, active_weight)) in [
        ("tab_today", "今日".to_owned(), 1.0 - morph_t),
        ("tab_buddies", buddies_label, morph_t),
    ]
    .into_iter()
    .enumerate()
    {
        let tx = layout.pad_x + 1.0 * ui_s + idx as f32 * tab_w;
        let ty = layout.pad_y + 1.0 * ui_s;
        let hovered = scene.hovered_target == Some(tab_id);
        let tr = HudRect::new(tx * scale, ty * scale, tab_w * scale, tab_h * scale);
        let base_color = if hovered && active_weight < 0.7 {
            [1.0, 0.96, 0.84, 0.98]
        } else {
            [1.0, 1.0, 1.0, 0.58]
        };
        let text_color = lerp_color(base_color, [1.0, 1.0, 1.0, 0.98], active_weight);
        let lw = font.measure_text(&label, tab_font_px);
        canvas.draw_text_centered(
            font,
            &label,
            tr.x + (tr.width - lw) * 0.5,
            tr.y + tr.height * 0.5,
            tab_font_px,
            text_color,
        );
        targets.push(HudTarget {
            plugin: plugin_id.to_owned(),
            id: tab_id.to_owned(),
            rect: HudRect::new((x + tx) * scale, (y + ty) * scale, tab_w * scale, tab_h * scale),
        });
    }

    let body_top = layout.pad_y + layout.tab_bar_h + layout.tab_gap;
    let clip_top = (body_top * scale).floor().max(0.0) as i64;
    let clip_bottom = ((total_h - layout.pad_y) * scale).ceil().min(bmp_h as f32) as i64;
    let clip_left = 0i64;
    let clip_right = i64::from(bmp_w);

    // Steady state: direct pixel-sharp blit with zero resampling.
    if morph_t <= 0.001 {
        if let Some(today_layout) = morph.today {
            let body = render_today_body(font, scale, ui_s, draw_scale, scene, today_layout, body_top);
            canvas.blit_premul_alpha_clipped(
                0,
                (body_top * scale).round() as i64,
                body.width,
                body.height,
                &body.pixels,
                1.0,
                clip_left,
                clip_right,
                clip_top,
                clip_bottom,
            );
        }
    } else if morph_t >= 0.999 {
        if let Some(buddies_layout) = morph.buddies {
            let (body, body_targets) = render_buddies_body(
                font,
                scale,
                ui_s,
                draw_scale,
                plugin_id,
                scene,
                buddies_layout,
                x,
                y,
                body_top,
                true,
            );
            canvas.blit_premul_alpha_clipped(
                0,
                (body_top * scale).round() as i64,
                body.width,
                body.height,
                &body.pixels,
                1.0,
                clip_left,
                clip_right,
                clip_top,
                clip_bottom,
            );
            targets.extend(body_targets);
        }
    } else {
        // Cross-fade + subtle breathing scale in place (no horizontal slide).
        let going_to_buddies = scene.details_page % 2 == 1;
        let p = if going_to_buddies {
            morph_t
        } else {
            1.0 - morph_t
        };
        let old_alpha = (1.0 - p * 2.1).clamp(0.0, 1.0);
        let new_alpha = ((p - 0.25) / 0.75).clamp(0.0, 1.0);
        let (today_alpha, today_scale, buddies_alpha, buddies_scale) = if going_to_buddies {
            (
                old_alpha,
                1.0 - 0.04 * (1.0 - old_alpha),
                new_alpha,
                0.965 + 0.035 * new_alpha,
            )
        } else {
            (
                new_alpha,
                0.965 + 0.035 * new_alpha,
                old_alpha,
                1.0 - 0.04 * (1.0 - old_alpha),
            )
        };

        let blit_body = |dst: &mut MiniCanvas, body: MiniCanvas, alpha: f32, bscale: f32| {
            if alpha <= 0.01 {
                return;
            }
            let (sw, sh, pixels) = if (bscale - 1.0).abs() > 0.002 {
                let nw = (body.width as f32 * bscale).round().max(1.0) as u32;
                let nh = (body.height as f32 * bscale).round().max(1.0) as u32;
                (nw, nh, resample_premul_bilinear(&body.pixels, body.width, body.height, nw, nh))
            } else {
                (body.width, body.height, body.pixels)
            };
            let ox = ((bmp_w as f32 - sw as f32) * 0.5).round() as i64;
            let oy = (body_top * scale + (body.height as f32 - sh as f32) * 0.5).round() as i64;
            dst.blit_premul_alpha_clipped(
                ox,
                oy,
                sw,
                sh,
                &pixels,
                alpha,
                clip_left,
                clip_right,
                clip_top,
                clip_bottom,
            );
        };

        if today_alpha > 0.01
            && let Some(today_layout) = morph.today
        {
            let body = render_today_body(font, scale, ui_s, draw_scale, scene, today_layout, body_top);
            blit_body(&mut canvas, body, today_alpha, today_scale);
        }
        if buddies_alpha > 0.01
            && let Some(buddies_layout) = morph.buddies
        {
            let emit_targets = going_to_buddies && buddies_alpha > 0.6;
            let (body, body_targets) = render_buddies_body(
                font,
                scale,
                ui_s,
                draw_scale,
                plugin_id,
                scene,
                buddies_layout,
                x,
                y,
                body_top,
                emit_targets,
            );
            blit_body(&mut canvas, body, buddies_alpha, buddies_scale);
            targets.extend(body_targets);
        }
    }

    let anim = scene.details_anim.clamp(0.0, 1.0);
    let mut out_w = bmp_w;
    let mut out_h = bmp_h;
    let mut out_pixels = canvas.pixels;
    let mut out_x = x * scale;
    let mut out_y = y * scale;

    if anim < 0.999 {
        let anim_scale = 0.88 + 0.12 * anim;
        out_w = ((bmp_w as f32) * anim_scale).round().max(1.0) as u32;
        out_h = ((bmp_h as f32) * anim_scale).round().max(1.0) as u32;
        out_pixels = resample_premul_bilinear(&out_pixels, bmp_w, bmp_h, out_w, out_h);
        for px in out_pixels.chunks_exact_mut(4) {
            for ch in px.iter_mut() {
                *ch = (f32::from(*ch) * anim).round().clamp(0.0, 255.0) as u8;
            }
        }
        let is_right = matches!(pos, "top-right" | "bottom-right");
        let is_top = matches!(pos, "top-left" | "top-right");
        if is_right {
            out_x = (x + total_w) * scale - out_w as f32;
        }
        let slide = 5.0 * (1.0 - anim) * draw_scale;
        out_y = if is_top { y * scale + slide } else { y * scale - slide };
        out_y = out_y.max(0.0);
    }

    if !scene.details_open {
        targets.clear();
    }

    Some(RenderedPart {
        origin_x: out_x,
        origin_y: out_y,
        width: out_w,
        height: out_h,
        pixels: out_pixels,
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
        for (c, &ch) in color.iter().enumerate().take(3) {
            let src = ch.clamp(0.0, 1.0) * alpha;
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
        self.blit_premul_alpha_clipped(
            ox,
            oy,
            w,
            h,
            src,
            alpha_mul,
            0,
            i64::from(self.width),
            0,
            i64::from(self.height),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn blit_premul_alpha_clipped(
        &mut self,
        ox: i64,
        oy: i64,
        w: u32,
        h: u32,
        src: &[u8],
        alpha_mul: f32,
        clip_left: i64,
        clip_right: i64,
        clip_top: i64,
        clip_bottom: i64,
    ) {
        let mul = alpha_mul.clamp(0.0, 1.0);
        if mul <= 0.0 || src.len() < (w as usize).saturating_mul(h as usize).saturating_mul(4) {
            return;
        }
        let min_x = clip_left.max(0);
        let max_x = clip_right.min(i64::from(self.width));
        let min_y = clip_top.max(0);
        let max_y = clip_bottom.min(i64::from(self.height));
        for row in 0..h {
            let ty = oy + i64::from(row);
            if ty < min_y || ty >= max_y {
                continue;
            }
            for col in 0..w {
                let tx = ox + i64::from(col);
                if tx < min_x || tx >= max_x {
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

#[cfg(test)]
mod tests {
    use super::*;
    use bongocat_cnt::{StatsDisplay, TodayStats};

    #[test]
    fn hud_ui_scale_clamps_and_shrinks_on_small_windows() {
        assert!((hud_ui_scale(280.0, 168.0) - 1.0).abs() < 0.001);
        let small = hud_ui_scale(150.0, 90.0);
        assert!(small > 0.50 && small < 0.58, "got {small}");
        assert!((hud_ui_scale(80.0, 40.0) - 0.48).abs() < 0.001);
        assert!((hud_ui_scale(1000.0, 600.0) - 1.25).abs() < 0.001);
        let square = hud_ui_scale(200.0, 200.0);
        assert!(square > 0.80 && square < 0.95, "got {square}");
    }

    #[test]
    fn effective_hud_ui_scale_respects_follow_toggle_and_ratio() {
        let follow_default = StatsDisplay::default();
        assert!((effective_hud_ui_scale(280.0, 168.0, &follow_default) - 1.0).abs() < 0.001);
        let follow_boost = StatsDisplay {
            follow_pet_scale: true,
            scale_percent: 120,
            ..StatsDisplay::default()
        };
        assert!((effective_hud_ui_scale(280.0, 168.0, &follow_boost) - 1.2).abs() < 0.001);
        assert!(
            effective_hud_ui_scale(150.0, 90.0, &follow_boost)
                < effective_hud_ui_scale(280.0, 168.0, &follow_boost)
        );
        let fixed = StatsDisplay {
            follow_pet_scale: false,
            scale_percent: 110,
            ..StatsDisplay::default()
        };
        assert!((effective_hud_ui_scale(150.0, 90.0, &fixed) - 1.1).abs() < 0.001);
        assert!((effective_hud_ui_scale(400.0, 300.0, &fixed) - 1.1).abs() < 0.001);
    }

    #[test]
    fn small_viewport_has_zero_overlap_and_name_only_peer_hitboxes() {
        let font = match bongocat_plugin_hud::load_platform_font() {
            Ok(f) => f,
            Err(_) => return,
        };
        let summary = StatsSummary {
            display: StatsDisplay {
                visible: true,
                position: "bottom-left".into(),
                ..StatsDisplay::default()
            },
            today_date: "2026-12-29".into(),
            today_active_seconds: 3660,
            today_key_presses: 2021,
            today_mouse_clicks: 508,
            today_gamepad_presses: 0,
            today_gamepad_stick_seconds: 0,
            last_key_presses: 1200,
            last_mouse_clicks: 300,
            last_gamepad_presses: 0,
        };
        let peers = vec![
            PeerInfo {
                nickname: "PeerA".into(),
                client_id: "p1".into(),
                online: true,
                today: TodayStats { key_presses: 9791, mouse_clicks: 2575, active_sec: 7500 },
                first_seen_at: 1,
                last_seen_at: 10,
            },
            PeerInfo {
                nickname: "好友B".into(),
                client_id: "p2".into(),
                online: true,
                today: TodayStats { key_presses: 6367, mouse_clicks: 4193, active_sec: 7140 },
                first_seen_at: 2,
                last_seen_at: 10,
            },
            PeerInfo {
                nickname: "好友A".into(),
                client_id: "p3".into(),
                online: true,
                today: TodayStats { key_presses: 41, mouse_clicks: 682, active_sec: 420 },
                first_seen_at: 3,
                last_seen_at: 10,
            },
        ];

        for page in [0u8, 1u8] {
            let vp = HudViewport { width: 150, height: 90, scale: 1.0 };
            let scene = CntHudScene {
                summary: &summary,
                peers: &peers,
                is_gamepad: false,
                details_open: true,
                details_page: page,
                details_page_anim: if page == 1 { 1.0 } else { 0.0 },
                buddy_scroll_offset: 0,
                details_anim: 1.0,
                emoji_bar_peer: None,
                hovered_target: None,
                bubble: None,
                floating_emojis: &[],
            };
            let layer = render_cnt_hud(&font, vp, "com.bongocat.cnt", &scene).unwrap();
            let pill = layer.targets.iter().find(|t| t.id == "pill_toggle").unwrap();
            let body = layer.targets.iter().find(|t| t.id == "details_body").unwrap();
            assert!(layer.targets.iter().any(|t| t.id == "tab_today"));
            assert!(layer.targets.iter().any(|t| t.id == "tab_buddies"));
            assert!(
                pill.rect.bottom() <= body.rect.y + 0.01,
                "page {page} overlap: pill bottom {} > body y {}",
                pill.rect.bottom(),
                body.rect.y
            );
            assert!(body.rect.bottom() <= 90.0 + 0.5, "body exceeds viewport: {}", body.rect.bottom());
            if page == 1 {
                let p1 = layer.targets.iter().find(|t| t.id == "peer_select:p1").unwrap();
                // Whole-row selection: both left-top and right-bottom of the row must hit `peer_select:p1`.
                assert_eq!(
                    layer.target_at(p1.rect.x + 2.0, p1.rect.y + 2.0).map(|t| t.id.as_str()),
                    Some("peer_select:p1")
                );
                assert_eq!(
                    layer.target_at(p1.rect.right() - 2.0, p1.rect.bottom() - 2.0).map(|t| t.id.as_str()),
                    Some("peer_select:p1")
                );
            }
        }

        // Scrollable buddy list with 5 online peers: offset 2 shows p3, p4, p5.
        let mut five_peers = peers;
        five_peers.push(PeerInfo {
            nickname: "好友C".into(),
            client_id: "p4".into(),
            online: true,
            today: TodayStats { key_presses: 20, mouse_clicks: 100, active_sec: 120 },
            first_seen_at: 4,
            last_seen_at: 10,
        });
        five_peers.push(PeerInfo {
            nickname: "好友D".into(),
            client_id: "p5".into(),
            online: true,
            today: TodayStats { key_presses: 5, mouse_clicks: 10, active_sec: 60 },
            first_seen_at: 5,
            last_seen_at: 10,
        });
        let vp = HudViewport { width: 280, height: 168, scale: 1.0 };
        let scene = CntHudScene {
            summary: &summary,
            peers: &five_peers,
            is_gamepad: false,
            details_open: true,
            details_page: 1,
            details_page_anim: 1.0,
            buddy_scroll_offset: 2,
            details_anim: 1.0,
            emoji_bar_peer: Some("p4"),
            hovered_target: None,
            bubble: None,
            floating_emojis: &[],
        };
        let layer = render_cnt_hud(&font, vp, "com.bongocat.cnt", &scene).unwrap();
        assert!(!layer.targets.iter().any(|t| t.id == "peer_select:p1"));
        assert!(!layer.targets.iter().any(|t| t.id == "peer_select:p2"));
        assert!(layer.targets.iter().any(|t| t.id == "peer_select:p3"));
        assert!(layer.targets.iter().any(|t| t.id == "peer_select:p4"));
        assert!(layer.targets.iter().any(|t| t.id == "peer_select:p5"));
    }

    #[test]
    fn morph_transition_interpolates_panel_size_without_overlap() {
        let Some(font) = bongocat_plugin_hud::load_platform_font().ok() else {
            return;
        };
        let summary = StatsSummary {
            display: StatsDisplay {
                visible: true,
                position: "bottom-left".into(),
                ..Default::default()
            },
            today_date: "2026-12-30".into(),
            today_active_seconds: 1800,
            today_key_presses: 500,
            today_mouse_clicks: 120,
            today_gamepad_presses: 0,
            today_gamepad_stick_seconds: 0,
            last_key_presses: 300,
            last_mouse_clicks: 80,
            last_gamepad_presses: 0,
        };
        let peers = vec![
            PeerInfo {
                nickname: "PeerA".into(),
                client_id: "p1".into(),
                online: true,
                today: TodayStats { key_presses: 900, mouse_clicks: 200, active_sec: 1200 },
                first_seen_at: 1,
                last_seen_at: 10,
            },
            PeerInfo {
                nickname: "PeerB".into(),
                client_id: "p2".into(),
                online: true,
                today: TodayStats { key_presses: 400, mouse_clicks: 100, active_sec: 600 },
                first_seen_at: 2,
                last_seen_at: 10,
            },
            PeerInfo {
                nickname: "PeerC".into(),
                client_id: "p3".into(),
                online: true,
                today: TodayStats { key_presses: 100, mouse_clicks: 50, active_sec: 300 },
                first_seen_at: 3,
                last_seen_at: 10,
            },
        ];
        let vp = HudViewport { width: 280, height: 168, scale: 1.0 };
        let measure = |anim: f32, page: u8| {
            let scene = CntHudScene {
                summary: &summary,
                peers: &peers,
                is_gamepad: false,
                details_open: true,
                details_page: page,
                details_page_anim: anim,
                buddy_scroll_offset: 0,
                details_anim: 1.0,
                emoji_bar_peer: None,
                hovered_target: None,
                bubble: None,
                floating_emojis: &[],
            };
            let layer = render_cnt_hud(&font, vp, "com.bongocat.cnt", &scene).unwrap();
            let pill = layer.targets.iter().find(|t| t.id == "pill_toggle").unwrap();
            let body = layer.targets.iter().find(|t| t.id == "details_body").unwrap();
            assert!(pill.rect.bottom() <= body.rect.y + 0.01);
            (body.rect.width, body.rect.height)
        };
        let (w0, h0) = measure(0.0, 0);
        let (wm, hm) = measure(0.5, 1);
        let (w1, h1) = measure(1.0, 1);
        assert!(wm > w0 && wm < w1, "width did not morph: {w0} < {wm} < {w1}");
        assert!(hm > h0 && hm < h1, "height did not morph: {h0} < {hm} < {h1}");
    }
}
