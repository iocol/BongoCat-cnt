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
    pub intensity: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarMonthView {
    pub year: i32,
    pub month: u32,
    pub total_keys: u64,
    pub total_clicks: u64,
    pub total_active_seconds: u64,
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
    let mut days_with_record = 0_usize;

    for offset in 0..42_i64 {
        let date = grid_start + Duration::days(offset);
        let in_month = date.year() == year && date.month() == month;
        let date_str = date.format("%Y-%m-%d").to_string();
        let (keys, clicks, active) = if date == today {
            (
                snapshot.today_key_presses,
                snapshot.today_mouse_clicks,
                snapshot.today_active_seconds,
            )
        } else if let Some(record) = snapshot.daily_records.get(&date_str) {
            (
                record.key_presses,
                record.mouse_clicks,
                record.active_seconds,
            )
        } else {
            (0, 0, 0)
        };

        if in_month {
            total_keys = total_keys.saturating_add(keys);
            total_clicks = total_clicks.saturating_add(clicks);
            total_active_seconds = total_active_seconds.saturating_add(active);
            if keys > 0 || clicks > 0 || active > 0 {
                days_with_record += 1;
            }
        }

        let activity = keys.saturating_add(clicks);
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
            intensity,
        });
    }

    CalendarMonthView {
        year,
        month,
        total_keys,
        total_clicks,
        total_active_seconds,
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
