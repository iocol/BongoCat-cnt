use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate};
use std::time::{Duration, Instant};

use crate::buddy::{BuddyReaction, PeerInfo};
use crate::stats::{StatsSnapshot, StatsSummary};

/// A single scheduled reaction beat for QQ-style combo playback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionBeat {
    pub from_client_id: String,
    pub from_nickname: String,
    pub emoji: String,
    pub combo: u16,
    pub play_at: Instant,
}

/// Expands an incoming `BuddyReaction` (single tap, clumped old-server packet,
/// or coalesced `rhythm_ms` burst) into timed beats that replay the sender's click rhythm.
pub fn schedule_reaction_beats(
    reaction: &BuddyReaction,
    anchor: Option<(&str, &str, u16, Instant)>,
    now: Instant,
) -> Vec<ReactionBeat> {
    let (prev_combo, mut cursor, has_anchor) = match anchor {
        Some((id, emoji, combo, last_time))
            if id == reaction.from_client_id
                && emoji == reaction.emoji
                && now.saturating_duration_since(last_time) <= Duration::from_secs(3) =>
        {
            (combo, last_time, true)
        }
        _ => (0, now, false),
    };

    if !reaction.rhythm_ms.is_empty() {
        let len = reaction.rhythm_ms.len() as u16;
        let mut next_combo = reaction
            .combo
            .saturating_sub(len.saturating_sub(1))
            .max(prev_combo.saturating_add(1))
            .max(1);
        let mut beats = Vec::with_capacity(reaction.rhythm_ms.len());
        for (idx, &raw_delay) in reaction.rhythm_ms.iter().enumerate() {
            let play_at = if idx == 0 && !has_anchor {
                now
            } else {
                let delay = u64::from(raw_delay.clamp(80, 1500));
                cursor = (cursor + Duration::from_millis(delay)).max(now);
                cursor
            };
            beats.push(ReactionBeat {
                from_client_id: reaction.from_client_id.clone(),
                from_nickname: reaction.from_nickname.clone(),
                emoji: reaction.emoji.clone(),
                combo: next_combo.min(999),
                play_at,
            });
            next_combo = next_combo.saturating_add(1);
        }
        return beats;
    }

    let next_combo = if reaction.combo > 1 {
        reaction.combo.max(prev_combo.saturating_add(1)).min(999)
    } else if has_anchor {
        prev_combo.saturating_add(1).min(999)
    } else {
        1
    };
    let play_at = if has_anchor {
        let delay = if reaction.gap_ms > 0 {
            u64::from(reaction.gap_ms.clamp(100, 1500))
        } else {
            160
        };
        (cursor + Duration::from_millis(delay)).max(now)
    } else {
        now
    };

    vec![ReactionBeat {
        from_client_id: reaction.from_client_id.clone(),
        from_nickname: reaction.from_nickname.clone(),
        emoji: reaction.emoji.clone(),
        combo: next_combo,
        play_at,
    }]
}

/// Formats the compact single-line capsule text shown on the pet window.
pub fn format_pill_text(summary: &StatsSummary, is_gamepad: bool) -> String {
    if is_gamepad {
        format!(
            "🎮{} 🕹️{}",
            format_number(summary.today_gamepad_presses),
            format_time(summary.today_gamepad_stick_seconds)
        )
    } else {
        format!(
            "⌨️{} 🖱️{}",
            format_number(summary.today_key_presses),
            format_number(summary.today_mouse_clicks)
        )
    }
}

