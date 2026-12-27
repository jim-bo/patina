//! Scans of public studies in a project: which series it has and whose they
//! are. The images stay where they are published and are read from there;
//! nothing is copied. A server's own scans are in its DICOM archive instead.
//!
//! What works by patient ([`crate::clinical`]) takes a scan as a [`Slide`]
//! record that says so ([`as_images`], [`is_scan`]).

use serde::{Deserialize, Serialize};

use crate::project::{KeyValue, Slide};
use crate::setup::CASE_KEY;

/// The `reader` of a record that stands for a scan.
const SCAN: &str = "scan";

/// One series of a public study.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Scan {
    /// What the slice viewer opens: `idc:<series UUID>`, or `idc-nc:` and
    /// `idc-2:` for the Imaging Data Commons' other public buckets.
    pub key: String,
    /// The patient, as the study names them.
    pub case: String,
    pub name: String,
    /// `CT`, `MR`, `PT`...
    pub modality: String,
    /// How many images it has; 0 when not known.
    #[serde(default)]
    pub images: u32,
}

/// The scans a project has from one catalog dataset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ScanSet {
    /// The dataset's id. Adding from the same dataset again replaces the set.
    pub catalog: String,
    pub title: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub licence: String,
    #[serde(default)]
    pub citation: String,
    pub scans: Vec<Scan>,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: String,
}

impl ScanSet {
    pub fn check(&self) -> Result<(), String> {
        if self.catalog.trim().is_empty() {
            return Err("the scans need the id of their dataset".into());
        }
        match self.scans.iter().find(|s| !public(&s.key)) {
            Some(s) => Err(format!("{} is not a public series", s.key)),
            None => Ok(()),
        }
    }

    /// The set as a store keeps it: who first added it and when stays.
    pub fn stored(&self, replaces: Option<&ScanSet>, by: &str, now: &str) -> ScanSet {
        let mut s = self.clone();
        (s.created_by, s.created_at) = match replaces {
            Some(old) => (old.created_by.clone(), old.created_at.clone()),
            None => (by.to_owned(), now.to_owned()),
        };
        s
    }

    /// Add scans that are not there yet. Returns how many were new.
    pub fn add(&mut self, scans: Vec<Scan>) -> usize {
        let had: std::collections::HashSet<String> =
            self.scans.iter().map(|s| s.key.clone()).collect();
        let before = self.scans.len();
        self.scans
            .extend(scans.into_iter().filter(|s| !had.contains(&s.key)));
        self.scans.len() - before
    }
}

/// Whether the key is of a series in one of the public buckets.
fn public(key: &str) -> bool {
    key.split_once(':').is_some_and(|(kind, uuid)| {
        matches!(kind, "idc" | "idc-nc" | "idc-2")
            && uuid.len() == 36
            && uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    })
}

/// A scan as an image record: its key, its patient, and the dataset it is of
/// (empty for none).
pub fn image(key: &str, name: &str, case: &str, catalog: &str) -> Slide {
    Slide {
        id: key.to_owned(),
        name: name.to_owned(),
        reader: Some(SCAN.to_owned()),
        metadata: vec![KeyValue {
            source: if catalog.is_empty() {
                "dicom".to_owned()
            } else {
                format!("catalog:{catalog}")
            },
            key: CASE_KEY.to_owned(),
            value: case.to_owned(),
        }],
        ..Slide::default()
    }
}

pub fn as_images(sets: &[ScanSet]) -> Vec<Slide> {
    sets.iter()
        .flat_map(|s| {
            s.scans
                .iter()
                .map(|x| image(&x.key, &x.name, &x.case, &s.catalog))
        })
        .collect()
}

pub fn is_scan(image: &Slide) -> bool {
    image.reader.as_deref() == Some(SCAN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_takes_public_series_once() {
        let scan = |key: &str| Scan {
            key: key.into(),
            case: "P1".into(),
            ..Scan::default()
        };
        let a = "idc:40db0070-9773-413a-8d7e-c91c37c0006b";
        let b = "idc-nc:40db0070-9773-413a-8d7e-c91c37c0006b";
        let mut set = ScanSet {
            catalog: "demo".into(),
            scans: vec![scan(a)],
            ..ScanSet::default()
        };
        assert_eq!(set.add(vec![scan(a), scan(b)]), 1);
        set.check().unwrap();
        set.scans.push(scan("idc:https://example.org/x"));
        assert!(set.check().is_err());
        assert!(as_images(&[set]).iter().all(is_scan));
    }
}
