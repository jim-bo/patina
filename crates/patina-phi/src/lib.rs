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

pub mod artefacts;
pub mod cli;
pub mod corpus;
pub mod deid;
pub mod deid_zarr;
pub mod detect;
pub mod images;
pub mod ink;
pub mod inventory;
pub mod models;
pub mod multiplex_ink;
pub mod multiplex_qc;
pub mod multiplex_writing;
pub mod qc;
pub mod record;
pub mod rules;
pub mod synth;
pub mod tissue;

use std::path::Path;

use serde::{Deserialize, Serialize};

pub use inventory::{Format, Item, ItemValue};
pub use rules::{Class, Rules};

/// Tell `patina-core` which rules are in force, so a check made under
/// older ones counts as stale in workflows and My work
/// ([`patina_core::phi_rules`]). The app and the server call it once at
/// start-up.
pub fn register_versions() {
    patina_core::phi_rules::set_current(&Rules::default_rules().version, ink::RULES);
}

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
    /// What it is: a rule's kind (`date`, `label-image`, `uid`), a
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
        regex::Regex::new(r"(ifd|sub|exif|gps|interop|file|text|writing|barcode|ink)\[\d+\]|/\d+/")
            .expect("group regex")
    });
    let key = RE
        .replace_all(location, |c: &regex::Captures| match c.get(1) {
            Some(k) => format!("{}[*]", k.as_str()),
            None => "/*/".to_owned(),
        })
        .into_owned();
    // A VMS names each tile file (`ImageFile(1,0)`); the same date in
    // each tile's name is one finding (N6).
    static TILE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(ini/.*)\(\d+(?:,\d+)*\)$").expect("tile regex")
    });
    match TILE.captures(&key) {
        Some(c) => c[1].to_owned(),
        None => key,
    }
}

/// Enough about the file to notice that it changed since the check. The
/// path is left out on purpose: a file name can itself be PHI, and whoever
/// stores the report knows which slide it belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    /// SHA-256 of the first MiB (of a file), or of every file's name and
    /// size (of a folder).
    pub head_sha256: String,
    /// SHA-256 of the last MiB of a file: TIFF directories (and so its
    /// tags) are often written at the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_sha256: Option<String>,
    /// SHA-256 of a folder's attribute files' contents (`.zattrs`,
    /// `zarr.json`, `.zgroup`, `.zarray`, `*.xml`): its metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attrs_sha256: Option<String>,
}

impl Fingerprint {
    /// How the file differs from when it was fingerprinted as `was`, or
    /// `None` when it looks the same. The modification time is not
    /// compared (a copy changes it); parts `was` did not record (older
    /// reports) are not compared either.
    pub fn changed_since(&self, was: &Fingerprint) -> Option<&'static str> {
        if self.size != was.size {
            Some("its size changed")
        } else if self.head_sha256 != was.head_sha256
            || (was.tail_sha256.is_some() && self.tail_sha256 != was.tail_sha256)
        {
            Some("its contents changed")
        } else if was.attrs_sha256.is_some() && self.attrs_sha256 != was.attrs_sha256 {
            Some("its metadata changed")
        } else {
            None
        }
    }
}

/// Why a slide can't be signed off because its file changed since its
/// PHI check (see [`file_changed`]), or `None`. Reads the stored report
/// from the slide's pairs.
pub fn changed_since_check(slide: &patina_core::Slide) -> Option<String> {
    let report: serde_json::Value = slide
        .metadata
        .iter()
        .find(|kv| {
            kv.source == patina_core::project::SOURCE_PHI
                && kv.key == patina_core::project::KEY_PHI_REPORT
        })
        .and_then(|kv| serde_json::from_str(&kv.value).ok())?;
    file_changed(Path::new(&slide.uri), &report).map(|why| {
        format!(
            "{}: the file changed since its PHI check ({why}); check it again before signing off",
            slide.name
        )
    })
}