/// Formats the two-page details popover (page 0: today/last session, page 1: top 3 online buddies).
pub fn format_detail_lines(
    summary: &StatsSummary,
    peers: &[PeerInfo],
    page: u8,
    is_gamepad: bool,
) -> Vec<String> {
    if page % 2 == 1 {
        let mut online: Vec<&PeerInfo> = peers.iter().filter(|peer| peer.online).collect();
        online.sort_by(|left, right| {
            let right_total = right.today.key_presses + right.today.mouse_clicks;
            let left_total = left.today.key_presses + left.today.mouse_clicks;
            right_total.cmp(&left_total)
        });
        if online.is_empty() {
            return vec!["暂无在线好友".to_string()];
        }
        return online
            .into_iter()
            .take(3)
            .enumerate()
            .map(|(index, peer)| {
                let medal = ["🥇", "🥈", "🥉"][index];
                format!(
                    "{medal} {}  ⌨{} 🖱{}  ⏱{}",
                    peer.nickname,
                    format_number(peer.today.key_presses),
                    format_number(peer.today.mouse_clicks),
                    format_time(peer.today.active_sec)
                )
            })
            .collect();
    }

    if is_gamepad {
        vec![
            format!("手柄按键: {}", format_number(summary.today_gamepad_presses)),
            format!(
                "摇杆时长: {}",
                format_time(summary.today_gamepad_stick_seconds)
            ),
            format!("上次按键: {}", format_number(summary.last_gamepad_presses)),
        ]
    } else {
        vec![
            format!("今日活跃: {}", format_time(summary.today_active_seconds)),
            format!("上次按键: {}", format_number(summary.last_key_presses)),
            format!("上次点击: {}", format_number(summary.last_mouse_clicks)),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarCell {
    pub date: String,
    pub day: u32,
    pub in_month: bool,
    pub is_today: bool,
    pub key_presses: u64,
    pub mouse_clicks: u64,
    pub active_seconds: u64,
    pub gamepad_presses: u64,
    pub gamepad_stick_seconds: u64,
    pub intensity: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarMonthView {
    pub year: i32,
    pub month: u32,
    pub total_keys: u64,
    pub total_clicks: u64,
    pub total_active_seconds: u64,
    pub total_gamepad_presses: u64,
    pub total_gamepad_stick_seconds: u64,
    pub days_with_record: usize,
    pub cells: Vec<CalendarCell>,
}

/// Builds the 42-cell (6x7) monthly calendar view matching BongoCat-cnt v2.0.0.
pub fn build_calendar_month(snapshot: &StatsSnapshot, year: i32, month: u32) -> CalendarMonthView {
    let first = NaiveDate::from_ymd_opt(year, month, 1)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(2026, 1, 1).expect("valid fallback date"));
    let start_offset = i64::from(first.weekday().num_days_from_sunday());
    let grid_start = first - ChronoDuration::days(start_offset);
    let today = Local::now().date_naive();

    let mut cells = Vec::with_capacity(42);
    let mut total_keys = 0_u64;
    let mut total_clicks = 0_u64;
    let mut total_active_seconds = 0_u64;
    let mut total_gamepad_presses = 0_u64;
    let mut total_gamepad_stick_seconds = 0_u64;
    let mut days_with_record = 0_usize;

    for offset in 0..42_i64 {
        let date = grid_start + ChronoDuration::days(offset);
        let in_month = date.year() == year && date.month() == month;
        let date_str = date.format("%Y-%m-%d").to_string();
        let (keys, clicks, active, gamepad_presses, gamepad_stick_seconds) = if date == today {
            (
                snapshot.today_key_presses,
                snapshot.today_mouse_clicks,
                snapshot.today_active_seconds,
                snapshot.today_gamepad_presses,
                snapshot.today_gamepad_stick_seconds,
            )
        } else if let Some(record) = snapshot.daily_records.get(&date_str) {
            (
                record.key_presses,
                record.mouse_clicks,
                record.active_seconds,
                record.gamepad_presses,
                record.gamepad_stick_seconds,
            )
        } else {
            (0, 0, 0, 0, 0)
        };

        if in_month {
            total_keys = total_keys.saturating_add(keys);
            total_clicks = total_clicks.saturating_add(clicks);
            total_active_seconds = total_active_seconds.saturating_add(active);
            total_gamepad_presses = total_gamepad_presses.saturating_add(gamepad_presses);
            total_gamepad_stick_seconds =
                total_gamepad_stick_seconds.saturating_add(gamepad_stick_seconds);
            if keys > 0
                || clicks > 0
                || active > 0
                || gamepad_presses > 0
                || gamepad_stick_seconds > 0
            {
                days_with_record += 1;
            }
        }

        let activity = keys
            .saturating_add(clicks)
            .saturating_add(gamepad_presses);
        let intensity = match activity {
            0 => 0,
            1..=499 => 1,
            500..=1_999 => 2,
            2_000..=5_999 => 3,
            _ => 4,
        };

        cells.push(CalendarCell {
            date: date_str,
            day: date.day(),
            in_month,
            is_today: date == today,
            key_presses: keys,
            mouse_clicks: clicks,
            active_seconds: active,
            gamepad_presses,
            gamepad_stick_seconds,
            intensity,
        });
    }

    CalendarMonthView {
        year,
        month,
        total_keys,
        total_clicks,
        total_active_seconds,
        total_gamepad_presses,
        total_gamepad_stick_seconds,
        days_with_record,
        cells,
    }
}

pub fn format_number(value: u64) -> String {
    if value >= 10_000_000 {
        format!("{:.2}w", value as f64 / 10_000.0)
    } else if value >= 100_000 {
        format!("{:.2}k", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

pub fn format_time(seconds: u64) -> String {
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h{minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Formats how long a peer has been offline, matching friend's `offlineDuration`.
pub fn format_offline_duration(last_seen_at: u64, now_secs: u64, is_zh: bool) -> String {
    let secs = now_secs.saturating_sub(last_seen_at);
    if secs < 60 {
        return if is_zh {
            format!("{secs}秒")
        } else {
            format!("{secs}s")
        };
    }
    let mins = secs / 60;
    if mins < 60 {
        return if is_zh {
            format!("{mins}分")
        } else {
            format!("{mins}m")
        };
    }
    let hours = mins / 60;
    if hours < 24 {
        let rem_m = mins % 60;
        return if is_zh {
            format!("{hours}小时{rem_m}分")
        } else {
            format!("{hours}h{rem_m}m")
        };
    }
    let days = hours / 24;
    let rem_h = hours % 24;
    if is_zh {
        format!("{days}天{rem_h}小时")
    } else {
        format!("{days}d{rem_h}h")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stats::{DailyRecord, StatsDisplay};

    #[test]
    fn calendar_month_includes_gamepad_totals_and_intensity() {
        let mut snapshot = StatsSnapshot {
            display: StatsDisplay::default(),
            today_date: "2026-12-15".into(),
            today_active_seconds: 120,
            today_key_presses: 10,
            today_mouse_clicks: 5,
            today_gamepad_presses: 600,
            today_gamepad_stick_seconds: 90,
            last_key_presses: 0,
            last_mouse_clicks: 0,
            last_gamepad_presses: 0,
            daily_records: Default::default(),
        };
        snapshot.daily_records.insert(
            "2026-12-10".into(),
            DailyRecord {
                key_presses: 0,
                mouse_clicks: 0,
                active_seconds: 0,
                gamepad_presses: 500,
                gamepad_stick_seconds: 30,
            },
        );
        let view = build_calendar_month(&snapshot, 2026, 12);
        assert_eq!(view.cells.len(), 42);
        let cell_10 = view
            .cells
            .iter()
            .find(|c| c.date == "2026-12-10")
            .expect("2026-12-10 cell");
        assert_eq!(cell_10.gamepad_presses, 500);
        assert_eq!(cell_10.gamepad_stick_seconds, 30);
        assert_eq!(cell_10.intensity, 2);
        assert!(view.total_gamepad_presses >= 500);
        assert!(view.total_gamepad_stick_seconds >= 30);
    }

    #[test]
    fn offline_duration_formats_zh_and_en() {
        assert_eq!(format_offline_duration(100, 145, true), "45秒");
        assert_eq!(format_offline_duration(100, 145, false), "45s");
        assert_eq!(format_offline_duration(0, 3665, true), "1小时1分");
        assert_eq!(format_offline_duration(0, 3665, false), "1h1m");
        assert_eq!(format_offline_duration(0, 90_000, true), "1天1小时");
        assert_eq!(format_offline_duration(0, 90_000, false), "1d1h");
    }

    #[test]
    fn old_server_clumped_reactions_pace_at_least_160ms_apart() {
        let base = Instant::now();
        let mut scheduled = Vec::new();
        for _ in 0..5 {
            let rx = BuddyReaction {
                from_client_id: "alice".into(),
                from_nickname: "Alice".into(),
                emoji: "👍".into(),
                received_at: 0,
                combo: 1,
                gap_ms: 0,
                rhythm_ms: Vec::new(),
            };
            let anchor = scheduled.last().map(|b: &ReactionBeat| {
                (
                    b.from_client_id.as_str(),
                    b.emoji.as_str(),
                    b.combo,
                    b.play_at,
                )
            });
            scheduled.extend(schedule_reaction_beats(&rx, anchor, base));
        }
        assert_eq!(scheduled.len(), 5);
        assert_eq!(
            scheduled.iter().map(|b| b.combo).collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5]
        );
        for pair in scheduled.windows(2) {
            assert!(pair[1].play_at.duration_since(pair[0].play_at) >= Duration::from_millis(160));
        }
    }

    #[test]
    fn coalesced_rhythm_burst_replays_exact_intervals_up_to_combo_8() {
        let base = Instant::now();
        let rx = BuddyReaction {
            from_client_id: "alice".into(),
            from_nickname: "Alice".into(),
            emoji: "👍".into(),
            received_at: 0,
            combo: 8,
            gap_ms: 420,
            rhythm_ms: vec![150, 150, 420],
        };
        let beats = schedule_reaction_beats(
            &rx,
            Some(("alice", "👍", 5, base)),
            base,
        );
        assert_eq!(beats.len(), 3);
        assert_eq!(beats.iter().map(|b| b.combo).collect::<Vec<_>>(), vec![6, 7, 8]);
        assert_eq!(beats[0].play_at.duration_since(base), Duration::from_millis(150));
        assert_eq!(beats[1].play_at.duration_since(beats[0].play_at), Duration::from_millis(150));
        assert_eq!(beats[2].play_at.duration_since(beats[1].play_at), Duration::from_millis(420));
    }
}
