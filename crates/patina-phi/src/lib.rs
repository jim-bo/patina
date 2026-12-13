//! PHI checks for slide files (Phase 10a; see `docs/phi.md` and
//! `docs/reference/phi-checks.md`).
//!
//! [`check`] reads a slide's own bytes, not what the slide reader shows:
//! every TIFF tag in every IFD (private tags, EXIF, XMP and vendor XML
//! included), every DICOM attribute of every instance, MRXS `Slidedat.ini`,
//! OME-Zarr attribute files, the file name and its folders, and which label
//! and macro images exist ([`inventory`]). Each value is sorted by a field
//! rule ([`rules`]) and the value detectors ([`detect`]) run on whatever is
//! not safe. A text field no rule knows is a finding. The [`Report`] lists
//! findings with masked excerpts, so it never becomes a second copy of the
//! PHI, and gives the slide `flagged` or `no_findings`. Nothing leaves the
//! machine and nothing is written to the slide.
//!
//! `no_findings` is not a certificate: only a person can say a slide is
//! de-identified (Phase 10b).

pub mod cli;
pub mod detect;
pub mod inventory;
pub mod rules;
pub mod synth;

use std::path::Path;

use serde::{Deserialize, Serialize};

pub use inventory::{Format, Item, ItemValue};
pub use rules::{Class, Rules};

/// Report format version; bumped when fields change meaning.
pub const REPORT_SCHEMA: u32 = 1;

/// What the automated check concluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Something was found; see the findings.
    Flagged,
    /// Nothing was found. Not a certificate.
    NoFindings,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Flagged => "flagged",
            Status::NoFindings => "no_findings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// A field nobody has classified: probably harmless, but unread.
    Low,
    /// An image that may hold writing (label, macro) and has not been read.
    Medium,
    /// A field that holds PHI, or a value that looks like PHI.
    High,
}

/// One thing the check found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// Where, as an inventory location.
    pub location: String,
    /// What it is: a rule's kind (`date`, `label-image`, `aperio-field`), a
    /// detector's (`accession`, `mrn`, `site:<name>`), or `unclassified`.
    pub kind: String,
    pub severity: Severity,
    /// The value with identifying characters hidden ([`detect::mask`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    /// The rule that sorted the field, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// How many places hold the same finding: the same field in every page
    /// of a pyramid or every DICOM instance counts once, with this count.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub repeats: u32,
}

fn one() -> u32 {
    1
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_one(n: &u32) -> bool {
    *n == 1
}

/// A location with page, instance and sequence item numbers replaced, so
/// the same field in every page groups together.
fn group_key(location: &str) -> String {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(ifd|sub|exif|gps|interop|file)\[\d+\]|/\d+/").expect("group regex")
    });
    RE.replace_all(location, |c: &regex::Captures| match c.get(1) {
        Some(k) => format!("{}[*]", k.as_str()),
        None => "/*/".to_owned(),
    })
    .into_owned()
}

/// Enough about the file to notice that it changed since the check. The
/// path is left out on purpose: a file name can itself be PHI, and whoever
/// stores the report knows which slide it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// SHA-256 of the first MiB (of a file), or of the attribute files' names
    /// and sizes (of a folder).
    pub head_sha256: String,
}

/// Counts of what the inventory held.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub items: usize,
    pub safe: usize,
    pub checked: usize,
    pub unclassified: usize,
    pub images: usize,
}

/// The result of one check. Holds no unmasked value from the slide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub schema: u32,
    pub status: Status,
    pub checked_at: String,
    pub format: String,
    pub rules_version: String,
    /// Engines and their versions: the checker itself, and the OCR and
    /// barcode readers once they run.
    pub engines: serde_json::Map<String, serde_json::Value>,
    pub file: Fingerprint,
    pub counts: Counts,
    pub findings: Vec<Finding>,
}

impl Report {
    /// Findings of high severity.
    pub fn high(&self) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == Severity::High)
            .count()
    }
}

/// Check one slide (a file, or a folder for OME-Zarr and DICOM) with the
/// given rules.
pub fn check(path: &Path, rules: &Rules) -> Report {
    let (format, items) = inventory::scan(path);
    let (findings, counts) = evaluate(&items, rules);
    let mut engines = serde_json::Map::new();
    engines.insert("patina-phi".into(), env!("CARGO_PKG_VERSION").into());
    Report {
        schema: REPORT_SCHEMA,
        status: if findings.is_empty() {
            Status::NoFindings
        } else {
            Status::Flagged
        },
        checked_at: patina_core::time::now_rfc3339().unwrap_or_default(),
        format: serde_json::to_value(format)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
        rules_version: rules.version.clone(),
        engines,
        file: fingerprint(path),
        counts,
        findings,
    }
}

