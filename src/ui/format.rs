//! Local-time presentation helpers for chat lists and message bubbles.

use chrono::{Datelike, Local, TimeZone};

pub fn list_time(ts: i64) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local::now().date_naive();
    let days = (today - t.date_naive()).num_days();
    match days {
        0 => t.format("%H:%M").to_string(),
        1 => "Yesterday".into(),
        2..=6 => t.format("%A").to_string(),
        _ => t.format("%d/%m/%Y").to_string(),
    }
}

pub fn bubble_time(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default()
}

/// Label for the date chip above a day's messages.
pub fn day_label(ts: i64) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else { return String::new() };
    let today = Local::now().date_naive();
    match (today - t.date_naive()).num_days() {
        0 => "TODAY".into(),
        1 => "YESTERDAY".into(),
        2..=6 => t.format("%A").to_string().to_uppercase(),
        _ if t.year() == today.year() => t.format("%-d %B").to_string(),
        _ => t.format("%-d %B %Y").to_string(),
    }
}

pub fn same_day(a: i64, b: i64) -> bool {
    let day = |ts| Local.timestamp_opt(ts, 0).single().map(|t| t.date_naive());
    day(a) == day(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Local;

    #[test]
    fn same_day_and_bubble_time_shape() {
        let t = Local::now().timestamp();
        // Mid-day-ish offset avoids a midnight edge for +60s.
        let base = t - (t.rem_euclid(86_400)) + 12 * 3600;
        assert!(same_day(base, base));
        assert!(same_day(base, base + 60));
        assert!(!same_day(base, base + 2 * 86_400));
        let bubble = bubble_time(base);
        assert_eq!(bubble.len(), 5);
        assert_eq!(bubble.chars().nth(2), Some(':'));
    }
}
