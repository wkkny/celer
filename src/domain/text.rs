//! Pure text and time formatting helpers.

use chrono::{Datelike, Local, TimeZone};

pub fn find_links(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut finder = linkify::LinkFinder::new();
    finder.kinds(&[linkify::LinkKind::Url, linkify::LinkKind::Email]);
    // Match `www.` and bare domains the way WhatsApp does, not only http(s).
    finder.url_must_have_scheme(false);
    finder
        .links(text)
        .map(|link| link.start()..link.end())
        .collect()
}

/// What to open for a detected link (`www.` / bare host get https; emails get mailto).
pub fn link_target(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if lower.contains('@') && !lower.contains("://") && !lower.starts_with("mailto:") {
        format!("mailto:{url}")
    } else if lower.starts_with("www.") || (!lower.contains("://") && !lower.starts_with("mailto:")) {
        format!("https://{url}")
    } else {
        url.to_string()
    }
}

/// `example.com` from a URL, for display.
pub fn link_domain(url: &str) -> String {
    let url = url.strip_prefix("mailto:").unwrap_or(url);
    if url.contains('@') && !url.contains("://") {
        return url.to_string();
    }
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest).trim_start_matches("www.").to_string()
}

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
    fn find_links_and_targets() {
        let text = "see https://example.com/x and www.foo.org plus a@b.co";
        let links = find_links(text);
        assert!(links.len() >= 2);
        let urls: Vec<&str> = links.iter().map(|r| &text[r.clone()]).collect();
        assert!(urls.iter().any(|u| u.contains("example.com")));
        assert_eq!(link_target("www.foo.org"), "https://www.foo.org");
        assert_eq!(link_target("https://ok"), "https://ok");
        assert_eq!(link_target("a@b.co"), "mailto:a@b.co");
        assert_eq!(link_domain("https://www.example.com/path?q=1"), "example.com");
        assert_eq!(link_domain("mailto:a@b.co"), "a@b.co");
        assert_eq!(link_domain("a@b.co"), "a@b.co");
    }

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