/// Sort the inventory into findings.
pub fn evaluate(items: &[Item], rules: &Rules) -> (Vec<Finding>, Counts) {
    let mut out: Vec<Finding> = Vec::new();
    let mut counts = Counts {
        items: items.len(),
        ..Counts::default()
    };
    let mut push = |f: Finding| {
        let key = group_key(&f.location);
        if let Some(o) = out
            .iter_mut()
            .find(|o| o.kind == f.kind && o.excerpt == f.excerpt && group_key(&o.location) == key)
        {
            if o.location != f.location {
                o.repeats += 1;
            }
        } else {
            out.push(f);
        }
    };
    for item in items {
        let rule = rules.classify(&item.location);
        let class = rule.map(|r| r.class);
        let rule_name = rule.map(|r| r.glob.clone());
        if matches!(item.value, ItemValue::Image) {
            counts.images += 1;
        }
        let numeric = matches!(item.value, ItemValue::Number(_));
        let detect_into = |push: &mut dyn FnMut(Finding), v: &str| -> usize {
            let hits = if numeric {
                detect::detect_number(v, &rules.patterns)
            } else {
                detect::detect(v, &rules.patterns)
            };
            for h in &hits {
                push(Finding {
                    location: item.location.clone(),
                    kind: h.kind.clone(),
                    severity: Severity::High,
                    excerpt: Some(detect::mask(&v[h.start..h.end])),
                    rule: rule_name.clone(),
                    repeats: 1,
                });
            }
            hits.len()
        };
        match class {
            Some(Class::Safe) => counts.safe += 1,
            Some(Class::Phi) => {
                counts.checked += 1;
                let kind = rule
                    .and_then(|r| r.kind.clone())
                    .unwrap_or_else(|| "phi-field".into());
                match &item.value {
                    ItemValue::Image => push(Finding {
                        location: item.location.clone(),
                        kind,
                        severity: Severity::Medium,
                        excerpt: None,
                        rule: rule_name.clone(),
                        repeats: 1,
                    }),
                    ItemValue::Binary(n) if *n > 0 => push(Finding {
                        location: item.location.clone(),
                        kind,
                        severity: Severity::High,
                        excerpt: Some(format!("({n} bytes)")),
                        rule: rule_name.clone(),
                        repeats: 1,
                    }),
                    ItemValue::Binary(_) => {}
                    ItemValue::Text(v) | ItemValue::Number(v) => {
                        if !blank(v) {
                            push(Finding {
                                location: item.location.clone(),
                                kind,
                                severity: Severity::High,
                                excerpt: Some(detect::mask(v.trim())),
                                rule: rule_name.clone(),
                                repeats: 1,
                            });
                        }
                    }
                }
            }
            Some(Class::Check) => {
                counts.checked += 1;
                if let Some(v) = item.value.text() {
                    detect_into(&mut push, v);
                }
            }
            None => match &item.value {
                ItemValue::Text(v) => {
                    if detect_into(&mut push, v) == 0 && !blank(v) {
                        counts.unclassified += 1;
                        push(Finding {
                            location: item.location.clone(),
                            kind: "unclassified".into(),
                            severity: Severity::Low,
                            excerpt: Some(detect::mask(v.trim())),
                            rule: None,
                            repeats: 1,
                        });
                    }
                }
                ItemValue::Number(v) => {
                    counts.checked += 1;
                    detect_into(&mut push, v);
                }
                ItemValue::Image => push(Finding {
                    location: item.location.clone(),
                    kind: "extra-image".into(),
                    severity: Severity::Medium,
                    excerpt: None,
                    rule: None,
                    repeats: 1,
                }),
                ItemValue::Binary(_) => counts.safe += 1,
            },
        }
    }
    out.sort_by_key(|f| std::cmp::Reverse(f.severity));
    (out, counts)
}

/// Empty, or a placeholder that carries nothing.
fn blank(v: &str) -> bool {
    let t = v.trim();
    t.is_empty()
        || matches!(
            t,
            "0" | "-" | "N/A" | "n/a" | "none" | "None" | "NONE" | "null" | "^^^^"
        )
}

/// Size, modification time and a hash of the start of the file (or of a
/// folder's attribute files' names and sizes).
pub fn fingerprint(path: &Path) -> Fingerprint {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let meta = std::fs::metadata(path).ok();
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| patina_core::time::rfc3339(d.as_secs() as i64));
    let mut h = Sha256::new();
    let mut size = 0;
    if path.is_dir() {
        let mut entries: Vec<(String, u64)> = Vec::new();
        let mut stack = vec![path.to_owned()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                let len = e.metadata().map(|m| m.len()).unwrap_or(0);
                if p.is_dir() {
                    if entries.len() < 100_000 {
                        stack.push(p);
                    }
                } else {
                    size += len;
                    let rel = p
                        .strip_prefix(path)
                        .unwrap_or(&p)
                        .to_string_lossy()
                        .into_owned();
                    entries.push((rel, len));
                }
            }
        }
        entries.sort();
        for (rel, len) in entries {
            h.update(rel.as_bytes());
            h.update(len.to_le_bytes());
        }
    } else {
        size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        if let Ok(f) = std::fs::File::open(path) {
            let mut buf = Vec::new();
            let _ = f.take(1 << 20).read_to_end(&mut buf);
            h.update(&buf);
        }
    }
    Fingerprint {
        size,
        modified,
        head_sha256: format!("{:x}", h.finalize()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(loc: &str, v: &str) -> Item {
        Item {
            location: loc.into(),
            value: ItemValue::Text(v.into()),
        }
    }

    #[test]
    fn evaluation_follows_the_rules() {
        let rules = Rules::default_rules();
        let items = [
            item("tiff/ifd[0]/tag 270/aperio/Filename", "S24-01234"),
            item("tiff/ifd[0]/tag 270/aperio/MPP", "0.2526"),
            item("tiff/ifd[0]/tag 270/aperio/Mystery", "abc"),
            item("tiff/ifd[0]/tag 270/aperio/User", ""),
            item("name", "S24-01234 left.svs"),
            item("name", "slide-7.svs"),
            Item {
                location: "image/label".into(),
                value: ItemValue::Image,
            },
        ];
        let (f, counts) = evaluate(&items, &rules);
        let got: Vec<(&str, &str)> = f
            .iter()
            .map(|f| (f.location.as_str(), f.kind.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("tiff/ifd[0]/tag 270/aperio/Filename", "aperio-field"),
                ("name", "accession"),
                ("image/label", "label-image"),
                ("tiff/ifd[0]/tag 270/aperio/Mystery", "unclassified"),
            ]
        );
        assert_eq!(f[0].excerpt.as_deref(), Some("S**-0***4"));
        assert_eq!(counts.unclassified, 1);
    }
}
