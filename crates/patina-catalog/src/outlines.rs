//! Outlines other people published for the catalog's scans: which masks and
//! radiotherapy contours (DICOM Segmentation and RT Structure Set series in
//! the Imaging Data Commons) belong to which scan, and what their publisher
//! says about them. Some people drew or corrected; others only a program
//! made, and are kept apart. The list is `catalog/tables/scan-outlines.tsv`,
//! written by `scripts/make-idc-entries.py outlines`; the sets it names are
//! in `catalog/lists/outline-sets.toml`.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const SETS: &str = include_str!("../../../catalog/lists/outline-sets.toml");

/// Who published a set, and what to know before trusting it.
#[derive(Debug, Deserialize)]
struct Set {
    id: String,
    name: String,
    #[serde(default)]
    note: String,
    /// Instead of `note`, for the files only a program made.
    #[serde(default)]
    software_note: String,
    doi: String,
    licence: String,
}

/// One published file of outlines on a scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanOutline {
    /// Where it is read: `idc:` or, for what may not be used commercially,
    /// `idc-nc:`, then its CRDC series UUID.
    pub source: String,
    /// The set it is from, as its publisher calls it.
    pub set: String,
    /// How it was made; empty if nobody says.
    pub made: String,
    /// Only a program made it: nobody drew or corrected it.
    pub software: bool,
    /// What it outlines, for one only a program made.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// What to know before trusting it; often nothing.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub doi: String,
    pub licence: String,
}

/// A row of the table.
struct Row {
    series: String,
    /// Which of the sets it is of.
    set: usize,
    made: String,
    title: String,
}

struct Table {
    sets: Vec<Set>,
    /// By the scan's CRDC series UUID, what people made first.
    of: BTreeMap<String, Vec<Row>>,
}

/// The table, read once: it is long, and every scan opened is looked up.
fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| read().expect("a list built in from the catalog folder"))
}

fn read() -> Result<Table, String> {
    #[derive(Deserialize)]
    struct Sets {
        set: Vec<Set>,
    }
    let Sets { set: sets } = toml::from_str(SETS).map_err(|e| e.to_string())?;
    let text = crate::table::builtin_text("scan-outlines.tsv").ok_or("no table")??;
    let mut lines = text.lines().filter(|l| !l.starts_with('#'));
    if lines.next() != Some("scan\tseries\tset\tmade\ttitle") {
        return Err("scan-outlines.tsv has other columns".into());
    }
    let mut of: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for l in lines {
        let [scan, series, set, made, title] = l.split('\t').collect::<Vec<_>>()[..] else {
            return Err(format!("scan-outlines.tsv: {l}"));
        };
        let i = (sets.iter().position(|s| s.id == set))
            .ok_or_else(|| format!("outline-sets.toml doesn't describe {set}"))?;
        of.entry(scan.to_owned()).or_default().push(Row {
            series: series.to_owned(),
            set: i,
            made: made.to_owned(),
            title: title.to_owned(),
        });
    }
    Ok(Table { sets, of })
}

/// How an outline was made, in words.
fn made(label: &str) -> &'static str {
    match label {
        "manual" => "drawn by hand",
        "semiautomatic" => "drawn with software help",
        "automatic" => "made by software",
        "unstated" => "",
        _ => "drawn partly by hand, partly by software",
    }
}

/// The outlines published for a scan, by the scan's CRDC series UUID: first
/// those people drew or corrected.
pub fn of_scan(scan: &str) -> Vec<ScanOutline> {
    let t = table();
    let rows = t.of.get(scan).map(Vec::as_slice).unwrap_or_default();
    rows.iter()
        .map(|r| {
            let set = &t.sets[r.set];
            let software = r.made == "automatic";
            let bucket = if set.licence.starts_with("CC BY-NC") {
                "idc-nc"
            } else {
                "idc"
            };
            let note = if software && !set.software_note.is_empty() {
                &set.software_note
            } else {
                &set.note
            };
            ScanOutline {
                source: format!("{bucket}:{}", r.series),
                set: set.name.clone(),
                made: made(&r.made).to_owned(),
                software,
                title: r.title.clone(),
                note: note.clone(),
                doi: set.doi.clone(),
                licence: set.licence.clone(),
            }
        })
        .collect()
}

