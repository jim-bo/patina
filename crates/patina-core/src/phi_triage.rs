//! Triage and certification of a PHI review over many cases, from what is
//! already stored on each slide: its PHI check report (source `phi`) and
//! its review pairs (source `review`). Nothing here reads a file.
//!
//! **Triage** ([`triage`]) sorts every slide into one bucket, riskiest
//! first, so an agent or a person knows where to look:
//!
//! | Bucket | Meaning |
//! | --- | --- |
//! | `not_checked` | No PHI check yet |
//! | `writing` | The check saw possible writing or read text on the slide itself |
//! | `leak` | Metadata, the file name or an associated image (label, macro, thumbnail) was flagged: in a submission that a de-identification pipeline made, something it should have removed |
//! | `look` | An agent's triage could not settle something on the slide |
//! | `marks` | Only pen marks on the slide: one quick look each |
//! | `clean` | The check found nothing: sign off together |
//! | `signed_off` | Signed off by a person |
//!
//! A slide is in the riskier of two buckets: its check's, and the one its
//! agent's triage tier maps to ([`crate::review_triage`]: `text` with
//! `writing`, `look`, `pen` with `marks`, `none` with `clean`). An agent can
//! only move a slide up. The report keeps both, and says where they differ
//! on what is on the slide (`disagree`), so neither hides the other.
//!
//! A slide with both writing and a leak is `writing`. The report also groups
//! the leaks by kind and field across every slide (`leaks`), so a fault in
//! the pipeline shows once, with how many slides it touched, rather than on
//! every slide.
//!
//! **Certification** ([`certificate`]) lists every slide with what makes
//! its status checkable: the file's fingerprint as checked, the rules and
//! time of the check, the findings, the PHI status, who signed it off and
//! when, any second check and any de-identified copy. It says whether the
//! whole set is complete (every slide signed off). Values are the masked
//! ones the report keeps; real values never leave the slide's file.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::project::{KEY_PHI_REPORT, SOURCE_PHI, Slide};
use crate::review::{self, KEY_AT, KEY_BY};
use crate::review_sheet::{KEY_OUTCOME, KEY_SECOND, KEY_SECOND_AT, KEY_SECOND_BY};
use crate::review_triage::{self, Tier};

/// A slide's triage bucket, riskiest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Bucket {
    NotChecked,
    Writing,
    Leak,
    Look,
    Marks,
    Clean,
    SignedOff,
}

impl Bucket {
    pub const ALL: [Bucket; 7] = [
        Bucket::NotChecked,
        Bucket::Writing,
        Bucket::Leak,
        Bucket::Look,
        Bucket::Marks,
        Bucket::Clean,
        Bucket::SignedOff,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Bucket::NotChecked => "not_checked",
            Bucket::Writing => "writing",
            Bucket::Leak => "leak",
            Bucket::Look => "look",
            Bucket::Marks => "marks",
            Bucket::Clean => "clean",
            Bucket::SignedOff => "signed_off",
        }
    }
}

/// One finding as the stored report keeps it.
#[derive(Debug, Clone)]
struct Found {
    location: String,
    kind: String,
    severity: String,
}

/// The stored report's findings, or `None` when the slide was never checked.
fn findings(slide: &Slide) -> Option<(Value, Vec<Found>)> {
    let report: Value = slide
        .metadata
        .iter()
        .find(|kv| kv.source == SOURCE_PHI && kv.key == KEY_PHI_REPORT)
        .and_then(|kv| serde_json::from_str(&kv.value).ok())?;
    let list = report["findings"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|f| Found {
                    location: f["location"].as_str().unwrap_or_default().to_owned(),
                    kind: f["kind"].as_str().unwrap_or_default().to_owned(),
                    severity: f["severity"].as_str().unwrap_or_default().to_owned(),
                })
                .collect()
        })
        .unwrap_or_default();
    Some((report, list))
}

/// Where the check says that it could not search a multichannel slide for
/// ink, or not tell ink from its tissue: nobody has looked, so it is neither
/// clean nor marked.
pub const OVERVIEW_UNREAD: &str = "image/overview";

