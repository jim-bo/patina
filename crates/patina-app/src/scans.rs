//! The scans of a server project's DICOM archive: what each is called, which
//! was taken first, and the size of an outline on one. They read the same as
//! in the browser (`web-shell/src/lib/images.svelte.js`, `carry.js` and
//! `measure.js`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

/// One study of the archive.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    /// Study Instance UID.
    pub study: String,
    /// What kind it is: "CT", "PET/CT".
    pub label: String,
    /// What the study says it is of, numbered if the patient has another
    /// that says the same.
    pub name: String,
    pub detail: String,
    /// Patient ID. Shown only where a slide of the project names it too.
    pub patient: String,
    /// YYYYMMDD, or empty. Never shown.
    pub date: String,
}

/// What a study holds besides images: masks, contours, reports, saved views.
const NOT_IMAGES: [&str; 13] = [
    "SEG", "RTSTRUCT", "RTPLAN", "RTDOSE", "RTRECORD", "REG", "SR", "PR", "KO", "ANN", "DOC",
    "FID", "M3D",
];

fn kind(modality: &str) -> &str {
    match modality {
        "MR" => "MRI",
        "PT" => "PET",
        "US" => "Ultrasound",
        "CR" | "DX" => "X-ray",
        "MG" => "Mammogram",
        m => m,
    }
}

/// The scans of a list of studies (DICOM JSON), patient by patient and each
/// patient's in the order they were taken.
pub fn read(studies: &[Value]) -> Vec<Scan> {
    let mut all: Vec<Scan> = studies.iter().filter_map(one).collect();
    // Stable: those without a date keep their places, last.
    all.sort_by(|a, b| {
        let key = |s: &Scan| (s.patient.clone(), s.date.is_empty(), s.date.clone());
        key(a).cmp(&key(b))
    });
    let mut alike: BTreeMap<(String, String, String), Vec<usize>> = BTreeMap::new();
    for (i, s) in all.iter().enumerate() {
        let key = (s.patient.clone(), s.label.clone(), s.name.clone());
        alike.entry(key).or_default().push(i);
    }
    for of in alike.into_values().filter(|of| of.len() > 1) {
        let dates: BTreeSet<&str> = of.iter().map(|&i| &*all[i].date).collect();
        // All have one, and no two the same.
        let dated = dates.len() == of.len() && !dates.contains("");
        let first = all[of[0]].clone();
        for (n, i) in of.into_iter().enumerate() {
            let days = days_between(&first, &all[i]).filter(|d| dated && *d != 0);
            let s = &mut all[i];
            let by = if dated { "by date" } else { "with this name" };
            s.name = format!("{} ({} {by})", s.name, ordinal(n + 1));
            if let Some(d) = days {
                s.detail += &format!(" · {} after the 1st", count(d));
            }
        }
    }
    all
}

fn one(study: &Value) -> Option<Scan> {
    let values = |tag: &str| study[tag]["Value"].as_array().cloned().unwrap_or_default();
    let text = |tag: &str| match values(tag).first() {
        Some(Value::String(s)) => s.trim().to_owned(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let mut kinds: Vec<String> = Vec::new();
    for m in values("00080061").iter().filter_map(Value::as_str) {
        if !NOT_IMAGES.contains(&m) && !kinds.iter().any(|k| k == kind(m)) {
            kinds.push(kind(m).to_owned());
        }
    }
    let or = |s: String, other: &str| if s.is_empty() { other.to_owned() } else { s };
    let date = text("00080020");
    let whole = date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit());
    let counted = |tag: &str, of: &str| match text(tag) {
        n if n.is_empty() => None,
        n => Some(format!("{n} {of}")),
    };
    let detail = [
        counted("00201206", "series"),
        counted("00201208", "images"),
        whole.then(|| date[..4].to_owned()),
    ];
    Some(Scan {
        study: Some(text("0020000D")).filter(|s| !s.is_empty())?,
        label: or(kinds.join("/"), "Scan"),
        name: or(text("00081030"), "Study"),
        detail: detail.into_iter().flatten().collect::<Vec<_>>().join(" · "),
        patient: text("00100020"),
        date: if whole { date } else { String::new() },
    })
}

fn ordinal(n: usize) -> String {
    let end = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

fn count(days: i64) -> String {
    format!("{days} day{}", if days == 1 { "" } else { "s" })
}

/// Days from 1970-01-01 to a date of the Gregorian calendar.
fn day(date: &str) -> Option<i64> {
    let part = |r: std::ops::Range<usize>| date.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (part(0..4)?, part(4..6)?, part(6..8)?);
    // The year starts in March, so that a leap day is its last.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    Some(365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1 - 719_468)
}

/// Days from scan `a` to scan `b`, where both have a date.
fn days_between(a: &Scan, b: &Scan) -> Option<i64> {
    Some(day(&b.date)? - day(&a.date)?)
}

/// "84 days later", "1 day earlier", "the same day".
pub fn interval(a: &Scan, b: &Scan) -> Option<String> {
    Some(match days_between(a, b)? {
        0 => "the same day".into(),
        d if d > 0 => format!("{} later", count(d)),
        d => format!("{} earlier", count(-d)),
    })
}

/// The CTs among `scans` to look for something on that is outlined on
/// `from`: those not in `marked`, the next one first, then the rest forward
/// in time and back. Those with no date come last.
pub fn targets<'a>(from: &Scan, scans: &'a [Scan], marked: &[&str]) -> Vec<&'a Scan> {
    let ct = |s: &Scan| s.label.split('/').any(|m| m == "CT");
    if !ct(from) {
        return Vec::new();
    }
    let mut out: Vec<&Scan> = (scans.iter())
        .filter(|s| ct(s) && s.study != from.study && !marked.contains(&&*s.study))
        .collect();
    out.sort_by_key(|s| match days_between(from, s) {
        Some(d) if d >= 0 => (0, d),
        Some(d) => (1, -d),
        None => (2, 0),
    });
    out
}