/// How many files of outlines each scan has, by its CRDC series UUID.
pub fn counts() -> &'static BTreeMap<String, usize> {
    static COUNTS: OnceLock<BTreeMap<String, usize>> = OnceLock::new();
    COUNTS.get_or_init(|| {
        let all = table().of.iter();
        all.map(|(scan, rows)| (scan.clone(), rows.len())).collect()
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn a_scan_has_its_own_masks() {
        let (scan, n) = counts().iter().max_by_key(|(_, n)| **n).unwrap();
        let masks = of_scan(scan);
        assert_eq!(masks.len(), *n);
        assert_eq!(masks[0].set, "LIDC-IDRI nodules");
        assert_eq!(masks[0].made, "drawn by hand");
        assert!(masks.iter().all(|m| m.doi.starts_with("10.")));
        assert!(of_scan("not-a-scan").is_empty());
    }

    #[test]
    fn each_file_is_read_from_its_own_bucket() {
        let of = |set: &str| {
            let t = table();
            let is = |r: &Row| t.sets[r.set].id == set;
            let (scan, i) = (t.of.iter())
                .find_map(|(scan, rows)| Some((scan, rows.iter().position(is)?)))
                .unwrap();
            of_scan(scan).remove(i)
        };
        let o = of("nsclc_radiomics");
        assert!(o.source.starts_with("idc-nc:"), "{o:?}");
        assert_eq!(o.licence, "CC BY-NC 3.0");
        let o = of("eay131_tumor_annotations");
        assert!(o.source.starts_with("idc:"), "{o:?}");
    }

    #[test]
    fn what_only_software_made_is_told_apart_and_comes_last() {
        let all: Vec<_> = table().of.keys().map(|s| of_scan(s)).collect();
        assert!(all.iter().all(|o| o.is_sorted_by_key(|o| o.software)));
        assert!((all.iter().flatten()).all(|o| o.software != o.title.is_empty()));
        // The same set can hold both, and says so of each.
        let both = all.iter().find(|o| {
            let bamf = || o.iter().filter(|o| o.set == "BAMF AI annotations");
            bamf().any(|o| o.software) && bamf().any(|o| !o.software)
        });
        let both = both.expect("a scan with an AI mask and its correction");
        assert_ne!(both[0].note, both.last().unwrap().note);
    }

    /// patina.bio answers the same from lists of its own
    /// (deploy/cloudflare/test/catalog.test.js).
    #[test]
    fn the_site_and_the_apps_say_the_same() {
        let text = include_str!("../../../deploy/cloudflare/test/fixtures/scan-outlines.json");
        let want: serde_json::Value = serde_json::from_str(text).unwrap();
        let of = of_scan(want["scan"].as_str().unwrap());
        assert_eq!(serde_json::to_value(of).unwrap(), want["outlines"]);
    }

    #[test]
    fn scans_with_outlines_can_be_picked() {
        let e = crate::builtin()
            .into_iter()
            .find(|e| e.id == "prostate-mri-us-biopsy")
            .unwrap();
        let lock = crate::table::resolve_table(&e).unwrap();
        let rows = crate::slide_rows(&e, &lock);
        let q = crate::SlideQuery::parse("outlines:>0");
        let some = rows.iter().filter(|r| q.matches(r)).count();
        assert!(some > 1000 && some < rows.len(), "{some} of {}", rows.len());
    }

    #[test]
    fn every_outlined_scan_is_in_the_catalog() {
        let scans: BTreeSet<String> = crate::builtin()
            .iter()
            .filter_map(|e| crate::table::table(e).ok().flatten())
            .flat_map(|t| {
                t.rows
                    .iter()
                    .map(|r| t.get(r, "series").to_owned())
                    .collect::<Vec<_>>()
            })
            .collect();
        let lost: Vec<_> = counts().keys().filter(|s| !scans.contains(*s)).collect();
        assert!(lost.is_empty(), "{lost:?}");
    }
}