/// A finding on the slide itself (the overview pass): writing, a mark, or
/// that it could not be searched.
fn on_slide(f: &Found) -> bool {
    f.location.starts_with("image/overview/") || is_unread(f)
}

fn is_unread(f: &Found) -> bool {
    f.location == OVERVIEW_UNREAD
}

fn is_writing(f: &Found) -> bool {
    on_slide(f) && !is_mark(f) && !is_unread(f)
}

fn is_mark(f: &Found) -> bool {
    f.location.starts_with("image/overview/ink")
}

/// A location with its indexes taken out (`tiff/ifd[2]/tag 306` becomes
/// `tiff/ifd[]/tag 306`), so the same field on different pages and slides
/// counts once.
pub fn field_of(location: &str) -> String {
    let mut out = String::with_capacity(location.len());
    let mut in_index = false;
    for c in location.chars() {
        match c {
            '[' => {
                in_index = true;
                out.push('[');
            }
            ']' => {
                in_index = false;
                out.push(']');
            }
            _ if in_index => {}
            _ => out.push(c),
        }
    }
    out
}

/// The bucket an agent's tier maps to.
pub fn tier_bucket(t: Tier) -> Bucket {
    match t {
        Tier::Text => Bucket::Writing,
        Tier::Look => Bucket::Look,
        Tier::Pen => Bucket::Marks,
        Tier::None => Bucket::Clean,
    }
}

/// The bucket a slide is in: the riskier of its check's and its agent's
/// tier's. Signed off is signed off, whatever either said.
pub fn bucket(slide: &Slide) -> Bucket {
    let check = check_bucket(slide);
    match review_triage::of(slide) {
        Some(t) if check != Bucket::SignedOff => check.min(tier_bucket(t.tier)),
        _ => check,
    }
}

/// The riskiest bucket of a case: of its slides, and of the tier set for
/// the case as a whole while any of it is still in review.
pub fn case_bucket<'a>(slides: impl IntoIterator<Item = &'a Slide> + Clone) -> Option<Bucket> {
    let worst = slides.clone().into_iter().map(bucket).min()?;
    let set = review_triage::case_call(slides).and_then(|c| c.tier);
    Some(match set {
        Some(t) if worst != Bucket::SignedOff => worst.min(tier_bucket(t)),
        _ => worst,
    })
}

/// Where a checked slide's PHI check and its agent's triage differ on what
/// is on the slide itself (metadata and labels are the check's alone):
/// which of the two saw more.
fn disagreement(slide: &Slide) -> Option<&'static str> {
    let agent = tier_bucket(review_triage::of(slide)?.tier);
    let (_, found) = findings(slide)?;
    let check = if found.iter().any(is_writing) {
        Bucket::Writing
    } else if found.iter().any(is_unread) {
        Bucket::Look
    } else if found.iter().any(is_mark) {
        Bucket::Marks
    } else {
        Bucket::Clean
    };
    match agent.cmp(&check) {
        std::cmp::Ordering::Less => Some("agent_saw_more"),
        std::cmp::Ordering::Equal => None,
        std::cmp::Ordering::Greater => Some("check_saw_more"),
    }
}

/// The bucket the stored PHI check alone puts a slide in.
pub fn check_bucket(slide: &Slide) -> Bucket {
    if review::pair(slide, KEY_OUTCOME).is_some() {
        return Bucket::SignedOff;
    }
    let Some((_, found)) = findings(slide) else {
        return Bucket::NotChecked;
    };
    if found.iter().any(is_writing) {
        Bucket::Writing
    } else if found.iter().any(|f| !on_slide(f)) {
        Bucket::Leak
    } else if found.iter().any(is_unread) {
        Bucket::Look
    } else if !found.is_empty() {
        Bucket::Marks
    } else {
        Bucket::Clean
    }
}