/// The size of an outline or a line, with what was measured:
/// ("longest diameter", "12 mm"). `spacing` is the mm between rows and
/// between columns.
pub fn size(points: &[[f64; 2]], closed: bool, [dy, dx]: [f64; 2]) -> (&'static str, String) {
    // Whole millimetres, as sizes on scans are reported: always one unit, so
    // that two sizes compare, and no finer than a hand can measure.
    let n = |mm: f64| {
        if mm >= 1.0 {
            format!("{mm:.0}")
        } else {
            format!("{mm:.1}")
        }
    };
    if closed && let Some([w, h]) = sides(points) {
        let (w, h) = (w * dx, h * dy);
        return ("width × height", format!("{} × {} mm", n(w), n(h)));
    }
    let mut most = 0.0_f64;
    for (i, a) in points.iter().enumerate() {
        for b in &points[i + 1..] {
            most = most.max(((a[0] - b[0]) * dx).hypot((a[1] - b[1]) * dy));
        }
    }
    let what = if closed { "longest diameter" } else { "length" };
    (what, format!("{} mm", n(most)))
}

/// A box's width and height in pixels, or none for another outline.
fn sides(p: &[[f64; 2]]) -> Option<[f64; 2]> {
    let &[a, b, c, d] = p else { return None };
    let level = a[1] == b[1] && b[0] == c[0] && c[1] == d[1] && d[0] == a[0];
    let upright = a[0] == b[0] && b[1] == c[1] && c[0] == d[0] && d[1] == a[1];
    let size = [(a[0] - c[0]).abs(), (a[1] - c[1]).abs()];
    ((level || upright) && size[0] > 0.0 && size[1] > 0.0).then_some(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn study(uid: &str, patient: &str, date: &str) -> Value {
        json!({
            "0020000D": {"Value": [uid]}, "00100020": {"Value": [patient]},
            "00080020": {"Value": [date]}, "00080061": {"Value": ["CT", "SEG"]},
            "00081030": {"Value": ["CT chest"]}, "00201206": {"Value": [1]},
        })
    }

    #[test]
    fn a_patients_scans_are_numbered_from_the_oldest() {
        let s = read(&[
            study("3", "P", "20240701"),
            study("9", "Q", "20200101"),
            study("1", "P", "20240108"),
            study("2", "P", "20240402"),
        ]);
        let said: Vec<_> = s
            .iter()
            .map(|s| (&*s.study, &*s.name, &*s.detail))
            .collect();
        assert_eq!(
            said,
            [
                ("1", "CT chest (1st by date)", "1 series · 2024"),
                (
                    "2",
                    "CT chest (2nd by date)",
                    "1 series · 2024 · 85 days after the 1st"
                ),
                (
                    "3",
                    "CT chest (3rd by date)",
                    "1 series · 2024 · 175 days after the 1st"
                ),
                ("9", "CT chest", "1 series · 2020"),
            ]
        );
        assert_eq!(s[0].label, "CT");
        // The same date says nothing of which was first.
        let same = read(&[study("1", "P", "20240108"), study("2", "P", "20240108")]);
        assert_eq!(same[1].name, "CT chest (2nd with this name)");
    }

    #[test]
    fn the_next_ct_comes_first() {
        let s = read(&[
            study("1", "P", "20230101"),
            study("2", "P", "20231230"),
            study("3", "P", "20240301"),
            study("4", "P", "20240601"),
            study("5", "P", ""),
        ]);
        let of = |marked: &[&str]| -> Vec<&str> {
            targets(&s[1], &s, marked)
                .iter()
                .map(|s| &*s.study)
                .collect()
        };
        assert_eq!(of(&["2"]), ["3", "4", "1", "5"]);
        assert_eq!(of(&["2", "3"]), ["4", "1", "5"]);
        // Over a leap day.
        assert_eq!(interval(&s[1], &s[2]).unwrap(), "62 days later");
        assert_eq!(interval(&s[2], &s[1]).unwrap(), "62 days earlier");
        assert_eq!(interval(&s[1], &s[4]), None);
    }

    #[test]
    fn sizes_read_as_in_the_browser() {
        let b = [[10., 10.], [30., 10.], [30., 20.], [10., 20.]];
        assert_eq!(
            size(&b, true, [0.5, 1.0]),
            ("width × height", "20 × 5 mm".into())
        );
        let l = [[0., 0.], [3., 4.]];
        assert_eq!(size(&l, false, [1., 1.]), ("length", "5 mm".into()));
        let round = [[0., 0.], [5., 5.], [12., 0.]];
        assert_eq!(
            size(&round, true, [1., 1.]),
            ("longest diameter", "12 mm".into())
        );
    }
}
