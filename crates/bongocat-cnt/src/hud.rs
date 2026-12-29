use chrono::{Datelike, Duration, Local, NaiveDate};

use crate::buddy::PeerInfo;
use crate::stats::{StatsSnapshot, StatsSummary};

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
    let grid_start = first - Duration::days(start_offset);
    let today = Local::now().date_naive();

    let mut cells = Vec::with_capacity(42);
    let mut total_keys = 0_u64;
    let mut total_clicks = 0_u64;
    let mut total_active_seconds = 0_u64;
    let mut total_gamepad_presses = 0_u64;
    let mut total_gamepad_stick_seconds = 0_u64;
    let mut days_with_record = 0_usize;

    for offset in 0..42_i64 {
        let date = grid_start + Duration::days(offset);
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
}
