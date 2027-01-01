//! Review queues, as data: a project's slides that carry one tag, in a fixed
//! order, each with at most one decision. The desktop viewer
//! (`patina-app`'s review panel and commands) and the server
//! (`/api/v1/projects/{p}/review` and its MCP tools) both read and write a
//! review through these definitions, so a review started in one can be
//! resumed in the other. See `docs/review.md`.
//!
//! Everything is kept as slide key-value pairs from the source `review`:
//! the queue order and, once decided, the decision, note, who and when.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::project::Slide;

/// The metadata source review pairs are recorded under.
pub const SOURCE: &str = "review";
pub const KEY_DECISION: &str = "review.decision";
pub const KEY_NOTE: &str = "review.note";
pub const KEY_BY: &str = "review.by";
pub const KEY_AT: &str = "review.at";
pub const KEY_ORDER: &str = "review.order";
/// The tag a queue uses when none is given.
pub const DEFAULT_TAG: &str = "needs-review";

/// A tag as people read it: [`DEFAULT_TAG`] says what the review is for, or it
/// passes for the outcome of slide QC. `web-shell/src/lib/phi.js` has the
/// same for the browser.
pub fn tag_words(tag: &str) -> String {
    if tag.eq_ignore_ascii_case(DEFAULT_TAG) {
        format!("{tag} (patient information)")
    } else {
        tag.to_owned()
    }
}
/// Annotations of this class are exported as redaction regions.
pub const REDACT_CLASS: &str = "Redact";
/// The class given to imported candidate regions that have none.
pub const CANDIDATE_CLASS: &str = "Candidate";
/// Colours of the classes a review slide is given, if it lacks them.
pub const REVIEW_CLASSES: [(&str, [u8; 3]); 2] = [
    (REDACT_CLASS, [230, 40, 40]),
    (CANDIDATE_CLASS, [240, 180, 0]),
];

/// The answers a reviewer can give, in panel and shortcut order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Decision {
    /// Marker ink only (circling, dots, arrows): nothing to redact.
    PenMark,
    /// Writing that must be redacted; draw `Redact` regions over it.
    Text,
    /// Nothing written on the slide.
    Clear,
    /// Needs a second look.
    Unsure,
}

impl Decision {
    pub const ALL: [Decision; 4] = [
        Decision::PenMark,
        Decision::Text,
        Decision::Clear,
        Decision::Unsure,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Decision::PenMark => "pen-mark",
            Decision::Text => "text",
            Decision::Clear => "clear",
            Decision::Unsure => "unsure",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Decision::PenMark => "Pen mark only",
            Decision::Text => "Text: redact",
            Decision::Clear => "Clear",
            Decision::Unsure => "Unsure",
        }
    }

    pub fn parse(s: &str) -> Option<Decision> {
        Decision::ALL.into_iter().find(|d| d.id() == s)
    }
}

/// A review pair (from the `review` source only, so a person's own
/// `review.*` pairs never count as decisions).
pub fn pair<'a>(slide: &'a Slide, key: &str) -> Option<&'a str> {
    slide
        .metadata
        .iter()
        .find(|kv| kv.source == SOURCE && kv.key == key)
        .map(|kv| kv.value.as_str())
}

pub fn decision(slide: &Slide) -> Option<Decision> {
    pair(slide, KEY_DECISION).and_then(Decision::parse)
}

pub fn order(slide: &Slide) -> Option<u64> {
    pair(slide, KEY_ORDER).and_then(|v| v.parse().ok())
}

/// The value of [`KEY_ORDER`] for the slide at `index` (from 0).
pub fn order_value(index: usize) -> String {
    format!("{:06}", index + 1)
}

/// The queue: slides with `tag`, by their recorded order, then name.
pub fn queue<'a>(slides: &'a [Slide], tag: &str) -> Vec<&'a Slide> {
    let mut q: Vec<&Slide> = slides
        .iter()
        .filter(|s| s.tags.iter().any(|t| t == tag))
        .collect();
    q.sort_by(|a, b| {
        (order(a).unwrap_or(u64::MAX), &a.name, &a.id).cmp(&(
            order(b).unwrap_or(u64::MAX),
            &b.name,
            &b.id,
        ))
    });
    q
}

