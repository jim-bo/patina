//! How long ago something was, for people: stored times are in UTC, which
//! few people's clocks show.

use patina_core::time::{parse_rfc3339, rfc3339};

#[cfg(not(target_arch = "wasm32"))]
fn now() -> Option<i64> {
    patina_core::time::now_secs()
}

#[cfg(target_arch = "wasm32")]
fn now() -> Option<i64> {
    Some((js_sys::Date::now() / 1000.0) as i64)
}

/// How long ago an RFC 3339 time was, in words, or its date (in UTC) once
/// that is over a week. Empty without a time.
pub fn ago(time: &str) -> String {
    now().map_or_else(String::new, |now| ago_at(time, now))
}

fn ago_at(time: &str, now: i64) -> String {
    let Some(then) = parse_rfc3339(time) else {
        return String::new();
    };
    match (now - then).max(0) {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h {} min ago", s / 3600, s % 3600 / 60),
        s if s < 2 * 86_400 => "1 day ago".into(),
        s if s < 8 * 86_400 => format!("{} days ago", s / 86_400),
        _ => rfc3339(then)[..10].to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_ago_is_the_same_in_every_time_zone() {
        let now = parse_rfc3339("2026-12-30T14:05:30Z").unwrap();
        for (time, words) in [
            ("2026-12-30T14:05:00Z", "just now"),
            ("2026-12-30T13:35:00Z", "30 min ago"),
            ("2026-12-30T12:00:00Z", "2 h 5 min ago"),
            ("2026-12-29T12:00:00Z", "1 day ago"),
            ("2026-12-26T12:00:00Z", "4 days ago"),
            ("2026-11-26T12:00:00Z", "2026-11-26"),
            // Another computer's clock may be ahead.
            ("2026-12-30T14:07:00Z", "just now"),
            ("", ""),
        ] {
            assert_eq!(ago_at(time, now), words, "{time}");
        }
    }
}
