//! Timestamps without a date library.

/// The current UTC time as RFC 3339, such as `2026-12-12T15:04:05Z`.
pub fn now_rfc3339() -> Option<String> {
    now_secs().map(rfc3339)
}

/// Seconds since the Unix epoch.
#[cfg(not(target_arch = "wasm32"))]
pub fn now_secs() -> Option<i64> {
    Some(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs() as i64,
    )
}

/// No clock in the browser build yet.
#[cfg(target_arch = "wasm32")]
pub fn now_secs() -> Option<i64> {
    None
}

/// Seconds since the Unix epoch as RFC 3339 in UTC.
pub fn rfc3339(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// Seconds since the Unix epoch for a UTC RFC 3339 time as [`rfc3339`]
/// writes it (`YYYY-MM-DDTHH:MM:SSZ`; fractions and offsets other than `Z`
/// are not accepted).
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // Howard Hinnant's days-from-civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// Seconds since the Unix epoch for a time someone typed: RFC 3339 with
/// `Z` or an offset (`2026-12-12T10:04:05-05:00`), with or without a
/// fraction, which is dropped; or a date, meaning its start in UTC.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() == 10 {
        return parse_rfc3339(&format!("{s}T00:00:00Z"));
    }
    let local = parse_rfc3339(&format!("{}Z", s.get(..19)?.to_uppercase()))?;
    let mut zone = s.get(19..)?;
    if let Some(frac) = zone.strip_prefix('.') {
        let rest = frac.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() == frac.len() {
            return None;
        }
        zone = rest;
    }
    if zone.eq_ignore_ascii_case("z") {
        return Some(local);
    }
    // A `+` left as it is in a URL arrives as a space.
    let sign = match zone.as_bytes().first()? {
        b'+' | b' ' => 1,
        b'-' => -1,
        _ => return None,
    };
    // Python's `%z` writes `+0230`, without the colon.
    let zone = zone.get(1..)?;
    let (h, m) = match zone.split_once(':') {
        Some(parts) => parts,
        None => (zone.get(..2)?, zone.get(2..)?),
    };
    let num = |v: &str, max: i64| {
        (v.len() == 2 && v.bytes().all(|b| b.is_ascii_digit()))
            .then(|| v.parse::<i64>().ok())
            .flatten()
            .filter(|n| *n <= max)
    };
    Some(local - sign * (num(h, 23)? * 3600 + num(m, 59)? * 60))
}

#[cfg(test)]
mod tests {
    #[test]
    fn typed_times_may_have_offsets_and_fractions() {
        let t = super::parse_rfc3339("2026-12-12T15:04:05Z");
        assert!(t.is_some());
        for s in [
            "2026-12-12T15:04:05Z",
            "2026-12-12T15:04:05.250Z",
            "2026-12-12T10:04:05-05:00",
            "2026-12-12T17:34:05+02:30",
            "2026-12-12T17:34:05 02:30",
            "2026-12-12T17:34:05+0230",
            "2026-12-12T15:04:05+0000",
        ] {
            assert_eq!(super::parse_time(s), t, "{s}");
        }
        assert_eq!(
            super::parse_time("2026-12-12"),
            super::parse_rfc3339("2026-12-12T00:00:00Z")
        );
        for s in [
            "",
            "yesterday",
            "2026-12-12T15:04:05",
            "2026-12-12T15:04:05.Z",
            "2026-12-12T15:04:05+2",
            "2026-12-12T15:04:05+02",
            "2026-12-12T15:04:05+02300",
            "2026-13-12",
        ] {
            assert_eq!(super::parse_time(s), None, "{s}");
        }
    }

    #[test]
    fn parses_what_it_formats() {
        for t in [0, 1_796_995_445, 951_782_400, 4_107_542_399] {
            assert_eq!(super::parse_rfc3339(&super::rfc3339(t)), Some(t));
        }
        assert_eq!(super::parse_rfc3339("2026-13-01T00:00:00Z"), None);
    }

    #[test]
    fn formats_known_times() {
        assert_eq!(super::rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::rfc3339(1_796_995_445), "2026-12-11T13:24:05Z");
    }
}