/// Fix the queue order: slides that already have a place keep it (unless
/// `reshuffle`), and the rest go after them in the order `arrange` leaves
/// them in. Returns the `(slide id, order value)` pairs that must be
/// written for the recorded order to match.
pub fn plan_order(
    tagged: &[Slide],
    reshuffle: bool,
    arrange: impl FnOnce(&mut Vec<&Slide>),
) -> Vec<(String, String)> {
    let (mut kept, mut new): (Vec<&Slide>, Vec<&Slide>) = tagged
        .iter()
        .partition(|s| order(s).is_some() && !reshuffle);
    kept.sort_by_key(|s| (order(s), s.name.clone()));
    arrange(&mut new);
    kept.iter()
        .chain(new.iter())
        .enumerate()
        .filter_map(|(i, s)| {
            let want = order_value(i);
            (pair(s, KEY_ORDER) != Some(want.as_str())).then(|| (s.id.clone(), want))
        })
        .collect()
}

/// Decided and remaining counts, and the count per decision.
pub fn counts(queue: &[&Slide]) -> (BTreeMap<&'static str, usize>, usize) {
    let mut counts: BTreeMap<&str, usize> = Decision::ALL.iter().map(|d| (d.id(), 0)).collect();
    for s in queue {
        if let Some(d) = decision(s) {
            *counts.entry(d.id()).or_default() += 1;
        }
    }
    let decided = counts.values().sum();
    (counts, decided)
}

/// Index of the next slide after `from` (wrapping) with no decision.
pub fn next_undecided(queue: &[&Slide], from: Option<usize>) -> Option<usize> {
    let n = queue.len();
    let start = from.map_or(0, |i| i + 1);
    (0..n)
        .map(|k| (start + k) % n)
        .find(|&i| decision(queue[i]).is_none())
}