/// Whether the file at `path` changed since a stored PHI report's
/// fingerprint (`report.file`): the reason, or `None` when it looks the
/// same, the report has no fingerprint, or the slide is streamed.
pub fn file_changed(path: &Path, report: &serde_json::Value) -> Option<String> {
    if path.to_str().is_some_and(patina_slide::is_stream_url) {
        return None;
    }
    let was: Fingerprint = serde_json::from_value(report.get("file")?.clone()).ok()?;
    if was.head_sha256.is_empty() {
        return None;
    }
    if !path.exists() {
        return Some("the file is gone".into());
    }
    fingerprint(path).changed_since(&was).map(str::to_owned)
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

/// Where on an image the check found text or a barcode, for the reviewer:
/// boxes go to the review panel (label, macro) or become `Candidate`
/// regions on the slide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Region {
    /// `label`, `macro` or another associated image, or `slide` for writing
    /// found on the overview (then the box is in level-0 pixels).
    pub image: String,
    /// `text` or `barcode`.
    pub kind: String,
    /// `[left, top, right, bottom]` in the image's pixels.
    pub bbox: [f64; 4],
    /// What was read, masked.
    pub excerpt: String,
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
    /// Text and barcodes found on images, with their boxes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Region>,
    /// Ink on the slide too small to write in (see `ink::SPECK_MAX_MM`),
    /// boxes in level-0 pixels. Kept for the record; not a finding and not
    /// a box on the slide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specks: Vec<[f64; 4]>,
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

/// How to check.
#[derive(Clone, Copy)]
pub struct Options<'a> {
    pub rules: &'a Rules,
    /// Reads text on the label and macro (and the overview). Without one,
    /// barcodes are still decoded but a label or macro image stays a
    /// finding, since its text is unread.
    pub reader: Option<&'a dyn images::TextReader>,
    /// Also look for writing on the slide itself, on an overview of about
    /// 2,000 pixels across. Slower, and tissue can look like writing, so off
    /// by default.
    pub overview: bool,
}

/// Check one slide (a file, or a folder for OME-Zarr and DICOM) with the
/// given rules, metadata and barcodes only.
pub fn check(path: &Path, rules: &Rules) -> Report {
    check_with(
        path,
        &Options {
            rules,
            reader: None,
            overview: false,
        },
    )
}

/// Check one slide with OCR and the overview pass as `opts` say.
pub fn check_with(path: &Path, opts: &Options) -> Report {
    let rules = opts.rules;
    let (format, mut items) = inventory::scan(path);
    let mut engines = serde_json::Map::new();
    engines.insert("patina-phi".into(), env!("CARGO_PKG_VERSION").into());
    let (regions, specks) = read_images(path, &mut items, opts, &mut engines);
    let (findings, counts) = evaluate(&items, rules);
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
        regions,
        specks,
    }
}

/// Where a scan that could not read the file says so.
const UNREAD: &str = "error/scan";

/// Add the slide's label, macro and other images that `items` lack. The scan
/// lists them by reading the file itself; of a format it does not know, such
/// as Zeiss CZI, it lists none, and the sheet would say there is no label.
fn add_images(items: &mut Vec<Item>, associated: &[String]) {
    for name in associated {
        let location = format!("image/{name}");
        if !items.iter().any(|i| i.location == location) {
            items.push(Item {
                location,
                value: ItemValue::Image,
            });
        }
    }
}

/// The item for an overview that was not looked at, or not all of it, or on
/// which ink cannot be told from the tissue.
fn overview_unread() -> Item {
    Item {
        location: patina_core::phi_triage::OVERVIEW_UNREAD.into(),
        value: ItemValue::Image,
    }
}

