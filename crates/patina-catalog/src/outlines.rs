//! Outlines other people published for the catalog's scans: which masks
//! (DICOM Segmentation series in the Imaging Data Commons) belong to which
//! scan, and what their publisher says about them. The list is
//! `catalog/tables/scan-outlines.tsv`, written by
//! `scripts/make-idc-entries.py outlines`; it holds masks people drew or
//! corrected, not ones only a program made.

use std::collections::{BTreeMap, BTreeSet};

use crate::table::SlideTable;

const TABLE: &str = "scan-outlines.tsv";

/// A set's name, and what to know before trusting it.
const SETS: &[(&str, &str, &str)] = &[
    ("adrenal_acc_ki67_seg", "Adrenal-ACC-Ki67-Seg", ""),
    (
        "advanced_mri_breast_lesions",
        "Advanced-MRI-Breast-Lesions",
        "",
    ),
    (
        "bamf_aimi_annotations",
        "BAMF AI annotations",
        "AI drew these, then a person corrected them: a radiologist or a medical student.",
    ),
    ("c4kc_kits", "C4KC-KiTS", ""),
    (
        "colorectal_liver_metastases",
        "Colorectal-Liver-Metastases",
        "",
    ),
    ("ct_lymph_nodes", "CT Lymph Nodes", ""),
    (
        "dicom_lidc_idri_nodules",
        "LIDC-IDRI nodules",
        "Several radiologists outlined the same nodules, so one nodule can have several outlines.",
    ),
    (
        "fdg_pet_ct_lesions",
        "FDG-PET-CT-Lesions",
        "Half the studies are of people with no lesion, so nothing outlined is a result.",
    ),
    ("hcc_tace_seg", "HCC-TACE-Seg", ""),
    (
        "mediastinal_lymph_node_seg",
        "Mediastinal-Lymph-Node-SEG",
        "On many of these scans only some of the enlarged nodes are outlined.",
    ),
    ("pancreas_ct_seg", "Pancreas-CT", ""),
    (
        "prostate_mri_us_biopsy_dicom_annotations",
        "Prostate-MRI-US-Biopsy",
        "",
    ),
    ("psma_pet_ct_lesions", "PSMA-PET-CT-Lesions", ""),
    (
        "qin_prostate_repeatability",
        "QIN-PROSTATE-Repeatability",
        "",
    ),
    ("rcc_aid", "RCC-AID", ""),
    ("rider_lung_ct", "RIDER Lung CT", ""),
    ("rider_lungct_seg", "RIDER-LungCT-Seg", ""),
    ("spine_mets_ct_seg", "Spine-Mets-CT-SEG", ""),
];

/// One published mask of a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanOutline {
    /// The mask's CRDC series UUID.
    pub mask: String,
    /// The set it is from, as its publisher calls it.
    pub set: String,
    /// How it was made, by the file's own label.
    pub made: String,
    /// What to know before trusting it; often nothing.
    pub note: String,
    pub doi: String,
    pub licence: String,
}

fn table() -> SlideTable {
    crate::table::layer_table(TABLE).expect("a table built in from the catalog folder")
}

/// The file's label for how a mask was made, in words.
fn made(label: &str) -> &'static str {
    match label {
        "manual" => "drawn by hand",
        "semiautomatic" => "drawn with software help",
        _ => "drawn partly by hand, partly by software",
    }
}

/// The masks published for a scan, by the scan's CRDC series UUID.
pub fn of_scan(scan: &str) -> Vec<ScanOutline> {
    let t = table();
    t.rows
        .iter()
        .filter(|r| t.get(r, "scan") == scan)
        .map(|r| {
            let set = t.get(r, "set");
            let (name, note) = SETS
                .iter()
                .find(|s| s.0 == set)
                .map_or((set, ""), |s| (s.1, s.2));
            ScanOutline {
                mask: t.get(r, "series").to_owned(),
                set: name.to_owned(),
                made: made(t.get(r, "made")).to_owned(),
                note: note.to_owned(),
                doi: t.get(r, "doi").to_owned(),
                licence: t.get(r, "licence").to_owned(),
            }
        })
        .collect()
}

/// How many masks each scan has, by its CRDC series UUID.
pub fn counts() -> &'static BTreeMap<String, usize> {
    static COUNTS: std::sync::OnceLock<BTreeMap<String, usize>> = std::sync::OnceLock::new();
    COUNTS.get_or_init(|| {
        let t = table();
        let mut n = BTreeMap::new();
        for r in &t.rows {
            *n.entry(t.get(r, "scan").to_owned()).or_default() += 1;
        }
        n
    })
}

/// The sets the table names that this file does not describe.
#[doc(hidden)]
pub fn undescribed() -> BTreeSet<String> {
    let t = table();
    let known: BTreeSet<&str> = SETS.iter().map(|s| s.0).collect();
    t.rows
        .iter()
        .map(|r| t.get(r, "set"))
        .filter(|s| !known.contains(s))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_has_its_own_masks() {
        assert!(undescribed().is_empty(), "{:?}", undescribed());
        let (scan, n) = counts().iter().max_by_key(|(_, n)| **n).unwrap();
        let masks = of_scan(scan);
        assert_eq!(masks.len(), *n);
        assert_eq!(masks[0].set, "LIDC-IDRI nodules");
        assert_eq!(masks[0].made, "drawn by hand");
        assert!(masks.iter().all(|m| m.doi.starts_with("10.")));
        assert!(of_scan("not-a-scan").is_empty());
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