/// The pairs recording `decision` by `by` at `at`, with an optional note.
pub fn decision_pairs(
    decision: Decision,
    by: &str,
    at: Option<String>,
    note: Option<String>,
) -> Vec<(String, String)> {
    let mut pairs = vec![
        (KEY_DECISION.to_owned(), decision.id().to_owned()),
        (KEY_BY.to_owned(), by.to_owned()),
    ];
    if let Some(t) = at {
        pairs.push((KEY_AT.to_owned(), t));
    }
    if let Some(n) = note {
        pairs.push((KEY_NOTE.to_owned(), n));
    }
    pairs
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

/// Every queue slide's decision as CSV, one row per slide in queue order.
pub fn decisions_csv(queue: &[&Slide]) -> String {
    let mut out = String::from("order,slide_id,slide,uri,decision,note,decided_by,decided_at\n");
    for (i, s) in queue.iter().enumerate() {
        let row = [
            (i + 1).to_string(),
            s.id.clone(),
            s.name.clone(),
            s.uri.clone(),
            decision(s).map_or(String::new(), |d| d.id().to_owned()),
            pair(s, KEY_NOTE).unwrap_or_default().to_owned(),
            pair(s, KEY_BY).unwrap_or_default().to_owned(),
            pair(s, KEY_AT).unwrap_or_default().to_owned(),
        ];
        out += &row
            .iter()
            .map(|f| csv_field(f))
            .collect::<Vec<_>>()
            .join(",");
        out.push('\n');
    }
    out
}

/// A GeoJSON feature's class name.
pub fn class_of(f: &Value) -> Option<&str> {
    f["properties"]["classification"]["name"].as_str()
}

pub fn is_redaction(f: &Value) -> bool {
    class_of(f).is_some_and(|c| c.eq_ignore_ascii_case(REDACT_CLASS))
}

/// A slide's `Redact` features, and the marks its decision sheet answered
/// `redact` ([`crate::review_sheet`]), each naming its slide in
/// `properties.slide` and `properties.slide_id`.
pub fn slide_redactions(slide: &Slide, features: &Value) -> Vec<Value> {
    let marks = crate::review_sheet::redacted_marks(slide);
    features["features"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| {
            is_redaction(f)
                || crate::review_sheet::feature_id(f).is_some_and(|id| marks.contains(&id))
        })
        .map(|f| {
            let mut f = f.clone();
            f["properties"]["slide"] = json!(slide.name);
            f["properties"]["slide_id"] = json!(slide.id);
            f
        })
        .collect()
}

/// Candidate features from a GeoJSON FeatureCollection, a single Feature or
/// a list of Features: those without a class become `Candidate`, and the
/// review classes get their colours when none is given.
pub fn candidate_features(new: &Value) -> Result<Vec<Value>, String> {
    let list = match new {
        Value::Array(a) => a.clone(),
        v => match v["type"].as_str() {
            Some("FeatureCollection") => v["features"].as_array().cloned().unwrap_or_default(),
            Some("Feature") => vec![v.clone()],
            _ => return Err("not GeoJSON features".into()),
        },
    };
    let mut out = Vec::with_capacity(list.len());
    for mut f in list {
        if f["type"] != "Feature" {
            return Err("not GeoJSON features".into());
        }
        if class_of(&f).is_none() {
            f["properties"]["classification"] = json!({"name": CANDIDATE_CLASS});
        }
        let class = f["properties"]["classification"].clone();
        if class.get("color").is_none()
            && class.get("colorRGB").is_none()
            && let Some((_, rgb)) = REVIEW_CLASSES
                .iter()
                .find(|(n, _)| Some(*n) == class_of(&f))
        {
            f["properties"]["classification"]["color"] = json!(rgb);
        }
        out.push(f);
    }
    Ok(out)
}

/// A slide's saved features with earlier `Candidate` boxes replaced by
/// `new`. Boxes a reviewer reclassified (to `Redact`, say) are no longer
/// candidates and stay, and so do locked ones.
pub fn replace_candidates(saved: &Value, new: Vec<Value>) -> Value {
    let mut all: Vec<Value> = saved["features"].as_array().cloned().unwrap_or_default();
    all.retain(|f| class_of(f) != Some(CANDIDATE_CLASS) || crate::geojson::is_locked(f));
    all.extend(new);
    json!({"type": "FeatureCollection", "features": all})
}

/// How many `Candidate` boxes [`replace_candidates`] keeps because they are
/// locked.
pub fn locked_candidates(saved: &Value) -> usize {
    saved["features"].as_array().map_or(0, |all| {
        all.iter()
            .filter(|f| class_of(f) == Some(CANDIDATE_CLASS) && crate::geojson::is_locked(f))
            .count()
    })
}

/// File-name stems to look for a slide's candidates under: the whole name,
/// then without its last extension, then without all of them.
pub fn stems(name: &str) -> Vec<String> {
    let mut out = vec![name.to_owned()];
    if let Some((a, _)) = name.rsplit_once('.') {
        out.push(a.to_owned());
    }
    if let Some((a, _)) = name.split_once('.') {
        out.push(a.to_owned());
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    fn slide(id: &str, name: &str, tags: &[&str], pairs: &[(&str, &str)]) -> Slide {
        Slide {
            id: id.into(),
            name: name.into(),
            uri: format!("/slides/{name}"),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            metadata: pairs
                .iter()
                .map(|(k, v)| KeyValue {
                    key: (*k).into(),
                    value: (*v).into(),
                    source: SOURCE.into(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn the_review_tag_says_what_it_is_for() {
        assert_eq!(tag_words(DEFAULT_TAG), "needs-review (patient information)");
        assert_eq!(tag_words("QC"), "QC");
    }

    #[test]
    fn queue_keeps_tagged_slides_in_recorded_order() {
        let slides = vec![
            slide("1", "b", &["needs-review"], &[(KEY_ORDER, "000002")]),
            slide("2", "a", &["needs-review"], &[(KEY_ORDER, "000001")]),
            slide("3", "c", &["other"], &[]),
            slide("4", "0", &["needs-review"], &[]),
        ];
        let q: Vec<&str> = queue(&slides, "needs-review")
            .iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(q, ["2", "1", "4"]);
    }

    #[test]
    fn plan_order_keeps_places_and_appends_new_slides() {
        let slides = vec![
            slide("1", "b", &["q"], &[(KEY_ORDER, "000001")]),
            slide("2", "z", &["q"], &[]),
            slide("3", "a", &["q"], &[]),
        ];
        let plan = plan_order(&slides, false, |v| v.sort_by(|a, b| a.name.cmp(&b.name)));
        assert_eq!(
            plan,
            [
                ("3".to_owned(), "000002".to_owned()),
                ("2".to_owned(), "000003".to_owned())
            ]
        );
        let again = plan_order(&slides, true, |v| v.sort_by(|a, b| a.name.cmp(&b.name)));
        assert_eq!(again.len(), 3);
    }

    #[test]
    fn only_review_source_pairs_count() {
        let mut s = slide("1", "a", &["needs-review"], &[]);
        s.metadata.push(KeyValue {
            key: KEY_DECISION.into(),
            value: "clear".into(),
            source: "user".into(),
        });
        assert_eq!(decision(&s), None);
        s.metadata.push(KeyValue {
            key: KEY_DECISION.into(),
            value: "text".into(),
            source: SOURCE.into(),
        });
        assert_eq!(decision(&s), Some(Decision::Text));
    }

    #[test]
    fn next_undecided_wraps_and_skips_decided() {
        let slides = vec![
            slide(
                "1",
                "a",
                &["q"],
                &[(KEY_ORDER, "1"), (KEY_DECISION, "clear")],
            ),
            slide("2", "b", &["q"], &[(KEY_ORDER, "2")]),
            slide(
                "3",
                "c",
                &["q"],
                &[(KEY_ORDER, "3"), (KEY_DECISION, "text")],
            ),
        ];
        let q = queue(&slides, "q");
        assert_eq!(next_undecided(&q, Some(2)), Some(1));
        assert_eq!(next_undecided(&q, Some(1)), Some(1));
        assert_eq!(next_undecided(&q, None), Some(1));
    }

    #[test]
    fn csv_quotes_fields() {
        let slides = vec![slide(
            "1",
            "a,b",
            &["q"],
            &[(KEY_DECISION, "text"), (KEY_NOTE, "says \"OK\"")],
        )];
        let q = queue(&slides, "q");
        let csv = decisions_csv(&q);
        assert!(csv.contains("\"a,b\""), "{csv}");
        assert!(csv.contains("\"says \"\"OK\"\"\""), "{csv}");
        assert!(csv.lines().nth(1).unwrap().contains(",text,"));
    }

    #[test]
    fn candidates_get_a_class_and_replace_earlier_ones() {
        let new = candidate_features(&json!({
            "type": "FeatureCollection",
            "features": [{"type": "Feature", "geometry": null, "properties": {}}]
        }))
        .unwrap();
        assert_eq!(class_of(&new[0]), Some(CANDIDATE_CLASS));
        assert_eq!(
            new[0]["properties"]["classification"]["color"],
            json!([240, 180, 0])
        );
        let saved = json!({"type": "FeatureCollection", "features": [
            {"type": "Feature", "properties": {"classification": {"name": "Candidate"}}},
            {"type": "Feature", "properties": {"classification": {"name": "Redact"}}}
        ]});
        let out = replace_candidates(&saved, new);
        let classes: Vec<_> = out["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| class_of(f).unwrap())
            .collect();
        assert_eq!(classes, ["Redact", "Candidate"]);
        // #765: a locked one stays, whichever name the lock has.
        for lock in ["isLocked", "locked"] {
            let mut saved = saved.clone();
            saved["features"][0]["properties"][lock] = json!(true);
            assert_eq!(locked_candidates(&saved), 1);
            let out = replace_candidates(&saved, Vec::new());
            assert_eq!(out["features"].as_array().unwrap().len(), 2);
        }
        assert!(candidate_features(&json!({"type": "Point"})).is_err());
    }

    #[test]
    fn stems_try_names_without_extensions() {
        assert_eq!(
            stems("CASE_1_hne.ome.tiff"),
            ["CASE_1_hne.ome.tiff", "CASE_1_hne.ome", "CASE_1_hne"]
        );
        assert_eq!(stems("plain"), ["plain"]);
    }
}