/// Sort a project's slides into buckets, by case, with the leaks grouped
/// by field. `phi` gives each slide's PHI status by id (slides not in it
/// are left without one). At most `examples` slide names are listed per
/// leak.
pub fn triage(slides: &[Slide], phi: &BTreeMap<String, String>, examples: usize) -> Value {
    let mut counts: BTreeMap<Bucket, usize> = Bucket::ALL.iter().map(|b| (*b, 0)).collect();
    let mut cases: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut by_case: BTreeMap<String, Vec<&Slide>> = BTreeMap::new();
    let (mut triaged, mut agent_more, mut check_more) = (0, 0, 0);
    // (kind, field) -> (slides, example names)
    let mut leaks: BTreeMap<(String, String), (usize, Vec<String>)> = BTreeMap::new();
    for s in slides {
        let b = bucket(s);
        *counts.entry(b).or_default() += 1;
        let found = findings(s).map(|(_, f)| f).unwrap_or_default();
        if b != Bucket::SignedOff {
            let mut seen = std::collections::BTreeSet::new();
            for f in found.iter().filter(|f| !on_slide(f)) {
                let k = (f.kind.clone(), field_of(&f.location));
                if seen.insert(k.clone()) {
                    let e = leaks.entry(k).or_default();
                    e.0 += 1;
                    if e.1.len() < examples {
                        e.1.push(s.name.clone());
                    }
                }
            }
        }
        let case = crate::work::case_of(s);
        by_case.entry(case.clone()).or_default().push(s);
        let mut kinds: Vec<&str> = found.iter().map(|f| f.kind.as_str()).collect();
        kinds.sort_unstable();
        kinds.dedup();
        let high = found.iter().filter(|f| f.severity == "high").count();
        let mut row = json!({
            "id": s.id,
            "name": s.name,
            "bucket": b.id(),
            "findings": found.len(),
            "high": high,
            "kinds": kinds,
        });
        if let Some(t) = review_triage::of(s) {
            triaged += 1;
            row["check"] = json!(check_bucket(s));
            row["agent"] = json!({ "tier": t.tier, "why": t.why });
            if let Some(d) = disagreement(s) {
                row["disagree"] = json!(d);
                if d == "agent_saw_more" {
                    agent_more += 1;
                } else {
                    check_more += 1;
                }
            }
        }
        if let Some(p) = phi.get(&s.id) {
            row["phi"] = json!(p);
        }
        cases.entry(case).or_default().push(row);
    }
    let mut case_list: Vec<(Bucket, String, Vec<Value>)> = cases
        .into_iter()
        .map(|(c, rows)| {
            let b = case_bucket(by_case[&c].iter().copied()).unwrap_or(Bucket::Clean);
            (b, c, rows)
        })
        .collect();
    // Riskiest cases first, then by name.
    case_list.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut case_counts: BTreeMap<Bucket, usize> = Bucket::ALL.iter().map(|b| (*b, 0)).collect();
    for (b, _, _) in &case_list {
        *case_counts.entry(*b).or_default() += 1;
    }
    let mut leak_list: Vec<Value> = leaks
        .into_iter()
        .map(|((kind, field), (n, ex))| json!({ "kind": kind, "field": field, "slides": n, "examples": ex }))
        .collect();
    leak_list.sort_by(|a, b| b["slides"].as_u64().cmp(&a["slides"].as_u64()));
    let as_map = |m: &BTreeMap<Bucket, usize>| -> Value {
        Value::Object(
            m.iter()
                .map(|(b, n)| (b.id().to_owned(), json!(n)))
                .collect(),
        )
    };
    json!({
        "slides": slides.len(),
        "cases": case_list.len(),
        "buckets": as_map(&counts),
        "case_buckets": as_map(&case_counts),
        "agent": {
            "triaged": triaged,
            "not_triaged": slides.len() - triaged,
            "agent_saw_more": agent_more,
            "check_saw_more": check_more,
        },
        "leaks": leak_list,
        "by_case": case_list
            .into_iter()
            .map(|(b, c, rows)| json!({ "case": c, "bucket": b.id(), "slides": rows }))
            .collect::<Vec<_>>(),
    })
}