/// Read the label, macro and other images (and the overview when asked):
/// each image item is replaced by the text and barcodes found on it. An
/// image that cannot be read, or whose text is unread for want of an OCR
/// engine, stays an image item, so it stays a finding.
fn read_images(
    path: &Path,
    items: &mut Vec<Item>,
    opts: &Options,
    engines: &mut serde_json::Map<String, serde_json::Value>,
) -> (Vec<Region>, Vec<[f64; 4]>) {
    let mut regions = Vec::new();
    let unread = items.iter().any(|i| i.location == UNREAD);
    if !items.iter().any(|i| matches!(i.value, ItemValue::Image)) && !unread && !opts.overview {
        return (regions, Vec::new());
    }
    let Ok(src) = patina_slide::open(path) else {
        if opts.overview {
            items.push(overview_unread());
        }
        return (regions, Vec::new());
    };
    if unread {
        add_images(items, &src.info().associated);
    }
    let names: Vec<String> = items
        .iter()
        .filter(|i| matches!(i.value, ItemValue::Image))
        .filter_map(|i| i.location.strip_prefix("image/").map(str::to_owned))
        .collect();
    engines.insert("barcodes".into(), "rxing 0.9".into());
    if let Some(r) = opts.reader {
        engines.insert("ocr".into(), r.engine().into());
    }
    let mut add = |image: &str,
                   kind: &str,
                   n: usize,
                   f: &images::Found,
                   scale: f64,
                   items: &mut Vec<Item>| {
        items.push(Item {
            location: format!("image/{image}/{kind}[{n}]"),
            value: ItemValue::Text(f.text.clone()),
        });
        regions.push(Region {
            image: if image == "overview" {
                "slide".into()
            } else {
                image.to_owned()
            },
            kind: kind.to_owned(),
            bbox: f.bbox.map(|v| f64::from(v) * scale),
            excerpt: detect::mask(&f.text),
        });
    };
    for name in names {
        if name == "thumbnail" {
            continue;
        }
        let Some(img) = pollster::block_on(src.associated(&name))
            .ok()
            .as_ref()
            .and_then(images::tile_rgb)
        else {
            continue;
        };
        let codes = images::barcodes(&img.pixels, img.width, img.height);
        for (n, f) in codes.iter().enumerate() {
            add(&name, "barcode", n, f, 1.0, items);
        }
        let Some(reader) = opts.reader else { continue };
        let Ok(mut text) = images::read_any_orientation(reader, &img) else {
            continue;
        };
        if name != "label" {
            // A box over most of a macro is the tissue or the slide's edge,
            // not a line of writing. (A label can be one big word.)
            let area = f64::from(img.width) * f64::from(img.height);
            text.retain(|f| {
                let [l, t, r, b] = f.bbox.map(f64::from);
                (r - l) * (b - t) < 0.25 * area
            });
        }
        for (n, f) in text.iter().enumerate() {
            add(&name, "text", n, f, 1.0, items);
        }
        // Read: the image itself is no longer a finding; what was on it is.
        // That it is still in the file is kept as its own item, which the
        // default rules pass and the submission rules flag.
        let loc = format!("image/{name}");
        items.retain(|i| i.location != loc);
        items.push(Item {
            location: format!("{loc}/present"),
            value: ItemValue::Image,
        });
    }
    let mut specks = Vec::new();
    if opts.overview
        && let Some((img, down, unread)) = images::overview(src.as_ref())
    {
        if unread.tiles > 0 {
            // Part of it was not looked at, which is not the same as clean.
            items.push(overview_unread());
        }
        // Writing on the slide is marker ink: find the ink, sort it by
        // size and shape (see `ink`), and read what is inside the marks
        // that could be writing. Specks go in the report only; pen marks
        // (circling, dots, arrows, rings) are one low-cost finding; marks
        // the size of letters or digits are possible writing, or text when
        // the reader reads something in them.
        let mpp = src.info().microns_per_pixel.unwrap_or(ink::ASSUMED_MPP);
        let (mut n_text, mut n_writing, mut n_ink) = (0, 0, 0);
        engines.insert("ink".into(), ink::RULES.into());
        for mark in ink::ink_marks(&img, mpp * down) {
            let bbox = mark.bbox;
            match mark.class {
                ink::InkClass::Speck => {
                    specks.push(bbox.map(|v| f64::from(v) * down));
                    continue;
                }
                ink::InkClass::PenMark => {
                    let f = images::Found {
                        text: String::new(),
                        bbox,
                    };
                    add("overview", "ink", n_ink, &f, down, items);
                    n_ink += 1;
                }
                ink::InkClass::Writing => {
                    let text = opts.reader.and_then(|r| {
                        let part = images::crop(&img, bbox, 8.0);
                        let found = images::read_any_orientation(r, &part).ok()?;
                        let words: Vec<String> = found
                            .into_iter()
                            .map(|f| f.text)
                            .filter(|t| !t.is_empty())
                            .collect();
                        (!words.is_empty()).then(|| words.join(" "))
                    });
                    let f = images::Found {
                        text: text.clone().unwrap_or_default(),
                        bbox,
                    };
                    if text.is_some() {
                        add("overview", "text", n_text, &f, down, items);
                        n_text += 1;
                    } else {
                        add("overview", "writing", n_writing, &f, down, items);
                        n_writing += 1;
                    }
                }
            }
        }
    }
    if opts.overview && !src.info().channels.is_rgb() {
        // Ink changes every channel in the same place (see
        // `multiplex_ink`). The reader is not tried: the words are
        // handwriting under tissue, and a misread is worse than a look.
        let mpp = src.info().microns_per_pixel.unwrap_or(ink::ASSUMED_MPP);
        if let Some((img, down)) = images::channel_overview(src.as_ref()) {
            let marks = multiplex_ink::ink_marks(&img, mpp * down);
            if marks.is_none() || img.planes.iter().flatten().any(|v| v.is_nan()) {
                items.push(overview_unread());
            }
            engines.insert("multiplex-ink".into(), multiplex_ink::RULES.into());
            let (mut n_writing, mut n_ink) = (0, 0);
            for mark in marks.into_iter().flatten() {
                let f = images::Found {
                    text: String::new(),
                    bbox: mark.bbox,
                };
                let (what, n) = match mark.class {
                    ink::InkClass::Speck => continue,
                    ink::InkClass::PenMark => ("ink", &mut n_ink),
                    ink::InkClass::Writing => ("writing", &mut n_writing),
                };
                add("overview", what, *n, &f, down, items);
                *n += 1;
            }
        } else if src.info().channels.count() > 1 {
            items.push(overview_unread());
        }
    }
    (regions, specks)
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
        if let Some(o) = out.iter_mut().find(|o| {
            // Everything read on one image is one finding, and so is a
            // DICOM field in every instance (each holds its own UIDs and
            // times, and a reviewer answers for the field, not the file);
            // elsewhere the same value in another page is.
            let same_value = o.excerpt == f.excerpt
                || f.location.starts_with("image/")
                || f.location.starts_with("dicom/");
            o.kind == f.kind && same_value && group_key(&o.location) == key
        }) {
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
        if matches!(item.value, ItemValue::Image) && !item.location.ends_with("/present") {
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
                let severity = rule.and_then(|r| r.severity).unwrap_or(Severity::High);
                // An image read for nothing is never more than medium.
                let image_severity = severity.min(Severity::Medium);
                match &item.value {
                    ItemValue::Image => push(Finding {
                        location: item.location.clone(),
                        kind,
                        severity: image_severity,
                        excerpt: None,
                        rule: rule_name.clone(),
                        repeats: 1,
                    }),
                    ItemValue::Binary(n) if *n > 0 => push(Finding {
                        location: item.location.clone(),
                        kind,
                        severity,
                        excerpt: Some(format!("({n} bytes)")),
                        rule: rule_name.clone(),
                        repeats: 1,
                    }),
                    ItemValue::Binary(_) => {}
                    ItemValue::Text(v) if kind == "date" && no_date(&item.location, v) => {}
                    ItemValue::Text(v) | ItemValue::Number(v) => {
                        if !blank(v) || item.location.starts_with("image/") {
                            push(Finding {
                                location: item.location.clone(),
                                kind,
                                severity,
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

/// Whether a date is only the zero of computer time, 1 January 1970 at
/// midnight, which software writes when it has no date. It takes the time as
/// well as the day, and a date of birth is never one: patients were born then.
fn no_date(location: &str, v: &str) -> bool {
    let location = location.to_lowercase();
    let birth = ["birth", "dob", "(0010,"];
    if birth.iter().any(|b| location.contains(b)) {
        return false;
    }
    let v = v.trim();
    let v = v.strip_suffix('Z').unwrap_or(v);
    let v = v.strip_suffix("+00:00").unwrap_or(v);
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    let (time, fraction) = v.split_once('.').unwrap_or((v, ""));
    let plain = |c: char| c.is_ascii_digit() || matches!(c, ':' | '-' | ' ' | 'T');
    v.chars().all(|c| plain(c) || c == '.')
        && digits(time) == "19700101000000"
        && fraction.chars().all(|c| c == '0')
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
    if let Some(url) = path.to_str().filter(|s| patina_slide::is_stream_url(s)) {
        // A streamed slide: its size and the start of the object, read with
        // a range request. The source keeps no modification time we trust.
        use patina_slide::ByteSource;
        let mut h = Sha256::new();
        let mut size = 0;
        if let Ok(src) = patina_slide::HttpSource::open(url) {
            size = src.len();
            if let Ok(head) = src.read_at(0, size.min(1 << 20) as usize) {
                h.update(&head);
            }
        }
        return Fingerprint {
            size,
            modified: None,
            head_sha256: format!("{:x}", h.finalize()),
            ..Default::default()
        };
    }
    let meta = std::fs::metadata(path).ok();
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| patina_core::time::rfc3339(d.as_secs() as i64));
    let mut h = Sha256::new();
    let mut size = 0;
    let (mut tail_sha256, mut attrs_sha256) = (None, None);
    if path.is_dir() {
        let mut attrs: Vec<(String, std::path::PathBuf)> = Vec::new();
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
                    let name = e.file_name().to_string_lossy().into_owned();
                    if matches!(
                        name.as_str(),
                        ".zattrs" | "zarr.json" | ".zgroup" | ".zarray"
                    ) || name.ends_with(".xml")
                    {
                        attrs.push((rel.clone(), p.clone()));
                    }
                    entries.push((rel, len));
                }
            }
        }
        entries.sort();
        for (rel, len) in entries {
            h.update(rel.as_bytes());
            h.update(len.to_le_bytes());
        }
        attrs.sort();
        let mut a = Sha256::new();
        for (rel, p) in attrs {
            a.update(rel.as_bytes());
            a.update(std::fs::read(&p).unwrap_or_default());
        }
        attrs_sha256 = Some(format!("{:x}", a.finalize()));
    } else {
        use std::io::{Seek, SeekFrom};
        size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        if let Ok(mut f) = std::fs::File::open(path) {
            let mut buf = Vec::new();
            let _ = (&mut f).take(1 << 20).read_to_end(&mut buf);
            h.update(&buf);
            let from = size.saturating_sub(1 << 20);
            if f.seek(SeekFrom::Start(from)).is_ok() {
                let mut tail = Vec::new();
                let _ = f.read_to_end(&mut tail);
                tail_sha256 = Some(format!("{:x}", Sha256::digest(&tail)));
            }
        }
    }
    Fingerprint {
        size,
        modified,
        head_sha256: format!("{:x}", h.finalize()),
        tail_sha256,
        attrs_sha256,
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

    /// N6: a VMS names each of its tile files, and each name carries the
    /// scan date: found once, not once per tile.
    #[test]
    fn a_vms_tile_list_is_one_finding() {
        let rules = Rules::default_rules();
        let mut items = vec![item(
            "ini/[Virtual Microscope Specimen]/ImageFile",
            "CMU-1-40x - 2010-01-12 13.24.05.jpg",
        )];
        for x in 0..4 {
            for y in 0..3 {
                items.push(item(
                    &format!("ini/[Virtual Microscope Specimen]/ImageFile({x},{y})"),
                    &format!("CMU-1-40x - 2010-01-12 13.24.05({x},{y}).jpg"),
                ));
            }
        }
        let (f, _) = evaluate(&items, &rules);
        // The date and the time in the name, once each for all 13 files.
        assert_eq!(f.len(), 2, "{f:?}");
        assert!(
            f.iter().all(|f| f.kind == "date" && f.repeats == 13),
            "{f:?}"
        );
        assert_eq!(
            group_key("dicom/file[0]/(0010,0020)"),
            "dicom/file[*]/(0010,0020)"
        );
    }

    /// Issue 989: software writes the zero of computer time when it has no
    /// date. A date of birth on that day is a patient's all the same.
    #[test]
    fn the_zero_of_computer_time_is_no_scan_date() {
        let rules = Rules::default_rules();
        let found = |loc: &str, v: &str| evaluate(&[item(loc, v)], &rules).0.len();
        let scanned = "tiff/ifd[0]/tag 306";
        for v in [
            "1970:01:01 00:00:00",
            "1970-01-01T00:00:00Z",
            "1970-01-01 00:00:00.000",
            "1970-01-01T00:00:00+00:00",
            "19700101000000",
        ] {
            assert_eq!(found(scanned, v), 0, "{v}");
        }
        for v in [
            "1970:01:01",
            "1970:01:01 00:00:01",
            "1970-01-01T00:00:00+05:00",
            "1970:01:02 00:00:00",
            "2024:03:05 09:15:00",
        ] {
            assert_eq!(found(scanned, v), 1, "{v}");
        }
        for born in [
            "dicom/file[0]/(0010,0030)",
            "tiff/ifd[0]/tag 65449/kv/BirthDate",
            "tiff/ifd[0]/tag 65449/kv/Patient DOB Date",
        ] {
            assert_eq!(found(born, "19700101"), 1, "{born}");
            assert_eq!(found(born, "1970-01-01 00:00:00"), 1, "{born}");
        }
    }

    #[test]
    fn a_format_the_scan_does_not_know_still_has_its_label_reviewed() {
        let mut items = vec![Item {
            location: UNREAD.into(),
            value: ItemValue::Text("a.czi: not a format the PHI check can read".into()),
        }];
        add_images(&mut items, &["label".into(), "macro".into()]);
        add_images(&mut items, &["label".into()]);
        let (found, _) = evaluate(&items, &Rules::default_rules());
        let at: Vec<&str> = found.iter().map(|f| f.location.as_str()).collect();
        assert!(at.contains(&"image/label"), "{at:?}");
        assert!(at.contains(&"image/macro"), "{at:?}");
        assert_eq!(items.len(), 3);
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
                ("tiff/ifd[0]/tag 270/aperio/Filename", "identifier"),
                ("name", "accession"),
                ("image/label", "label-image"),
                ("tiff/ifd[0]/tag 270/aperio/Mystery", "unclassified"),
            ]
        );
        assert_eq!(f[0].excerpt.as_deref(), Some("S**-0***4"));
        assert_eq!(counts.unclassified, 1);
    }
}
