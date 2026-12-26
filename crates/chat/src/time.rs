//! The times agents give sessions (ISO 8601), and how long ago they were.

/// Seconds since 1970 of an ISO 8601 time like `2026-02-03T10:20:30.5Z` or
/// `…+02:00`. `None`: not one.
pub fn unix_seconds(text: &str) -> Option<i64> {
    let (date, time) = text.trim().split_once(['T', ' '])?;
    let mut d = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (year, month, day) = (d.next()??, d.next()??, d.next()??);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (clock, offset) = match time.find(['Z', 'z', '+', '-']) {
        Some(i) => (&time[..i], &time[i..]),
        None => (time, ""),
    };
    let mut c = clock.splitn(3, ':');
    let hours: i64 = c.next()?.parse().ok()?;
    let minutes: i64 = c.next()?.parse().ok()?;
    let seconds = c.next().map_or(Some(0.0), |s| s.parse::<f64>().ok())? as i64;
    let sign = if offset.starts_with('-') { -1 } else { 1 };
    let digits: String = offset.chars().filter(char::is_ascii_digit).collect();
    let part = |r: std::ops::Range<usize>| digits.get(r).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    let offset = sign * (part(0..2) * 3600 + part(2..4) * 60);
    // Days since 1970 of a Gregorian date (years starting in March).
    let y = if month <= 2 { year - 1 } else { year };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + day_of_year - 719_468;
    Some(days * 86_400 + hours * 3600 + minutes * 60 + seconds - offset)
}

/// "just now", "5 min ago", "3 h ago", "yesterday", "12 days ago", "3 months ago".
pub fn ago(then: i64, now: i64) -> String {
    let s = (now - then).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        86_400..172_800 => "yesterday".into(),
        172_800..5_184_000 => format!("{} days ago", s / 86_400),
        5_184_000..63_072_000 => format!("{} months ago", s / 2_592_000),
        _ => format!("{} years ago", s / 31_536_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_with_their_offset() {
        assert_eq!(unix_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_seconds("2000-02-29T12:00:00.250Z"), Some(951_825_600));
        assert_eq!(unix_seconds("2026-12-26T13:00:00+01:00"), unix_seconds("2026-12-26T12:00:00Z"));
        assert_eq!(unix_seconds("2026-12-26T10:30:00-0130"), unix_seconds("2026-12-26T12:00:00Z"));
        for bad in ["", "yesterday", "2026-13-01T00:00:00Z", "2026-12-26"] {
            assert_eq!(unix_seconds(bad), None, "{bad}");
        }
    }

    #[test]
    fn how_long_ago() {
        assert_eq!(ago(100, 90), "just now");
        assert_eq!(ago(0, 300), "5 min ago");
        assert_eq!(ago(0, 7300), "2 h ago");
        assert_eq!(ago(0, 90_000), "yesterday");
        assert_eq!(ago(0, 86_400 * 12), "12 days ago");
        assert_eq!(ago(0, 86_400 * 90), "3 months ago");
    }
}