/// Columns of the certificate's CSV, in order.
pub const CERTIFICATE_COLUMNS: [&str; 29] = [
    "case",
    "slide_id",
    "name",
    "file_size",
    "file_head_sha256",
    "checked_at",
    "rules",
    "findings",
    "phi",
    "outcome",
    "signed_by",
    "signed_at",
    "second_check",
    "second_by",
    "second_at",
    "copy_slide",
    "is_copy",
    "blackouts",
    "file_changed",
    "triage_tier",
    "triage_by",
    "triage_at",
    "suggestions_accepted",
    "suggestions_overruled",
    "case_approval",
    "sign_off_carried",
    "copy_made_by",
    "copy_made_at",
    "copy_out_of_date",
];

/// How the person's answers compare with an agent's suggestions on the
/// slide: (answered as suggested, answered otherwise). Suggestions on items
/// with no answer count as neither.
fn suggestions_taken(s: &Slide) -> (usize, usize) {
    let answers = crate::review_sheet::answers(s);
    let (mut accepted, mut overruled) = (0, 0);
    for (k, g) in crate::review_sheet::suggestions(s) {
        match answers.get(&k) {
            Some(a) if *a == g.answer => accepted += 1,
            Some(_) => overruled += 1,
            None => {}
        }
    }
    (accepted, overruled)
}

/// Every slide with what makes its PHI status checkable, and whether the
/// set is complete (every slide signed off, none still needing a copy
/// without one, every blacked-out copy confirmed by a second person). Copies
/// that are out of date are counted and named, and need nothing more.
/// `phi` is each slide's PHI status by id.
pub fn certificate(slides: &[Slide], phi: &BTreeMap<String, String>) -> Value {
    let mut rows = Vec::with_capacity(slides.len());
    let (mut signed, mut copies_missing, mut unchecked, mut outdated) = (0, 0, 0, 0);
    let (mut triaged, mut with_case) = (0, 0);
    for s in slides {
        let report = findings(s);
        let file = report.as_ref().map(|(r, _)| r["file"].clone());
        let outcome = review::pair(s, KEY_OUTCOME).unwrap_or_default();
        let copy_slide = review::pair(s, crate::review_sheet::KEY_COPY_SLIDE).unwrap_or_default();
        if !outcome.is_empty() {
            signed += 1;
            if outcome == "contains_phi" && !crate::work::has_copy(s) {
                copies_missing += 1;
            }
        }
        let out_of_date = crate::review_sheet::copy_out_of_date(s);
        if out_of_date.is_some() {
            outdated += 1;
        } else if crate::review_sheet::blackouts_unchecked(s) {
            unchecked += 1;
        }
        let p = |k: &str| review::pair(s, k).unwrap_or_default().to_owned();
        // Nobody signed such a copy itself off: its original's signer stands.
        let copied = crate::review_sheet::copy_origin(s).filter(|c| !c.signed_itself);
        let (signed_by, signed_at) = match &copied {
            _ if outcome.is_empty() => Default::default(),
            Some(c) => (
                c.signed_by.clone().unwrap_or_default(),
                c.signed_at.clone().unwrap_or_default(),
            ),
            None => (p(KEY_BY), p(KEY_AT)),
        };
        let triage = review_triage::of(s);
        let (accepted, overruled) = suggestions_taken(s);
        let approved = !outcome.is_empty()
            && review::pair(s, crate::case_approval::KEY_APPROVED) == Some("true");
        if triage.is_some() {
            triaged += 1;
        }
        if approved {
            with_case += 1;
        }
        let row = json!({
            "case": crate::work::case_of(s),
            "slide_id": s.id,
            "name": s.name,
            "file_size": file.as_ref().and_then(|f| f["size"].as_u64()),
            "file_head_sha256": file.as_ref().and_then(|f| f["head_sha256"].as_str().map(str::to_owned)),
            "checked_at": report.as_ref().and_then(|(r, _)| r["checked_at"].as_str().map(str::to_owned)),
            "rules": report
                .as_ref()
                .and_then(|(r, _)| r["rules_version"].as_str().map(str::to_owned))
                .or_else(|| {
                    s.metadata
                        .iter()
                        .find(|kv| kv.source == SOURCE_PHI && kv.key == crate::phi_rules::KEY_RULES)
                        .map(|kv| kv.value.clone())
                }),
            "findings": report.as_ref().map(|(_, f)| f.len()),
            "phi": phi.get(&s.id).cloned().unwrap_or_else(|| "unknown".into()),
            "outcome": outcome,
            "signed_by": signed_by,
            "signed_at": signed_at,
            "second_check": p(KEY_SECOND),
            "second_by": p(KEY_SECOND_BY),
            "second_at": p(KEY_SECOND_AT),
            "copy_slide": copy_slide,
            "is_copy": !p("review.copy_profile").is_empty(),
            // Regions blacked out in this copy.
            "blackouts": crate::review_sheet::copy_blackouts(s),
            // Filled in by whoever can read the files (`mark_changed`).
            "file_changed": Value::Null,
            "triage_tier": triage.as_ref().map(|t| t.tier),
            "triage_by": triage.as_ref().map(|t| t.author.describe()),
            "triage_at": triage.as_ref().map(|t| t.author.at.clone()),
            "suggestions_accepted": accepted,
            "suggestions_overruled": overruled,
            "case_approval": approved,
            "sign_off_carried": copied.is_some(),
            "copy_made_by": copied.as_ref().and_then(|c| c.made_by.clone()),
            "copy_made_at": copied.as_ref().and_then(|c| c.made_at.clone()),
            "copy_out_of_date": out_of_date,
        });
        rows.push(row);
    }
    rows.sort_by(|a, b| {
        (a["case"].as_str(), a["name"].as_str()).cmp(&(b["case"].as_str(), b["name"].as_str()))
    });
    json!({
        "slides": slides.len(),
        "signed_off": signed,
        "not_signed_off": slides.len() - signed,
        "copies_missing": copies_missing,
        "blackouts_unchecked": unchecked,
        "copies_out_of_date": outdated,
        "triaged": triaged,
        "approved_with_case": with_case,
        "complete": signed == slides.len()
            && copies_missing == 0
            && unchecked == 0
            && !slides.is_empty(),
        "rows": rows,
    })
}

