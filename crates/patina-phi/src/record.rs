//! Keep a check's result with the slide in a project, through any
//! [`ProjectStore`] (local, server or a bulk import job):
//!
//! - key-value pairs under the source `phi`: the result, how many findings,
//!   when, with which rules, and the whole masked report;
//! - the tag `needs-review` on a flagged slide, so it joins the review queue;
//! - a `Candidate` box for each piece of writing or ink found on the slide
//!   itself, so the reviewer sees where to look. Boxes from an earlier check
//!   are replaced; boxes a reviewer reclassified are no longer candidates
//!   and stay.
//!
//! A clean check never removes `needs-review`: a person may have added it.

use patina_core::project::{ProjectId, ProjectStore, Slide, SlideId};
use serde_json::{Value, json};

use crate::{Report, Status};

/// Key-value source for the check's pairs.
pub const SOURCE: &str = patina_core::project::SOURCE_PHI;
pub const KEY_STATUS: &str = patina_core::project::KEY_PHI_CHECK;
pub const KEY_FINDINGS: &str = "PHI findings";
pub const KEY_CHECKED: &str = "PHI checked";
pub const KEY_RULES: &str = "PHI rules";
pub const KEY_REPORT: &str = patina_core::project::KEY_PHI_REPORT;
/// The review queue's default tag.
pub const REVIEW_TAG: &str = "needs-review";
/// The review queue's class for boxes a reviewer should look at.
pub const CANDIDATE_CLASS: &str = "Candidate";
const CANDIDATE_COLOR: [u8; 3] = [240, 180, 0];

/// What [`record`] changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Recorded {
    pub flagged: bool,
    /// Candidate boxes now on the slide from this check.
    pub candidates: usize,
    /// The slide's annotations were saved (new or removed boxes).
    pub annotations_changed: bool,
}

/// The pairs a report is kept as.
pub fn pairs(report: &Report) -> Vec<(String, String)> {
    vec![
        (KEY_STATUS.into(), report.status.as_str().into()),
        (KEY_FINDINGS.into(), report.findings.len().to_string()),
        (KEY_CHECKED.into(), report.checked_at.clone()),
        (KEY_RULES.into(), report.rules_version.clone()),
        (
            KEY_REPORT.into(),
            serde_json::to_string(report).unwrap_or_default(),
        ),
    ]
}

fn pair<'a>(slide: &'a Slide, key: &str) -> Option<&'a str> {
    slide
        .metadata
        .iter()
        .find(|kv| kv.source == SOURCE && kv.key == key)
        .map(|kv| kv.value.as_str())
}

/// The slide's last check result (`flagged`, `no_findings`), if it has been
/// checked.
pub fn status(slide: &Slide) -> Option<&str> {
    pair(slide, KEY_STATUS)
}

/// The slide's last report, if it has been checked.
pub fn stored_report(slide: &Slide) -> Option<Report> {
    serde_json::from_str(pair(slide, KEY_REPORT)?).ok()
}

/// The candidate boxes for a report's regions on the slide itself, as
/// GeoJSON features (QuPath's rectangle form, which Patina reads back as a
/// rectangle).
pub fn candidate_features(report: &Report) -> Vec<Value> {
    report
        .regions
        .iter()
        .filter(|r| r.image == "slide")
        .enumerate()
        .map(|(i, r)| {
            let [l, t, rt, b] = r.bbox;
            let (w, h) = (rt - l, b - t);
            let name = if r.kind == "ink" {
                "Pen mark".to_owned()
            } else if r.kind == "writing" {
                "Possible writing".to_owned()
            } else {
                format!("Writing: {}", r.excerpt)
            };
            json!({
                "type": "Feature",
                "id": format!("phi-{i}"),
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[l, t], [rt, t], [rt, b], [l, b], [l, t]]],
                },
                "properties": {
                    "objectType": "annotation",
                    "name": name,
                    "classification": { "name": CANDIDATE_CLASS, "color": CANDIDATE_COLOR },
                    "patina": { "shape": "rectangle", "box": [l, t, w, h] },
                    "phi": { "kind": r.kind, "excerpt": r.excerpt },
                },
            })
        })
        .collect()
}

/// True for a candidate box an earlier check added and nobody reclassified.
pub fn is_check_candidate(f: &Value) -> bool {
    f["properties"].get("phi").is_some()
        && f["properties"]["classification"]["name"].as_str() == Some(CANDIDATE_CLASS)
}

/// Keep `report` with `slide`: pairs, the review tag when flagged, and
/// candidate boxes for writing on the slide.
pub async fn record(
    store: &dyn ProjectStore,
    project: &ProjectId,
    slide: &SlideId,
    report: &Report,
) -> patina_core::Result<Recorded> {
    let ids = std::slice::from_ref(slide);
    store
        .set_metadata(project, ids, SOURCE, &pairs(report))
        .await?;
    let flagged = report.status == Status::Flagged;
    if flagged {
        store
            .tag_slides(project, ids, &[REVIEW_TAG.to_owned()], &[])
            .await?;
    }
    let new = candidate_features(report);
    let saved = store.load_annotations(project, slide).await?;
    let mut all = saved.features["features"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let before = all.len();
    all.retain(|f| !is_check_candidate(f));
    let removed = before != all.len();
    let candidates = new.len();
    let annotations_changed = removed || candidates > 0;
    if annotations_changed {
        all.extend(new);
        store
            .save_annotations(
                project,
                slide,
                json!({ "type": "FeatureCollection", "features": all }),
                saved.revision,
            )
            .await?;
    }
    Ok(Recorded {
        flagged,
        candidates,
        annotations_changed,
    })
}