/// Record, on a certificate, which slides' files changed since their
/// check (slide id to reason): such a set is not complete until they are
/// checked and signed off again.
pub fn mark_changed(cert: &mut Value, changed: &BTreeMap<String, String>) {
    let mut n = 0;
    if let Some(rows) = cert["rows"].as_array_mut() {
        for r in rows {
            let id = r["slide_id"].as_str().unwrap_or_default().to_owned();
            match changed.get(&id) {
                Some(why) => {
                    r["file_changed"] = json!(why);
                    n += 1;
                }
                None => r["file_changed"] = json!(""),
            }
        }
    }
    cert["verified"] = json!(true);
    cert["files_changed"] = json!(n);
    if n > 0 {
        cert["complete"] = json!(false);
    }
}

/// The certificate's rows as CSV text, with [`CERTIFICATE_COLUMNS`].
pub fn certificate_csv(cert: &Value) -> String {
    let mut out = CERTIFICATE_COLUMNS.join(",");
    out.push('\n');
    for r in cert["rows"].as_array().into_iter().flatten() {
        let cells: Vec<String> = CERTIFICATE_COLUMNS
            .iter()
            .map(|c| {
                let v = match &r[*c] {
                    Value::Null => String::new(),
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                csv_cell(&v)
            })
            .collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

pub(crate) fn csv_cell(v: &str) -> String {
    // A leading = + - @ would be a formula in a spreadsheet.
    let v = if v.starts_with(['=', '+', '-', '@']) {
        format!("'{v}")
    } else {
        v.to_owned()
    };
    if v.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;

    fn slide(id: &str, case: &str, report: Option<Value>, review: &[(&str, &str)]) -> Slide {
        let mut s = Slide {
            id: id.into(),
            name: format!("{id}.ome.zarr"),
            ..Default::default()
        };
        s.metadata.push(KeyValue {
            key: crate::setup::CASE_KEY.into(),
            value: case.into(),
            source: String::new(),
        });
        if let Some(r) = report {
            s.metadata.push(KeyValue {
                key: KEY_PHI_REPORT.into(),
                value: r.to_string(),
                source: SOURCE_PHI.into(),
            });
        }
        for (k, v) in review {
            s.metadata.push(KeyValue {
                key: (*k).into(),
                value: (*v).into(),
                source: review::SOURCE.into(),
            });
        }
        s
    }

    fn report(findings: &[(&str, &str, &str)]) -> Value {
        json!({
            "checked_at": "2026-12-18T10:00:00Z",
            "rules_version": "2026-12-15.1+site:submission-2026-12-18.1",
            "file": {"size": 1234, "head_sha256": "ab12"},
            "findings": findings.iter().map(|(l, k, s)| json!({"location": l, "kind": k, "severity": s})).collect::<Vec<_>>(),
        })
    }

    fn set() -> Vec<Slide> {
        vec![
            slide(
                "he1",
                "C1",
                Some(report(&[("image/label/present", "label-image", "medium")])),
                &[],
            ),
            slide("mif1", "C1", Some(report(&[])), &[]),
            slide(
                "he2",
                "C2",
                Some(report(&[("image/overview/ink[0]", "pen-mark", "low")])),
                &[],
            ),
            slide(
                "he3",
                "C3",
                Some(report(&[
                    ("image/overview/writing[0]", "possible-writing", "medium"),
                    ("image/label/present", "label-image", "medium"),
                ])),
                &[],
            ),
            slide("mif3", "C3", None, &[]),
            slide(
                "he4",
                "C4",
                Some(report(&[])),
                &[
                    (KEY_OUTCOME, "deidentified"),
                    (KEY_BY, "alex"),
                    (KEY_AT, "2026-12-18T11:00:00Z"),
                ],
            ),
            slide(
                "he5",
                "C5",
                Some(report(&[
                    ("tiff/ifd[0]/tag 306", "date", "high"),
                    ("tiff/ifd[1]/tag 306", "date", "high"),
                ])),
                &[],
            ),
        ]
    }

    #[test]
    fn slides_fall_in_the_riskiest_bucket() {
        let s = set();
        let b: Vec<Bucket> = s.iter().map(bucket).collect();
        assert_eq!(
            b,
            [
                Bucket::Leak,
                Bucket::Clean,
                Bucket::Marks,
                Bucket::Writing,
                Bucket::NotChecked,
                Bucket::SignedOff,
                Bucket::Leak
            ]
        );
    }

    #[test]
    fn triage_groups_cases_and_leaks() {
        let t = triage(&set(), &BTreeMap::new(), 5);
        assert_eq!(t["buckets"]["leak"], 2);
        assert_eq!(t["buckets"]["clean"], 1);
        // C3 has a slide not checked: the riskiest case comes first.
        assert_eq!(t["by_case"][0]["case"], "C3");
        assert_eq!(t["by_case"][0]["bucket"], "not_checked");
        assert_eq!(t["case_buckets"]["signed_off"], 1);
        // The label left in two slides is one leak; the date field on two
        // pages of one slide counts that slide once.
        let leaks = t["leaks"].as_array().unwrap();
        let label = leaks.iter().find(|l| l["kind"] == "label-image").unwrap();
        assert_eq!(label["slides"], 2);
        assert_eq!(label["field"], "image/label/present");
        let date = leaks.iter().find(|l| l["kind"] == "date").unwrap();
        assert_eq!(
            (date["slides"].as_u64(), date["field"].as_str()),
            (Some(1), Some("tiff/ifd[]/tag 306"))
        );
    }

    #[test]
    fn an_agents_tier_moves_a_slide_up_and_never_down() {
        let tier = |t: &str| json!({"tier": t, "why": "w", "agent": "a", "model": "m"}).to_string();
        let mark = ("image/overview/ink[0]", "pen-mark", "low");
        let k = review_triage::KEY_TRIAGE;
        let s = vec![
            slide("clean", "C1", Some(report(&[])), &[]),
            // Fluorescence: the check finds nothing, the agent does.
            slide("mif", "C2", Some(report(&[])), &[(k, &tier("look"))]),
            slide("he", "C3", Some(report(&[mark])), &[(k, &tier("none"))]),
            slide("new", "C4", None, &[(k, &tier("none"))]),
            slide(
                "done",
                "C5",
                Some(report(&[])),
                &[(k, &tier("text")), (KEY_OUTCOME, "deidentified")],
            ),
            slide("same", "C6", Some(report(&[mark])), &[(k, &tier("pen"))]),
            // Not searched for ink: a person looks, whatever the agent says.
            slide(
                "unread",
                "C7",
                Some(report(&[(OVERVIEW_UNREAD, "overview-unread", "medium")])),
                &[(k, &tier("none"))],
            ),
        ];
        let b: Vec<Bucket> = s.iter().map(bucket).collect();
        assert_eq!(
            b,
            [
                Bucket::Clean,
                Bucket::Look,
                Bucket::Marks,
                Bucket::NotChecked,
                Bucket::SignedOff,
                Bucket::Marks,
                Bucket::Look
            ]
        );
        let t = triage(&s, &BTreeMap::new(), 5);
        let order: Vec<&str> = t["by_case"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["case"].as_str().unwrap())
            .collect();
        assert_eq!(order, ["C4", "C2", "C7", "C3", "C6", "C1", "C5"]);
        let mif = &t["by_case"][1]["slides"][0];
        assert_eq!(mif["check"], "clean", "{mif}");
        assert_eq!(mif["agent"]["tier"], "look", "{mif}");
        assert_eq!(mif["disagree"], "agent_saw_more", "{mif}");
        assert_eq!(t["by_case"][2]["slides"][0]["disagree"], "check_saw_more");
        assert_eq!(t["by_case"][3]["slides"][0]["disagree"], "check_saw_more");
        assert!(t["by_case"][4]["slides"][0]["disagree"].is_null());
        assert_eq!(t["agent"]["not_triaged"], 1);
        assert_eq!(t["agent"]["agent_saw_more"], 2);
        // A tier set for the case as a whole counts too.
        let c = review_triage::KEY_CASE_TRIAGE;
        let call = json!({"tier": "text", "summary": "s", "agent": "a", "model": "m"}).to_string();
        let one = [slide("x", "C", Some(report(&[])), &[(c, &call)])];
        assert_eq!(case_bucket(&one), Some(Bucket::Writing));
    }

    #[test]
    fn the_certificate_lists_each_slide_and_says_when_it_is_complete() {
        let phi = BTreeMap::from([("he4".to_owned(), "deidentified".to_owned())]);
        let c = certificate(&set(), &phi);
        assert_eq!(c["slides"], 7);
        assert_eq!(c["signed_off"], 1);
        assert_eq!(c["complete"], false);
        let he4 = c["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["slide_id"] == "he4")
            .unwrap();
        assert_eq!(he4["signed_by"], "alex");
        assert_eq!(he4["sign_off_carried"], false);
        assert_eq!(he4["phi"], "deidentified");
        assert_eq!(he4["file_head_sha256"], "ab12");
        assert_eq!(he4["rules"], "2026-12-15.1+site:submission-2026-12-18.1");
        let csv = certificate_csv(&c);
        assert!(csv.starts_with("case,slide_id,name,"));
        assert_eq!(csv.lines().count(), 8);

        let done = vec![slide(
            "a",
            "C",
            Some(report(&[])),
            &[(KEY_OUTCOME, "deidentified")],
        )];
        let mut c = certificate(&done, &BTreeMap::new());
        assert_eq!(c["complete"], true);
        mark_changed(
            &mut c,
            &BTreeMap::from([("a".to_owned(), "its size changed".to_owned())]),
        );
        assert_eq!(
            (c["complete"].as_bool(), c["files_changed"].as_u64()),
            (Some(false), Some(1))
        );
        assert!(certificate_csv(&c).contains("its size changed"));

        let done = vec![slide(
            "a",
            "C",
            Some(report(&[])),
            &[(KEY_OUTCOME, "deidentified")],
        )];
        assert_eq!(certificate(&done, &BTreeMap::new())["complete"], true);
        let needs_copy = vec![slide(
            "a",
            "C",
            Some(report(&[])),
            &[(KEY_OUTCOME, "contains_phi")],
        )];
        let c = certificate(&needs_copy, &BTreeMap::new());
        assert_eq!(
            (c["complete"].as_bool(), c["copies_missing"].as_u64()),
            (Some(false), Some(1))
        );

        // A blacked-out copy counts once a second person confirmed it.
        let copy = |second: &str| {
            let s = slide(
                "a",
                "C",
                Some(report(&[])),
                &[
                    (KEY_OUTCOME, "deidentified"),
                    ("review.copy_profile", "patina-basic-1"),
                    (crate::review_sheet::KEY_COPY_BLACKOUTS, "2"),
                    (KEY_SECOND, second),
                ],
            );
            certificate(&[s], &BTreeMap::new())
        };
        let c = copy("");
        assert_eq!(
            (c["complete"].as_bool(), c["blackouts_unchecked"].as_u64()),
            (Some(false), Some(1))
        );
        assert_eq!(c["rows"][0]["blackouts"], 2);
        assert_eq!(copy("confirmed")["complete"], true);
    }

    #[test]
    fn the_certificate_says_what_the_agent_did_and_how_it_was_approved() {
        let sug = |a: &str| json!({"answer": a, "why": "w", "by": "bot"});
        let s = slide(
            "a",
            "C",
            Some(report(&[])),
            &[
                (
                    review_triage::KEY_TRIAGE,
                    r#"{"tier": "pen", "why": "a ring", "agent": "bot", "model": "m1", "at": "2026-12-22T01:00:00Z"}"#,
                ),
                (
                    crate::review_sheet::KEY_SUGGESTIONS,
                    &json!({"k1": sug("keep"), "k2": sug("keep"), "k3": sug("keep")}).to_string(),
                ),
                (
                    crate::review_sheet::KEY_ITEMS,
                    r#"{"k1": "keep", "k2": "strip"}"#,
                ),
                (KEY_OUTCOME, "deidentified"),
                (crate::case_approval::KEY_APPROVED, "true"),
            ],
        );
        let c = certificate(&[s, slide("b", "D", None, &[])], &BTreeMap::new());
        let r = &c["rows"][0];
        assert_eq!(r["triage_tier"], "pen", "{r}");
        assert!(r["triage_by"].as_str().unwrap().contains("m1"), "{r}");
        assert_eq!(r["triage_at"], "2026-12-22T01:00:00Z", "{r}");
        assert_eq!(
            (&r["suggestions_accepted"], &r["suggestions_overruled"]),
            (&json!(1), &json!(1)),
            "{r}"
        );
        assert_eq!(r["case_approval"], true, "{r}");
        assert_eq!(
            (&c["triaged"], &c["approved_with_case"]),
            (&json!(1), &json!(1))
        );
        let none = &c["rows"][1];
        assert!(none["triage_tier"].is_null(), "{none}");
        assert_eq!(none["case_approval"], false, "{none}");
        let csv = certificate_csv(&c);
        assert!(
            csv.lines()
                .next()
                .unwrap()
                .contains("suggestions_overruled,case_approval,")
        );
        assert!(
            csv.lines().nth(1).unwrap().ends_with(",1,1,true,false,,,"),
            "{csv}"
        );
    }

    #[test]
    fn csv_cells_are_quoted_and_never_formulas() {
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(csv_cell("plain"), "plain");
    }
}
