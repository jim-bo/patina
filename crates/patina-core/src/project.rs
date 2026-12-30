//! The [`ProjectStore`] trait: where projects, slides and annotations live.
//!
//! The desktop app sees every project through this trait. A local store (a
//! SQLite file per project, Phase 3) and a remote store (the optional Patina
//! server, Phase 5) drive the same project browser and tools, so connecting
//! to a server changes where data lives, not how the app feels.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Mutex;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::clinical::{Patient, Place, Table};
use crate::scans::ScanSet;
use crate::{MaybeSendSync, PatinaError, Result};

pub type ProjectId = String;
pub type SlideId = String;
pub type DatasetId = String;
pub type TagId = String;
pub type RegistrationId = String;

/// A registration between two slides of a project: how the moving slide's
/// level-0 pixels map onto the fixed slide's, how it was made and how far
/// it can be trusted. Revisioned like annotations: every save bumps
/// `revision`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistrationRecord {
    /// Empty for a new registration; the store assigns one.
    #[serde(default)]
    pub id: RegistrationId,
    pub fixed: SlideId,
    pub moving: SlideId,
    pub transform: crate::Transform,
    /// `landmarks`, `rigid`, `similarity`, `affine`, `non_rigid`,
    /// `import:<tool>` or `manual`.
    pub method: String,
    /// Landmark pairs (clicked, or matched features kept as landmarks).
    #[serde(default)]
    pub landmarks: Vec<crate::transform::PointPair>,
    /// The error that half, and 90%, of the tissue is within, in microns.
    /// Patina's own check gives upper limits held with 95% confidence.
    #[serde(default)]
    pub error_um: Option<f64>,
    #[serde(default)]
    pub error_p90_um: Option<f64>,
    /// Anything else the method reports (matches, timings, notes).
    #[serde(default)]
    pub details: serde_json::Value,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

/// Matching points on two slides that only check alignments: none is fitted
/// to them. They belong to the pair, so they can be placed before anything
/// is aligned and every alignment of the pair is measured against the same
/// ones. A project keeps one set for each two slides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckPoints {
    pub fixed: SlideId,
    pub moving: SlideId,
    pub points: Vec<crate::transform::PointPair>,
}

impl CheckPoints {
    /// Whether these are the points between `a` and `b`, either way round.
    pub fn links(&self, a: &str, b: &str) -> bool {
        (self.fixed == a && self.moving == b) || (self.fixed == b && self.moving == a)
    }

    /// The same points with `fixed` as the fixed slide.
    pub fn towards(mut self, fixed: &str) -> Self {
        if self.fixed != fixed {
            std::mem::swap(&mut self.fixed, &mut self.moving);
            for p in &mut self.points {
                std::mem::swap(&mut p.fixed, &mut p.moving);
            }
        }
        self
    }
}

/// How far an alignment is off at the points placed to check it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    /// Points compared. Ones the alignment was itself fitted to are left out.
    pub count: usize,
    pub median_um: f64,
    pub p90_um: f64,
    pub worst_um: f64,
    /// Each point's distance, in the order placed; `None` for one left out.
    pub errors_um: Vec<Option<f64>>,
}

impl CheckResult {
    /// Fewer points than this say little about a whole slide.
    pub const ENOUGH: usize = 5;
    /// A failed alignment this close at the points was right after all.
    const RESCUED_UM: f64 = 30.0;
}

/// Whether a registration was checked, and held up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegistrationStatus {
    /// Checked on tissue the fit did not choose: its error is known.
    Verified,
    /// Nothing independent supports a distance.
    #[default]
    NotVerified,
    /// The slides could not be matched: a rough guess at best.
    Failed,
}

impl RegistrationStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::NotVerified => "not_verified",
            Self::Failed => "failed",
        }
    }
}

impl RegistrationRecord {
    /// Measure it at the pair's check points and keep the result with it
    /// (`details.check_points`). `um` is the fixed slide's pixel size.
    pub fn measure_at(&mut self, check: Option<&CheckPoints>, um: Option<f64>) {
        if let Some(d) = self.details.as_object_mut() {
            d.remove("check_points");
        }
        let Some(um) = um else { return };
        let Some(check) = check.filter(|c| c.links(&self.fixed, &self.moving)) else {
            return;
        };
        let distance = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        let fitted: &[_] = if self.method == "landmarks" {
            &self.landmarks
        } else {
            &[]
        };
        let errors_um: Vec<Option<f64>> = check
            .clone()
            .towards(&self.fixed)
            .points
            .iter()
            .map(|p| {
                // A point the fit was made from cannot check it.
                if fitted.iter().any(|l| distance(l.fixed, p.fixed) * um < 5.0) {
                    return None;
                }
                let q = self
                    .transform
                    .forward(crate::Vec2::new(p.moving[0], p.moving[1]));
                Some(distance([q.x, q.y], p.fixed) * um)
            })
            .collect();
        let mut v: Vec<f64> = errors_um.iter().copied().flatten().collect();
        let Some(last) = v.len().checked_sub(1) else {
            return;
        };
        v.sort_by(f64::total_cmp);
        let at = |q: f64| v[(q * last as f64).ceil() as usize];
        let result = CheckResult {
            count: v.len(),
            median_um: at(0.5),
            p90_um: at(0.9),
            worst_um: at(1.0),
            errors_um,
        };
        if !self.details.is_object() {
            self.details = serde_json::json!({});
        }
        self.details["check_points"] = serde_json::to_value(result).unwrap_or_default();
    }

    /// What [`Self::measure_at`] found, when there were enough points.
    pub fn checked(&self) -> Option<CheckResult> {
        serde_json::from_value::<CheckResult>(self.details.get("check_points")?.clone())
            .ok()
            .filter(|c| c.count >= CheckResult::ENOUGH)
    }

    /// How far to trust it: by its check points when there are enough, or
    /// else by Patina's own check.
    pub fn status(&self) -> RegistrationStatus {
        match (self.checked(), self.own_status()) {
            // A rough guess stays one, unless the points say it was right.
            (Some(c), RegistrationStatus::Failed) if c.median_um > CheckResult::RESCUED_UM => {
                RegistrationStatus::Failed
            }
            (Some(_), _) => RegistrationStatus::Verified,
            (None, own) => own,
        }
    }

    /// The status from Patina's own check. Records saved before it was kept
    /// are judged by what their check found then.
    fn own_status(&self) -> RegistrationStatus {
        let d = &self.details;
        if let Ok(s) = serde_json::from_value(d["status"].clone()) {
            return s;
        }
        match (d["checks"].as_u64(), d["inliers"].as_u64()) {
            (Some(n), _) if n >= 5 && !self.transform.is_non_rigid() => {
                RegistrationStatus::Verified
            }
            (Some(n), Some(0)) if n < 5 => RegistrationStatus::Failed,
            _ => RegistrationStatus::NotVerified,
        }
    }

    /// Its error in microns, median and 90th percentile, only when a check
    /// supports one. Points placed by hand count over Patina's own check.
    pub fn verified_error_um(&self) -> Option<(f64, Option<f64>)> {
        if self.status() != RegistrationStatus::Verified {
            return None;
        }
        if let Some(c) = self.checked() {
            return Some((c.median_um, Some(c.p90_um)));
        }
        self.error_um.map(|e| (e, self.error_p90_um))
    }

    /// How closely the fit follows its own points, in microns. Not an
    /// error: the points are the ones the fit was made from.
    pub fn fit_residual_um(&self) -> Option<f64> {
        let d = &self.details;
        if d["error_unit"] == "px" || (d["inliers"] == 0 && d["fit_residual"].is_null()) {
            return None;
        }
        d["fit_residual"]
            .as_f64()
            .or_else(|| d["feature_error"].as_f64())
            .or_else(|| {
                (self.method == "landmarks")
                    .then_some(self.error_um)
                    .flatten()
            })
    }

    /// The trust in words, for the lens, pane headers and lists.
    pub fn trust(&self) -> String {
        match self.status() {
            RegistrationStatus::Failed => match self.checked() {
                Some(c) => format!(
                    "registration failed, {:.0} µm off at {} check points",
                    c.median_um, c.count
                ),
                None => "registration failed, a rough guess only".into(),
            },
            RegistrationStatus::Verified => match self.verified_error_um() {
                Some((e, p90)) => {
                    let level = if e <= 5.0 {
                        "single-cell level"
                    } else if e <= 30.0 {
                        "a few cells"
                    } else {
                        "region level only"
                    };
                    if let Some(c) = self.checked() {
                        return format!(
                            "median error {e:.1} µm at {} check points (largest {:.1} µm), {level}",
                            c.count, c.worst_um
                        );
                    }
                    match p90 {
                        Some(p) => {
                            format!("median error ≤{e:.1} µm (90th percentile ≤{p:.1} µm), {level}")
                        }
                        None => format!(
                            "median error ≤{e:.1} µm, 90th percentile not established, {level}"
                        ),
                    }
                }
                None => "checked, but the slides have no pixel size".into(),
            },
            RegistrationStatus::NotVerified => {
                // The error before the deformable step says nothing about its result,
                // so it stays in the details.
                if self.details["error_before_warp"].is_number() {
                    "deformable registration, not verified".into()
                } else if self.method == "landmarks" {
                    let n = self.landmarks.len();
                    let s = if n == 1 { "" } else { "s" };
                    format!("from {n} landmark{s}, not verified")
                } else {
                    "registration not verified".into()
                }
            }
        }
    }
}

/// Who made a row and when, kept on every project, dataset, slide and tag.
/// Times are RFC 3339 in UTC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Details {
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ProjectInfo {
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub id: ProjectId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub details: Details,
}

/// A slide in a project. `uri` is a file path for local stores and a server
/// URL for remote ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlideRef {
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub id: SlideId,
    pub name: String,
    pub uri: String,
}

/// A group of slides inside a project. A slide can be in several datasets;
/// slides in none show under the virtual "Unsorted" node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Dataset {
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub id: DatasetId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub slide_count: usize,
    #[serde(default)]
    pub details: Details,
}

/// A project-wide label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Tag {
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub id: TagId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `RRGGBB` without `#`, when set.
    #[serde(default)]
    pub colour: Option<String>,
    pub slide_count: usize,
    #[serde(default)]
    pub details: Details,
}

/// Source of key-value pairs a person types.
pub const SOURCE_USER: &str = "user";
/// Source of key-value pairs read from the slide file.
pub const SOURCE_READER: &str = "reader";
/// Source of the PHI check's pairs (`patina-phi`, Phase 10a).
pub const SOURCE_PHI: &str = "phi";
/// The PHI check's result for a slide: `flagged` or `no_findings`.
pub const KEY_PHI_CHECK: &str = "PHI check";
/// The start of the key of a record of a slide's embedding, which the name of
/// the encoder follows. The record is JSON: where the file is and what made it.
pub const KEY_EMBEDDING: &str = "Embedding record: ";
/// The source of what is known of a slide's embeddings.
pub const SOURCE_EMBEDDING: &str = "embedding";
/// The PHI check's whole masked report, as JSON. Kept with the slide but
/// not shown as a column or in the pairs list.
pub const KEY_PHI_REPORT: &str = "PHI report";

/// Is a slide's address a stream from elsewhere (`https://…`, `s3://…`),
/// not a file on the machine that keeps the project? Such a slide can be
/// viewed and checked but not copied.
pub fn is_streamed(uri: &str) -> bool {
    uri.split_once("://")
        .is_some_and(|(scheme, _)| !scheme.is_empty() && !scheme.eq_ignore_ascii_case("file"))
}

/// One metadata pair. `source` says where it came from: [`SOURCE_USER`],
/// [`SOURCE_READER`] or `import:<file name>`. A slide has at most one value
/// per key per source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KeyValue {
    pub key: String,
    pub value: String,
    pub source: String,
}

/// Whether a pair is Patina's own record, not something to list or offer as
/// a column: a whole PHI report, a channel mapping or a draft of one.
pub fn is_internal_key(key: &str) -> bool {
    key.starts_with(KEY_EMBEDDING)
        || [
            KEY_PHI_REPORT,
            crate::mapping::KEY_MAPPING,
            crate::mapping_draft::KEY_DRAFT,
        ]
        .contains(&key)
}

/// Everything a project knows about one slide.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Slide {
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub id: SlideId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Where the pixels are: an absolute file path or a URL. Originals are
    /// never moved or deleted by a project.
    pub uri: String,
    /// The reader that opened it, once it has been opened.
    #[serde(default)]
    pub reader: Option<String>,
    /// The image index inside a multi-image file.
    #[serde(default)]
    pub series: Option<u32>,
    /// Microns per pixel in x and y: the file's value or a person's override.
    #[serde(default)]
    pub pixel_size: Option<[f64; 2]>,
    /// True when `pixel_size` was set by hand rather than read from the file.
    #[serde(default)]
    pub pixel_size_overridden: bool,
    /// Channel names, edited or as read; empty for RGB slides.
    #[serde(default)]
    pub channel_names: Vec<String>,
    /// Datasets the slide is in; empty means Unsorted.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(value_type = Vec<String>))]
    pub datasets: Vec<DatasetId>,
    /// Tag names.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metadata: Vec<KeyValue>,
    /// Annotation counts by class (`""` for unclassified), as last saved.
    /// Counted points are counted one by one.
    #[serde(default)]
    pub annotation_counts: BTreeMap<String, usize>,
    /// Its agent notes in numbers, as last saved.
    #[serde(default, skip_serializing_if = "crate::notes::Tally::is_empty")]
    pub notes: crate::notes::Tally,
    #[serde(default)]
    pub has_thumbnail: bool,
    #[serde(default)]
    pub details: Details,
}

impl Slide {
    /// `info` as this record describes the slide: a pixel size set by hand
    /// and edited channel names replace the file's, and a dataset's mapping
    /// (see [`crate::mapping`]) gives published names their clean ones. Viewers show this, and
    /// analysis runs on it, so measurements are named after the channels
    /// people see.
    pub fn apply_to(&self, info: &crate::SlideInfo) -> crate::SlideInfo {
        let mut info = info.clone();
        if self.pixel_size_overridden
            && let Some([x, y]) = self.pixel_size
        {
            info.microns_per_pixel = Some((x + y) / 2.0);
        }
        if let crate::Channels::Multi { channels, .. } = &mut info.channels {
            let mapping = crate::mapping::Applied::of(self);
            let edited = self.channel_names.len() == channels.len();
            for (i, c) in channels.iter_mut().enumerate() {
                let card = mapping.as_ref().and_then(|m| m.card(&c.name)).cloned();
                // A name someone typed wins over the mapping's.
                if edited && self.channel_names[i] != c.name {
                    c.name.clone_from(&self.channel_names[i]);
                } else if let Some(k) = &card {
                    c.name.clone_from(&k.label);
                }
                c.card = card.map(Box::new);
            }
        }
        info
    }

    /// The stored channel names as people see them: a dataset's mapping
    /// (see [`crate::mapping`]) gives published names their clean ones.
    pub fn shown_channel_names(&self) -> Vec<String> {
        let mapping = crate::mapping::Applied::of(self);
        self.channel_names
            .iter()
            .map(|n| match mapping.as_ref().and_then(|m| m.card(n)) {
                Some(k) => k.label.clone(),
                None => n.clone(),
            })
            .collect()
    }

    /// The value for `key`, preferring a person's value, then imported ones,
    /// then the reader's.
    pub fn value(&self, key: &str) -> Option<&str> {
        let rank = |s: &str| match s {
            SOURCE_USER => 0,
            SOURCE_READER => 2,
            _ => 1,
        };
        self.metadata
            .iter()
            .filter(|kv| kv.key.eq_ignore_ascii_case(key))
            .min_by_key(|kv| rank(&kv.source))
            .map(|kv| kv.value.as_str())
    }

    pub fn as_ref(&self) -> SlideRef {
        SlideRef {
            id: self.id.clone(),
            name: self.name.clone(),
            uri: self.uri.clone(),
        }
    }

    /// The file name of `uri`, for matching CSV rows by path.
    pub fn file_name(&self) -> &str {
        self.uri
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&self.uri)
    }
}

/// A slide to add to a project.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct NewSlide {
    pub name: String,
    pub uri: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub reader: Option<String>,
    #[serde(default)]
    pub series: Option<u32>,
    #[serde(default)]
    pub pixel_size: Option<[f64; 2]>,
    #[serde(default)]
    pub channel_names: Vec<String>,
    /// The public dataset (catalog id) a streamed slide comes from, when it
    /// is added without a PHI check: the store marks it `public_source`
    /// (see [`crate::setup::PUBLIC_SOURCE`]). Ignored for files that are not
    /// URLs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_source: Option<String>,
}

/// Changes to a slide's fields. `None` leaves a field as it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlideUpdate {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// `Some(Some(..))` overrides the pixel size; `Some(None)` resets it to
    /// the file's value.
    #[serde(default)]
    pub pixel_size: Option<Option<[f64; 2]>>,
    /// The pixel size the file reports, recorded when the slide is first
    /// opened. Does not replace an override.
    #[serde(default)]
    pub file_pixel_size: Option<[f64; 2]>,
    #[serde(default)]
    pub channel_names: Option<Vec<String>>,
    #[serde(default)]
    pub reader: Option<String>,
}

/// How a metadata condition compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub enum Op {
    #[serde(rename = "=")]
    Eq,
    #[serde(rename = "!=")]
    Ne,
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = ">")]
    Gt,
    #[serde(rename = ">=")]
    Ge,
    /// The value contains the text, ignoring case.
    #[serde(rename = "contains")]
    Contains,
    /// The slide has the key at all.
    #[serde(rename = "exists")]
    Exists,
}

impl Op {
    pub const ALL: [Op; 8] = [
        Op::Eq,
        Op::Ne,
        Op::Lt,
        Op::Le,
        Op::Gt,
        Op::Ge,
        Op::Contains,
        Op::Exists,
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            Op::Eq => "=",
            Op::Ne => "!=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::Contains => "contains",
            Op::Exists => "exists",
        }
    }

    pub fn parse(s: &str) -> Option<Op> {
        Op::ALL.into_iter().find(|o| o.symbol() == s)
    }
}

/// One key-value condition of a filter, such as `age > 60`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct KvCondition {
    pub key: String,
    pub op: Op,
    #[serde(default)]
    pub value: String,
}

impl KvCondition {
    /// True if any of the slide's values for the key passes. Values that
    /// both parse as numbers compare as numbers; otherwise as text, ignoring
    /// case.
    pub fn matches(&self, slide: &Slide) -> bool {
        let mut values = slide
            .metadata
            .iter()
            .filter(|kv| kv.key.eq_ignore_ascii_case(&self.key))
            .map(|kv| kv.value.as_str());
        match self.op {
            Op::Exists => values.next().is_some(),
            Op::Ne => {
                let vs: Vec<_> = values.collect();
                vs.is_empty()
                    || vs
                        .iter()
                        .all(|v| compare(v, &self.value) != Some(Ordering::Equal))
            }
            op => values.any(|v| match op {
                Op::Contains => v.to_lowercase().contains(&self.value.to_lowercase()),
                _ => compare(v, &self.value).is_some_and(|o| match op {
                    Op::Eq => o == Ordering::Equal,
                    Op::Lt => o == Ordering::Less,
                    Op::Le => o != Ordering::Greater,
                    Op::Gt => o == Ordering::Greater,
                    Op::Ge => o != Ordering::Less,
                    _ => false,
                }),
            }),
        }
    }
}

/// Numbers compare as numbers, everything else as text ignoring case.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => x.partial_cmp(&y),
        _ => Some(a.to_lowercase().cmp(&b.to_lowercase())),
    }
}

/// Which slides a browser tree node holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Every slide in the project.
    #[default]
    All,
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    Dataset(DatasetId),
    /// Slides in no dataset.
    Unsorted,
    /// Slides with this tag.
    Tag(String),
}

/// Stackable conditions over a project's slides; every condition must pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlideFilter {
    #[serde(default)]
    pub scope: Scope,
    /// Text the slide name contains, ignoring case.
    #[serde(default)]
    pub name: Option<String>,
    /// Tags the slide must all have.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metadata: Vec<KvCondition>,
    /// Only slides with agent findings to review or questions to answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notes_to_review: bool,
    /// Only slides whose notes wait for this login: a mention, or an agent's
    /// finding or question when the agent acted for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_for: Option<String>,
}

impl SlideFilter {
    pub fn matches(&self, s: &Slide) -> bool {
        let in_scope = match &self.scope {
            Scope::All => true,
            Scope::Dataset(d) => s.datasets.contains(d),
            Scope::Unsorted => s.datasets.is_empty(),
            Scope::Tag(t) => s.tags.iter().any(|x| x.eq_ignore_ascii_case(t)),
        };
        in_scope
            && self
                .name
                .as_ref()
                .is_none_or(|n| n.is_empty() || s.name.to_lowercase().contains(&n.to_lowercase()))
            && self
                .tags
                .iter()
                .all(|t| s.tags.iter().any(|x| x.eq_ignore_ascii_case(t)))
            && self.metadata.iter().all(|c| c.matches(s))
            && (!self.notes_to_review || s.notes.to_review())
            && self.notes_for.as_ref().is_none_or(|l| s.notes.waits_for(l))
    }

    /// True when nothing narrows the scope's slides.
    pub fn is_empty(&self) -> bool {
        self.name.as_ref().is_none_or(String::is_empty)
            && self.tags.is_empty()
            && self.metadata.is_empty()
            && !self.about_notes()
    }

    /// Only slides with notes can pass, so a store need not read the others.
    pub fn about_notes(&self) -> bool {
        self.notes_to_review || self.notes_for.is_some()
    }
}

/// A filter plus an order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlideQuery {
    #[serde(default)]
    pub filter: SlideFilter,
    /// `name` (default), `added`, or a metadata key.
    #[serde(default)]
    pub sort_by: Option<String>,
    #[serde(default)]
    pub descending: bool,
}

impl SlideQuery {
    /// Keep the slides that pass the filter, in the asked-for order. Slides
    /// without the sort key go last.
    pub fn apply(&self, slides: Vec<Slide>) -> Vec<Slide> {
        let order = self.order(&slides);
        let mut slides: Vec<Option<Slide>> = slides.into_iter().map(Some).collect();
        order.into_iter().filter_map(|i| slides[i].take()).collect()
    }

    /// The places in `slides` of those that pass the filter, in the
    /// asked-for order: what [`SlideQuery::apply`] keeps, without copying
    /// the slides.
    pub fn order(&self, slides: &[Slide]) -> Vec<usize> {
        let mut out: Vec<usize> = (0..slides.len())
            .filter(|&i| self.filter.matches(&slides[i]))
            .collect();
        let key = self.sort_by.as_deref().unwrap_or("name");
        out.sort_by(|&a, &b| {
            let (a, b) = (&slides[a], &slides[b]);
            let o = match key {
                "name" => natural_cmp(&a.name, &b.name),
                "added" => a.details.created_at.cmp(&b.details.created_at),
                k => match (a.value(k), b.value(k)) {
                    (Some(x), Some(y)) => compare(x, y).unwrap_or(Ordering::Equal),
                    (Some(_), None) => return Ordering::Less,
                    (None, Some(_)) => return Ordering::Greater,
                    (None, None) => Ordering::Equal,
                },
            };
            let o = if self.descending { o.reverse() } else { o };
            o.then_with(|| natural_cmp(&a.name, &b.name))
        });
        out
    }
}

/// Compare names so `slide-2` sorts before `slide-10`.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = a.peek().copied().filter(char::is_ascii_digit) {
                    na.push(c);
                    a.next();
                }
                let mut nb = String::new();
                while let Some(c) = b.peek().copied().filter(char::is_ascii_digit) {
                    nb.push(c);
                    b.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// A slide's display settings: the overall adjustment and, for
/// multichannel slides, each channel's colour, range and visibility.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct DisplaySettings {
    pub adjust: crate::DisplayAdjust,
    #[serde(default)]
    pub channels: Vec<crate::ChannelDisplay>,
    /// Named channel sets shown with one tap (see [`crate::views`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub views: Vec<crate::ChannelView>,
}

/// Something removed from a project, kept so [`ProjectStore::restore`] can
/// put it back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TrashEntry {
    pub id: String,
    /// `slide`, `dataset` or `tag`; in the library also `project`. Or
    /// `annotations`: a second set for a slide that has another now. Or
    /// `prediction`: a layer ([`TrashedPrediction`]).
    pub kind: String,
    pub name: String,
    /// What was removed, including a slide's annotations as GeoJSON.
    pub payload: serde_json::Value,
    pub deleted_by: String,
    pub deleted_at: String,
}

/// What a store's trash keeps of a removed prediction layer, beside the layer
/// itself ([`TrashEntry::payload`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashedPrediction {
    pub slide: SlideId,
    /// The layer's id.
    pub layer: String,
    /// [`crate::PredictionLayer::content_fingerprint`] of it.
    pub content: String,
    /// Who saved it, and when.
    pub created_by: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "SlideFiles::is_empty")]
    pub files: SlideFiles,
}

impl TrashedPrediction {
    /// The kind of its entry in the trash.
    pub const KIND: &'static str = "prediction";

    pub fn of(slide: &str, summary: &crate::PredictionSummary) -> Self {
        TrashedPrediction {
            slide: slide.to_owned(),
            layer: summary.id.clone(),
            content: summary.content.clone(),
            created_by: summary.provenance.created_by.clone(),
            created_at: summary.provenance.created_at.clone(),
            files: SlideFiles::new(),
        }
    }

    /// An id for its entry that only this layer has, by the same person and
    /// from the same time: Undo saves a removed layer again, and a store that
    /// finds it under this id puts back the one it has.
    pub fn entry_id(&self) -> String {
        let all = [
            &self.slide,
            &self.layer,
            &self.content,
            &self.created_by,
            &self.created_at,
        ];
        let all = serde_json::to_vec(&all).expect("text is always JSON");
        format!("prediction-{}", crate::prediction::fingerprint(&all))
    }
}

/// What a store's trash keeps of a removed slide ([`TrashEntry::payload`]).
/// Entries made by older versions have the first three fields only.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrashedSlide {
    pub slide: Slide,
    /// `None` when the slide only left a project and its record stayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<AnnotationSet>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<DisplaySettings>,
    /// The pixel size the file gives, when the slide's was set by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_pixel_size: Option<[f64; 2]>,
    /// Agents' notes, as stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phi: Option<TrashedPhi>,
    /// The datasets it was in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datasets: Vec<Dataset>,
    /// Its registrations and check points with other slides.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registrations: Vec<RegistrationRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub check_points: Vec<CheckPoints>,
    /// The files of the slides named by id above.
    #[serde(default, skip_serializing_if = "SlideFiles::is_empty")]
    pub files: SlideFiles,
}

/// The file of each slide an entry in the trash names by id. A store may
/// give the id of a removed slide to another one; its file says which it was.
pub type SlideFiles = std::collections::BTreeMap<SlideId, String>;

/// A removed slide's PHI status, in stores that keep it with the slide.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TrashedPhi {
    pub state: String,
    pub reason: String,
    pub set_by: String,
    pub set_at: String,
}

/// What [`ProjectStore::restore`] put back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Restored {
    /// As in [`TrashEntry::kind`].
    pub kind: String,
    pub name: String,
    /// The id it has now.
    pub id: String,
    /// What could not come back with it, one sentence each.
    #[serde(default)]
    pub left_out: Vec<String>,
}

impl Restored {
    /// Say that a slide's dataset is not there any more.
    pub fn no_dataset(&mut self, name: &str) {
        self.left_out.push(format!(
            "It was in \"{name}\", which has been deleted since."
        ));
    }

    /// Say that `missing` of the `of` slides an entry names are not there.
    pub fn no_slides(&mut self, missing: usize, of: usize) {
        if missing > 0 {
            self.left_out.push(format!(
                "{missing} of its {of} slide{} {} not here any more.",
                if of == 1 { "" } else { "s" },
                if missing == 1 { "is" } else { "are" },
            ));
        }
    }

    /// Say that a registration's other slide is not there.
    pub fn no_registration(&mut self) {
        self.left_out.push(
            "A registration with another slide is gone, as that slide is not here any more.".into(),
        );
    }

    /// Say that the slide had been added again, with annotations.
    pub fn kept_annotations(&mut self) {
        self.left_out.push(
            "The slide had been added again and has other annotations now. The ones from before \
             are still in the trash: put them back to swap the two."
                .into(),
        );
    }
}

/// A slide's annotations as a GeoJSON `FeatureCollection` in QuPath's
/// layout, plus the revision it was loaded at.
///
/// Saves name the revision they started from, so two editors never silently
/// overwrite each other: a stale save returns [`PatinaError::Conflict`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AnnotationSet {
    pub revision: u64,
    pub features: serde_json::Value,
    /// Others' annotations are left out until you have finished the slide:
    /// its project is read independently (docs/server.md).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub others_hidden: bool,
}

impl AnnotationSet {
    /// An empty collection at revision 0.
    pub fn empty() -> Self {
        Self {
            revision: 0,
            features: serde_json::json!({ "type": "FeatureCollection", "features": [] }),
            others_hidden: false,
        }
    }
}

/// One saved revision of a slide's annotations, as kept by a store that
/// keeps history (the server).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RevisionInfo {
    pub revision: u64,
    pub saved_by: String,
    pub saved_at: String,
    /// How many features the revision holds.
    pub features: usize,
    /// Set when the changes in it were made by automation on the saver's
    /// behalf: `agent` (MCP, the viewer relay) or `script` (N62).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

fn unsupported<T>(what: &str) -> Result<T> {
    Err(PatinaError::Unsupported(format!(
        "this project store has no {what}"
    )))
}

/// Which part of a slide's detections to fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectionPart {
    /// The whole set, in the compact form.
    All,
    /// Outlines, classes and runs, without measurements: enough to draw.
    Outlines,
    /// The measurements alone, by detection id
    /// ([`crate::Detections::attach_values`]).
    Values,
}

impl DetectionPart {
    /// The `?format=4&part=` query that asks a server for it.
    pub fn query(self) -> &'static str {
        match self {
            Self::All => "format=4",
            Self::Outlines => "format=4&part=outlines",
            Self::Values => "format=4&part=values",
        }
    }
}

/// A place that keeps projects.
///
/// The organising calls (datasets, tags, key-values, queries, display
/// settings) arrived in Phase 3 and have default bodies that return
/// [`PatinaError::Unsupported`], so a store can grow into them. The local
/// SQLite store (`patina-project`) implements all of them; the server store
/// (Phase 5) will too, adding owners and groups.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait ProjectStore: MaybeSendSync {
    /// Shown in the project browser's source list, such as "This computer"
    /// or a server's name.
    fn display_name(&self) -> &str;

    async fn list_projects(&self) -> Result<Vec<ProjectInfo>>;

    /// One project; `None` when there is none with this id.
    async fn project_info(&self, project: &ProjectId) -> Result<Option<ProjectInfo>> {
        let all = self.list_projects().await?;
        Ok(all.into_iter().find(|p| p.id == *project))
    }

    async fn list_slides(&self, project: &ProjectId) -> Result<Vec<SlideRef>>;

    /// How many slides [`Self::list_slides`] lists.
    async fn count_slides(&self, project: &ProjectId) -> Result<usize> {
        Ok(self.list_slides(project).await?.len())
    }

    async fn load_annotations(&self, project: &ProjectId, slide: &SlideId)
    -> Result<AnnotationSet>;

    /// Save `features` over the stored annotations if they are still at
    /// `base_revision`, and return the new revision.
    async fn save_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: serde_json::Value,
        base_revision: u64,
    ) -> Result<u64>;

    /// [`ProjectStore::save_annotations`], saying the changes were made by
    /// automation (`agent` or `script`) on the signed-in person's behalf,
    /// for stores that keep a revision history. Others ignore `via`.
    async fn save_annotations_via(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: serde_json::Value,
        base_revision: u64,
        via: Option<&str>,
    ) -> Result<u64> {
        let _ = via;
        self.save_annotations(project, slide, features, base_revision)
            .await
    }

    // ---- Phase 4: detections ----

    /// The slide's stored detections, in [`crate::Detections::encode`]
    /// form, or `None` when there are none.
    async fn load_detections(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
    ) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    /// Where a browser can fetch the slide's detections itself, with the
    /// page's own session, so a slide can show while a large set (ORION's
    /// is 73 MB) is still on its way. `None`: read them with
    /// [`Self::load_detections`].
    fn detections_url(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _part: DetectionPart,
    ) -> Option<String> {
        None
    }

    /// One part of the slide's detections (see [`DetectionPart`]), read
    /// as [`Self::load_detections`] reads the whole set. `None` when the
    /// store keeps no parts.
    async fn load_detection_part(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _part: DetectionPart,
    ) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    /// The genes counted in the slide's cells, as
    /// [`crate::genes::Genes::encode_list`] writes them. `None` when this
    /// store does not give out counts gene by gene.
    async fn load_gene_list(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
    ) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    /// The counts of gene `f` of that list, as
    /// [`crate::genes::Genes::encoded_counts`] gives them.
    async fn load_gene_counts(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _f: usize,
    ) -> Result<Vec<u8>> {
        unsupported("gene counts")
    }

    /// Replace the slide's stored detections; `None` deletes them.
    async fn save_detections(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _data: Option<Vec<u8>>,
    ) -> Result<()> {
        unsupported("detection storage")
    }

    /// Replace the slide's stored detections only if what is stored still has
    /// `expected` as its fingerprint (`None` means no detections are stored).
    /// Fails with [`PatinaError::Conflict`] when another set is stored, so
    /// Undo cannot overwrite cells found on another device (#753).
    async fn save_detections_if_match(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        data: Option<Vec<u8>>,
        _expected: Option<&str>,
    ) -> Result<()> {
        self.save_detections(project, slide, data).await
    }

    /// The slide's detections, read. A store that can reads them bit by
    /// bit: the largest slides' take gigabytes, and
    /// [`Self::load_detections`] holds the stored form as well.
    async fn read_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<crate::Detections>> {
        match self.load_detections(project, slide).await? {
            Some(b) => crate::Detections::decode(&b)
                .map(Some)
                .map_err(PatinaError::Backend),
            None => Ok(None),
        }
    }

    /// Replace the slide's stored detections with these, as
    /// [`Self::read_detections`] reads them.
    async fn write_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        detections: &crate::Detections,
    ) -> Result<()> {
        self.save_detections(project, slide, Some(detections.encode()))
            .await
    }

    /// The most bytes one slide's stored detections may take, if this store
    /// has a limit.
    fn detections_limit(&self) -> Option<u64> {
        None
    }

    // ---- Prediction layers (PredictionMap & ScoredPoints) ----

    /// Summaries of every prediction layer saved on `slide`, ordered by id.
    async fn list_predictions(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
    ) -> Result<Vec<crate::prediction::PredictionSummary>> {
        Ok(Vec::new())
    }

    /// URL of the slide's prediction layers endpoint when the browser fetches
    /// them directly with its session cookie.
    fn predictions_url(&self, _project: &ProjectId, _slide: &SlideId) -> Option<String> {
        None
    }

    /// The stored compact `PPRD` bytes of prediction layer `layer_id`, or `None`.
    async fn load_prediction(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _layer_id: &str,
    ) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    /// Save (or replace) prediction layer `layer_id` on `slide`; `None` deletes it.
    async fn save_prediction(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _layer_id: &str,
        _data: Option<Vec<u8>>,
    ) -> Result<()> {
        unsupported("prediction layers")
    }

    // ---- Phase 15: agent notes ----

    /// The slide's agent notes, in [`crate::notes::NoteSet::encode`] form,
    /// or `None` when there are none. Stores without notes say so, so the
    /// app can keep them for the session and tell the person.
    async fn load_notes(&self, _project: &ProjectId, _slide: &SlideId) -> Result<Option<String>> {
        unsupported("agent notes")
    }

    /// Replace the slide's notes; `None` deletes them.
    async fn save_notes(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _json: Option<String>,
    ) -> Result<()> {
        unsupported("agent notes")
    }

    /// Make one change to the slide's notes as `who` and return what it
    /// made and the notes as they now stand. Stores that keep notes
    /// whole apply it here; a server applies it to its own copy as the
    /// signed-in user, so two windows posting at once both land.
    async fn apply_notes(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        op: &crate::notes::Op,
        who: &crate::notes::Author,
        now: Option<String>,
    ) -> Result<(crate::notes::Applied, String)> {
        let mut set = match self.load_notes(project, slide).await? {
            Some(json) => crate::notes::NoteSet::decode(&json).map_err(PatinaError::Backend)?,
            None => crate::notes::NoteSet::new(),
        };
        let out = set
            .apply(op.clone(), who, now)
            .map_err(PatinaError::Forbidden)?;
        let json = set.encode();
        self.save_notes(project, slide, Some(json.clone())).await?;
        Ok((out, json))
    }

    /// The slide's notes revision ([`crate::notes::NoteSet::rev`]), 0
    /// with none: a cheap check for live sync.
    async fn notes_rev(&self, project: &ProjectId, slide: &SlideId) -> Result<u64> {
        Ok(match self.load_notes(project, slide).await? {
            Some(json) => {
                crate::notes::NoteSet::decode(&json)
                    .map_err(PatinaError::Backend)?
                    .rev
            }
            None => 0,
        })
    }

    // ---- Phase 3: organising a project ----

    async fn update_project(
        &self,
        _project: &ProjectId,
        _name: Option<String>,
        _description: Option<String>,
    ) -> Result<ProjectInfo> {
        unsupported("project editing")
    }

    async fn list_datasets(&self, _project: &ProjectId) -> Result<Vec<Dataset>> {
        unsupported("datasets")
    }

    async fn create_dataset(
        &self,
        _project: &ProjectId,
        _name: &str,
        _description: &str,
    ) -> Result<Dataset> {
        unsupported("datasets")
    }

    async fn update_dataset(
        &self,
        _project: &ProjectId,
        _dataset: &DatasetId,
        _name: Option<String>,
        _description: Option<String>,
    ) -> Result<Dataset> {
        unsupported("datasets")
    }

    /// Delete a dataset. Its slides stay in the project: in their other
    /// datasets, or Unsorted.
    async fn delete_dataset(&self, _project: &ProjectId, _dataset: &DatasetId) -> Result<()> {
        unsupported("datasets")
    }

    /// Put slides in a dataset (they stay in any others). Returns how many
    /// links are new.
    async fn link_slides(
        &self,
        _project: &ProjectId,
        _dataset: &DatasetId,
        _slides: &[SlideId],
    ) -> Result<usize> {
        unsupported("datasets")
    }

    /// Take slides out of a dataset. Returns how many links went.
    async fn unlink_slides(
        &self,
        _project: &ProjectId,
        _dataset: &DatasetId,
        _slides: &[SlideId],
    ) -> Result<usize> {
        unsupported("datasets")
    }

    async fn add_slide(&self, _project: &ProjectId, _slide: NewSlide) -> Result<SlideId> {
        unsupported("adding slides")
    }

    async fn get_slide(&self, _project: &ProjectId, _slide: &SlideId) -> Result<Slide> {
        unsupported("slide records")
    }

    /// The slides that pass `query`, with tags, datasets and metadata.
    async fn query_slides(&self, _project: &ProjectId, _query: &SlideQuery) -> Result<Vec<Slide>> {
        unsupported("slide queries")
    }

    async fn update_slide(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _update: SlideUpdate,
    ) -> Result<Slide> {
        unsupported("slide editing")
    }

    /// Remove slides from the project. Their annotations and metadata go to
    /// the project trash; the slide files are never touched.
    async fn remove_slides(&self, _project: &ProjectId, _slides: &[SlideId]) -> Result<usize> {
        unsupported("removing slides")
    }

    async fn list_tags(&self, _project: &ProjectId) -> Result<Vec<Tag>> {
        unsupported("tags")
    }

    /// Change a tag's name, description or colour.
    async fn update_tag(
        &self,
        _project: &ProjectId,
        _tag: &str,
        _name: Option<String>,
        _description: Option<String>,
        _colour: Option<Option<String>>,
    ) -> Result<Tag> {
        unsupported("tags")
    }

    /// Delete a tag from the project and every slide.
    async fn delete_tag(&self, _project: &ProjectId, _tag: &str) -> Result<()> {
        unsupported("tags")
    }

    /// Add and remove tags, by name, on slides. Tags that do not exist yet
    /// are created.
    async fn tag_slides(
        &self,
        _project: &ProjectId,
        _slides: &[SlideId],
        _add: &[String],
        _remove: &[String],
    ) -> Result<()> {
        unsupported("tags")
    }

    /// Set pairs on slides under `source`, replacing that source's value for
    /// each key.
    async fn set_metadata(
        &self,
        _project: &ProjectId,
        _slides: &[SlideId],
        _source: &str,
        _pairs: &[(String, String)],
    ) -> Result<()> {
        unsupported("metadata")
    }

    /// Remove keys from slides, from one source or (`None`) every source.
    /// Returns how many pairs went.
    async fn remove_metadata(
        &self,
        _project: &ProjectId,
        _slides: &[SlideId],
        _source: Option<&str>,
        _keys: &[String],
    ) -> Result<usize> {
        unsupported("metadata")
    }

    /// Replace everything under `source` with `rows`, in one transaction.
    /// This is how a CSV re-import replaces the last one.
    async fn replace_metadata_source(
        &self,
        _project: &ProjectId,
        _source: &str,
        _rows: &[(SlideId, Vec<(String, String)>)],
    ) -> Result<()> {
        unsupported("metadata")
    }

    async fn load_display(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
    ) -> Result<Option<DisplaySettings>> {
        unsupported("display settings")
    }

    /// Save display settings on slides; `None` resets them to defaults.
    async fn save_display(
        &self,
        _project: &ProjectId,
        _slides: &[SlideId],
        _settings: Option<&DisplaySettings>,
    ) -> Result<()> {
        unsupported("display settings")
    }

    /// The viewer opened this slide: a server keeps it for the person's
    /// home page ("Continue", "Recent slides"). Local stores ignore it.
    async fn slide_opened(&self, _project: &ProjectId, _slide: &SlideId) -> Result<()> {
        Ok(())
    }

    /// A slide's thumbnail as PNG bytes.
    async fn thumbnail(&self, _project: &ProjectId, _slide: &SlideId) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    async fn set_thumbnail(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _png: &[u8],
    ) -> Result<()> {
        unsupported("thumbnails")
    }

    async fn list_trash(&self, _project: &ProjectId) -> Result<Vec<TrashEntry>> {
        unsupported("a trash")
    }

    /// Put an entry of the trash back as it was, and take it out of the
    /// trash. A set of `annotations` changes places with the slide's
    /// present one, which is in the trash afterwards. What an entry refers
    /// to may be gone by now; [`Restored::left_out`] says what is missing.
    async fn restore(&self, _project: &ProjectId, _entry: &str) -> Result<Restored> {
        unsupported("putting things back from the trash")
    }

    // ---- Phase 5: permissions and history ----

    /// What the signed-in user may do in `project`. Local stores allow
    /// everything; the server answers from the project's group.
    async fn access(&self, _project: &ProjectId) -> Result<crate::Access> {
        Ok(crate::Access::local(""))
    }

    /// Earlier revisions of a slide's annotations, newest first.
    async fn annotation_revisions(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
    ) -> Result<Vec<RevisionInfo>> {
        unsupported("annotation history")
    }

    /// A slide's annotations as they were at `revision`.
    async fn annotations_at(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _revision: u64,
    ) -> Result<AnnotationSet> {
        unsupported("annotation history")
    }

    /// Point slides whose path starts with `from` at `to` instead, for files
    /// that moved. Returns how many changed.
    async fn relink(&self, _project: &ProjectId, _from: &str, _to: &str) -> Result<usize> {
        unsupported("relinking")
    }

    // ---- Phase 7: registrations between slides ----

    /// Every registration in the project.
    async fn list_registrations(&self, _project: &ProjectId) -> Result<Vec<RegistrationRecord>> {
        Ok(Vec::new())
    }

    /// Create (empty `id`) or replace a registration. Returns it as stored,
    /// with its id, revision and times.
    async fn save_registration(
        &self,
        _project: &ProjectId,
        _record: &RegistrationRecord,
    ) -> Result<RegistrationRecord> {
        unsupported("registrations")
    }

    async fn delete_registration(&self, _project: &ProjectId, _id: &RegistrationId) -> Result<()> {
        unsupported("registrations")
    }

    /// Every set of check points in the project.
    async fn list_check_points(&self, _project: &ProjectId) -> Result<Vec<CheckPoints>> {
        Ok(Vec::new())
    }

    /// Replace the check points between two slides, whichever way round they
    /// were saved. Saving none removes the set.
    async fn save_check_points(&self, _project: &ProjectId, _check: &CheckPoints) -> Result<()> {
        unsupported("check points")
    }

    // ---- patient and sample data (crate::clinical) ----

    /// The project's tables of patients and samples, the oldest first.
    async fn list_clinical(&self, _project: &ProjectId) -> Result<Vec<Table>> {
        Ok(Vec::new())
    }

    /// Its patients: of its slides and of every scan it has, with what the
    /// tables say about them.
    async fn list_patients(&self, project: &ProjectId) -> Result<Vec<Patient>> {
        let mut images = self.query_slides(project, &SlideQuery::default()).await?;
        images.extend(crate::scans::as_images(&self.list_scans(project).await?));
        let tables = self.list_clinical(project).await?;
        Ok(crate::clinical::patients(&tables, &images))
    }

    /// The patients of every project here that has patient data, as one list
    /// ([`crate::clinical::across`]), and those projects.
    async fn patients_across(&self) -> Result<(Vec<Patient>, Vec<Place>)> {
        let (mut all, mut places) = (Vec::new(), Vec::new());
        for p in self.list_projects().await? {
            if self.list_clinical(&p.id).await?.is_empty() {
                continue;
            }
            let place = Place {
                id: p.id.to_string(),
                name: p.name,
            };
            all.push((place.clone(), self.list_patients(&p.id).await?));
            places.push(place);
        }
        Ok((crate::clinical::across(all, true), places))
    }

    /// Add a table, or replace the one with its id. Returns it as stored,
    /// with who added it and when.
    async fn save_clinical(&self, _project: &ProjectId, _table: &Table) -> Result<Table> {
        unsupported("patient data")
    }

    async fn delete_clinical(&self, _project: &ProjectId, _id: &str) -> Result<()> {
        unsupported("patient data")
    }

    // ---- scans of public studies (crate::scans) ----

    /// The scans the project has from public studies, one set for each
    /// catalog dataset, the oldest first.
    async fn list_scans(&self, _project: &ProjectId) -> Result<Vec<ScanSet>> {
        Ok(Vec::new())
    }

    /// Add a set, or replace the one of its dataset. Returns it as stored.
    async fn save_scans(&self, _project: &ProjectId, _set: &ScanSet) -> Result<ScanSet> {
        unsupported("scans")
    }

    async fn delete_scans(&self, _project: &ProjectId, _catalog: &str) -> Result<()> {
        unsupported("scans")
    }

    // ---- study setup (crate::setup) ----

    /// Register a set of slide files with their cases, dataset and tags.
    /// A store that can open slide files itself (a server) does it here;
    /// for a local store the caller opens files and runs
    /// [`crate::setup::register`].
    async fn register_slides(
        &self,
        _project: &ProjectId,
        _req: &crate::setup::RegisterRequest,
    ) -> Result<crate::setup::RegisterResult> {
        unsupported("registering slides")
    }

    /// Every slide in the project with its PHI status.
    async fn phi_states(&self, _project: &ProjectId) -> Result<Vec<crate::setup::PhiStatus>> {
        unsupported("PHI status")
    }

    /// Set slides' PHI status by hand ([`crate::setup::phi_by_hand`] says
    /// which states may be). Returns how many slides were set.
    async fn set_phi(
        &self,
        _project: &ProjectId,
        _slides: &[SlideId],
        _state: &str,
        _reason: &str,
    ) -> Result<usize> {
        unsupported("PHI status")
    }

    /// Record a person's sign-off of a slide's PHI review: check the
    /// decision sheet ([`crate::review_sheet`]) is complete, write the
    /// sign-off pairs and set the slide's PHI status to what the answers
    /// imply (`contains_phi` or `deidentified`). Returns that status. Only
    /// a person may sign off; callers refuse agents and scripts.
    async fn sign_off_phi(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _note: Option<String>,
    ) -> Result<String> {
        unsupported("signing off a PHI review")
    }

    /// Sign off, together, the named slides whose PHI check found nothing
    /// ([`crate::review_sheet::clean`]), each exactly as
    /// [`Self::sign_off_phi`] would; the rest are skipped with a reason.
    /// Returns `{signed, skipped, slides, skipped_slides}`. A person's
    /// step, like every sign-off. A server does it in one request.
    async fn sign_off_clean_phi(
        &self,
        project: &ProjectId,
        slides: &[SlideId],
        note: Option<String>,
    ) -> Result<serde_json::Value> {
        let mut signed = Vec::new();
        let mut skipped = Vec::new();
        for id in slides {
            let s = self.get_slide(project, id).await?;
            let features = self.load_annotations(project, id).await?.features;
            let sheet = crate::review_sheet::build(&s, &features);
            if !crate::review_sheet::clean(&sheet) {
                skipped.push(serde_json::json!({
                    "slide": s.id,
                    "name": s.name,
                    "why": crate::review_sheet::not_clean_reason(&sheet),
                }));
                continue;
            }
            let phi = self.sign_off_phi(project, id, note.clone()).await?;
            signed.push(serde_json::json!({ "slide": s.id, "name": s.name, "phi": phi }));
        }
        Ok(serde_json::json!({
            "signed": signed.len(),
            "skipped": skipped.len(),
            "slides": signed,
            "skipped_slides": skipped,
        }))
    }

    /// Approve a case ([`crate::case_approval`]): take the suggestions on
    /// its unanswered items and sign off every slide not signed off yet, or
    /// nothing at all when any slide is in the way. `slides` are the ones
    /// the person was shown. A person's step, like every sign-off.
    async fn approve_case_phi(
        &self,
        _project: &ProjectId,
        _case: &str,
        _slides: &[SlideId],
        _note: Option<String>,
    ) -> Result<serde_json::Value> {
        unsupported("approving a whole case")
    }

    /// The PHI rules this store checks slides under, which decide whether
    /// a slide's check is out of date ([`crate::phi_rules`]). A store on
    /// this computer uses this program's; a server's store says the
    /// server's, or `None` when the server does not say.
    fn phi_rules(&self) -> Option<crate::phi_rules::Current> {
        crate::phi_rules::current()
    }

    /// The real values of a slide's metadata fields by location (as the
    /// PHI check names them), for a person reviewing its decision sheet.
    /// Stores that cannot read the slide's file say so.
    async fn phi_values(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        unsupported("reading a slide's metadata values")
    }

    /// Answer one item of a slide's PHI review, or clear it, as the person
    /// signed in. True when the store recorded it; false when it leaves
    /// that to the caller, as a project on this computer does.
    async fn answer_phi(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _key: &str,
        _answer: Option<crate::review_sheet::Answer>,
    ) -> Result<bool> {
        Ok(false)
    }

    /// Record a second check of a signed-off slide by someone other than
    /// its signer ([`crate::review_sheet::second_check`]). Sending it back
    /// withdraws the sign-off and returns the PHI status to `flagged`;
    /// returns the new status, if it changed. Only a person does this.
    async fn second_check_phi(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _verdict: crate::review_sheet::Verdict,
        _note: Option<String>,
    ) -> Result<Option<String>> {
        unsupported("second checks of a PHI review")
    }

    /// Make a de-identified copy of a signed-off slide from its reviewer's
    /// answers and add it to the project as a new slide with PHI status
    /// `deidentified`; the original is only read. Returns the copy's slide
    /// id and name and what the copy left out (`patina_phi::deid`).
    async fn make_deid_copy(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
    ) -> Result<serde_json::Value> {
        unsupported("de-identified copies")
    }

    /// Keep the automated PHI check's verdict as the slide's status
    /// ([`crate::setup::phi_after_check`]). Stores without PHI status
    /// ignore it; a server keeps its own.
    async fn record_phi_check(
        &self,
        _project: &ProjectId,
        _slide: &SlideId,
        _flagged: bool,
    ) -> Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct MemoryProject {
    info: Option<ProjectInfo>,
    slides: Vec<SlideRef>,
    annotations: BTreeMap<SlideId, AnnotationSet>,
    detections: BTreeMap<SlideId, Vec<u8>>,
    predictions: BTreeMap<SlideId, BTreeMap<String, Vec<u8>>>,
    notes: BTreeMap<SlideId, String>,
    registrations: BTreeMap<u64, RegistrationRecord>,
    next_registration: u64,
    check_points: Vec<CheckPoints>,
    clinical: Vec<Table>,
    scans: Vec<ScanSet>,
}

/// An in-memory [`ProjectStore`] for tests and for the viewer before local
/// projects land in Phase 3.
#[derive(Default)]
pub struct MemoryStore {
    projects: Mutex<BTreeMap<ProjectId, MemoryProject>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_project(&self, id: &str, name: &str) {
        let mut projects = self.projects.lock().expect("store lock");
        projects.entry(id.to_owned()).or_default().info = Some(ProjectInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            description: String::new(),
            details: Details::default(),
        });
    }

    pub fn add_slide(&self, project: &str, slide: SlideRef) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        p.slides.push(slide);
        Ok(())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ProjectStore for MemoryStore {
    fn display_name(&self) -> &str {
        "This computer"
    }

    async fn list_projects(&self) -> Result<Vec<ProjectInfo>> {
        let projects = self.projects.lock().expect("store lock");
        Ok(projects.values().filter_map(|p| p.info.clone()).collect())
    }

    async fn list_slides(&self, project: &ProjectId) -> Result<Vec<SlideRef>> {
        let projects = self.projects.lock().expect("store lock");
        projects
            .get(project)
            .map(|p| p.slides.clone())
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))
    }

    async fn load_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<AnnotationSet> {
        let projects = self.projects.lock().expect("store lock");
        let p = projects
            .get(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        Ok(p.annotations
            .get(slide)
            .cloned()
            .unwrap_or_else(AnnotationSet::empty))
    }

    async fn save_annotations(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        features: serde_json::Value,
        base_revision: u64,
    ) -> Result<u64> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let current = p.annotations.get(slide).map_or(0, |a| a.revision);
        if current != base_revision {
            return Err(PatinaError::Conflict {
                expected: base_revision,
                actual: current,
            });
        }
        let revision = current + 1;
        p.annotations.insert(
            slide.clone(),
            AnnotationSet {
                revision,
                features,
                others_hidden: false,
            },
        );
        Ok(revision)
    }

    async fn load_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Option<Vec<u8>>> {
        let projects = self.projects.lock().expect("store lock");
        let p = projects
            .get(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        Ok(p.detections.get(slide).cloned())
    }

    async fn save_detections(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        match data {
            Some(d) => p.detections.insert(slide.clone(), d),
            None => p.detections.remove(slide),
        };
        Ok(())
    }

    async fn list_predictions(
        &self,
        project: &ProjectId,
        slide: &SlideId,
    ) -> Result<Vec<crate::prediction::PredictionSummary>> {
        let projects = self.projects.lock().expect("store lock");
        let p = projects
            .get(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let Some(layers) = p.predictions.get(slide) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(layers.len());
        for data in layers.values() {
            out.push(
                crate::prediction::PredictionLayer::decode_summary(data)
                    .map_err(PatinaError::Backend)?,
            );
        }
        Ok(out)
    }

    async fn load_prediction(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        layer_id: &str,
    ) -> Result<Option<Vec<u8>>> {
        let projects = self.projects.lock().expect("store lock");
        let p = projects
            .get(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        Ok(p.predictions
            .get(slide)
            .and_then(|m| m.get(layer_id))
            .cloned())
    }

    async fn save_prediction(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        layer_id: &str,
        data: Option<Vec<u8>>,
    ) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        match data {
            Some(d) => {
                p.predictions
                    .entry(slide.clone())
                    .or_default()
                    .insert(layer_id.to_owned(), d);
            }
            None => {
                if let Some(m) = p.predictions.get_mut(slide) {
                    m.remove(layer_id);
                }
            }
        }
        Ok(())
    }

    async fn load_notes(&self, project: &ProjectId, slide: &SlideId) -> Result<Option<String>> {
        let projects = self.projects.lock().expect("store lock");
        let p = projects
            .get(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        Ok(p.notes.get(slide).cloned())
    }

    async fn save_notes(
        &self,
        project: &ProjectId,
        slide: &SlideId,
        json: Option<String>,
    ) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        match json {
            Some(d) => p.notes.insert(slide.clone(), d),
            None => p.notes.remove(slide),
        };
        Ok(())
    }

    async fn list_registrations(&self, project: &ProjectId) -> Result<Vec<RegistrationRecord>> {
        let projects = self.projects.lock().expect("store lock");
        let p = projects
            .get(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        Ok(p.registrations.values().cloned().collect())
    }

    async fn save_registration(
        &self,
        project: &ProjectId,
        record: &RegistrationRecord,
    ) -> Result<RegistrationRecord> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let t = crate::time::now_rfc3339().unwrap_or_default();
        let mut r = record.clone();
        let id = if r.id.is_empty() {
            p.next_registration += 1;
            r.revision = 1;
            r.created_at = t.clone();
            p.next_registration
        } else {
            let id: u64 =
                r.id.parse()
                    .map_err(|_| PatinaError::NotFound(format!("registration {}", r.id)))?;
            let old = p
                .registrations
                .get(&id)
                .ok_or_else(|| PatinaError::NotFound(format!("registration {id}")))?;
            r.revision = old.revision + 1;
            r.created_at = old.created_at.clone();
            r.created_by = old.created_by.clone();
            id
        };
        r.id = id.to_string();
        r.updated_at = t;
        p.registrations.insert(id, r.clone());
        Ok(r)
    }

    async fn delete_registration(&self, project: &ProjectId, id: &RegistrationId) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let key: u64 = id
            .parse()
            .map_err(|_| PatinaError::NotFound(format!("registration {id}")))?;
        p.registrations
            .remove(&key)
            .map(|_| ())
            .ok_or_else(|| PatinaError::NotFound(format!("registration {id}")))
    }

    async fn list_clinical(&self, project: &ProjectId) -> Result<Vec<Table>> {
        let projects = self.projects.lock().expect("store lock");
        projects
            .get(project)
            .map(|p| p.clinical.clone())
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))
    }

    async fn save_clinical(&self, project: &ProjectId, table: &Table) -> Result<Table> {
        table.check().map_err(PatinaError::Backend)?;
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let now = crate::time::now_rfc3339().unwrap_or_default();
        match p.clinical.iter_mut().find(|t| t.id == table.id) {
            Some(old) => {
                *old = table.stored(Some(&*old), "", &now);
                Ok(old.clone())
            }
            None => {
                p.clinical.push(table.stored(None, "", &now));
                Ok(p.clinical[p.clinical.len() - 1].clone())
            }
        }
    }

    async fn delete_clinical(&self, project: &ProjectId, id: &str) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let had = p.clinical.len();
        p.clinical.retain(|t| t.id != id);
        if p.clinical.len() == had {
            return Err(PatinaError::NotFound(format!("patient data {id}")));
        }
        Ok(())
    }

    async fn list_scans(&self, project: &ProjectId) -> Result<Vec<ScanSet>> {
        let projects = self.projects.lock().expect("store lock");
        projects
            .get(project)
            .map(|p| p.scans.clone())
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))
    }

    async fn save_scans(&self, project: &ProjectId, set: &ScanSet) -> Result<ScanSet> {
        set.check().map_err(PatinaError::Backend)?;
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let now = crate::time::now_rfc3339().unwrap_or_default();
        match p.scans.iter_mut().find(|t| t.catalog == set.catalog) {
            Some(old) => {
                *old = set.stored(Some(&*old), "", &now);
                Ok(old.clone())
            }
            None => {
                p.scans.push(set.stored(None, "", &now));
                Ok(p.scans[p.scans.len() - 1].clone())
            }
        }
    }

    async fn delete_scans(&self, project: &ProjectId, catalog: &str) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        let had = p.scans.len();
        p.scans.retain(|t| t.catalog != catalog);
        if p.scans.len() == had {
            return Err(PatinaError::NotFound(format!("scans of {catalog}")));
        }
        Ok(())
    }

    async fn list_check_points(&self, project: &ProjectId) -> Result<Vec<CheckPoints>> {
        let projects = self.projects.lock().expect("store lock");
        projects
            .get(project)
            .map(|p| p.check_points.clone())
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))
    }

    async fn save_check_points(&self, project: &ProjectId, check: &CheckPoints) -> Result<()> {
        let mut projects = self.projects.lock().expect("store lock");
        let p = projects
            .get_mut(project)
            .ok_or_else(|| PatinaError::NotFound(format!("project {project}")))?;
        p.check_points
            .retain(|c| !c.links(&check.fixed, &check.moving));
        if !check.points.is_empty() {
            p.check_points.push(check.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration(details: serde_json::Value, error_um: Option<f64>) -> RegistrationRecord {
        serde_json::from_value(serde_json::json!({
            "id": "r", "fixed": "a", "moving": "b",
            "transform": crate::Transform::affine([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
            "method": "similarity", "error_um": error_um, "details": details,
        }))
        .unwrap()
    }

    #[test]
    fn a_registration_gives_an_error_only_when_verified() {
        use serde_json::json;
        // As saved before the status was kept: nothing checked, read as 0.
        let old = registration(json!({"checks": 0, "inliers": 0}), Some(0.0));
        assert_eq!(old.status(), RegistrationStatus::Failed);
        assert_eq!(old.verified_error_um(), None);
        assert!(old.trust().starts_with("registration failed"));
        let old = registration(json!({"checks": 2, "inliers": 143}), Some(14.4));
        assert_eq!(old.status(), RegistrationStatus::NotVerified);
        assert_eq!(old.trust(), "registration not verified");
        let old = registration(json!({"checks": 24, "inliers": 143}), Some(1.5));
        assert_eq!(old.verified_error_um(), Some((1.5, None)));
        // As saved now.
        let new = registration(json!({"status": "verified"}), Some(12.0));
        assert_eq!(
            new.trust(),
            "median error ≤12.0 µm, 90th percentile not established, a few cells"
        );
        let new = registration(
            json!({"status": "not_verified", "error_before_warp": 0.6}),
            None,
        );
        assert_eq!(new.trust(), "deformable registration, not verified");
    }

    fn check(points: &[([f64; 2], [f64; 2])]) -> CheckPoints {
        CheckPoints {
            fixed: "a".into(),
            moving: "b".into(),
            points: points
                .iter()
                .map(|&(moving, fixed)| crate::PointPair { moving, fixed })
                .collect(),
        }
    }

    #[test]
    fn check_points_measure_an_alignment_without_changing_it() {
        use serde_json::json;
        // Off by 1 to 6 pixels of 0.5 µm at six places.
        let off = |n: usize| {
            let v: Vec<_> = (1..=n)
                .map(|i| ([100.0 * i as f64, 0.0], [100.0 * i as f64, i as f64]))
                .collect();
            check(&v)
        };
        let mut warp = registration(json!({"status": "not_verified"}), None);
        let before = warp.transform.clone();
        // Too few to give an error, but each one's distance is kept.
        warp.measure_at(Some(&off(4)), Some(0.5));
        assert_eq!(warp.status(), RegistrationStatus::NotVerified);
        assert_eq!(warp.details["check_points"]["count"], 4);
        warp.measure_at(Some(&off(6)), Some(0.5));
        assert_eq!(warp.transform, before);
        assert_eq!(warp.verified_error_um(), Some((2.0, Some(3.0))));
        assert_eq!(
            warp.trust(),
            "median error 2.0 µm at 6 check points (largest 3.0 µm), single-cell level"
        );
        // The same points saved the other way round say the same.
        warp.measure_at(Some(&off(6).towards("b")), Some(0.5));
        assert_eq!(warp.checked().unwrap().median_um, 2.0);
        // Taken away again, the points leave nothing behind.
        warp.measure_at(None, Some(0.5));
        assert_eq!(warp.status(), RegistrationStatus::NotVerified);

        // They count over Patina's own check, for better and for worse.
        let mut own = registration(json!({"status": "verified"}), Some(400.0));
        own.measure_at(Some(&off(6)), Some(0.5));
        assert_eq!(own.verified_error_um().unwrap().0, 2.0);
        let mut failed = registration(json!({"status": "failed"}), None);
        failed.measure_at(Some(&off(6)), Some(100.0));
        assert_eq!(failed.status(), RegistrationStatus::Failed);
        assert_eq!(
            failed.trust(),
            "registration failed, 400 µm off at 6 check points"
        );
        failed.measure_at(Some(&off(6)), Some(0.5));
        assert_eq!(failed.status(), RegistrationStatus::Verified);
    }

    /// Points an alignment was fitted to say nothing about its error.
    #[test]
    fn fitted_landmarks_do_not_check_their_own_fit() {
        let points: Vec<_> = (0..6)
            .map(|i| ([100.0 * f64::from(i), 0.0], [100.0 * f64::from(i), 0.0]))
            .collect();
        let mut r = registration(serde_json::Value::Null, None);
        r.method = "landmarks".into();
        r.landmarks = check(&points[..3]).points;
        r.measure_at(Some(&check(&points)), Some(0.5));
        let e = &r.details["check_points"]["errors_um"];
        assert!(e[0].is_null() && e[3].is_number(), "{e}");
        assert_eq!(r.status(), RegistrationStatus::NotVerified);
    }

    #[test]
    fn stale_save_is_a_conflict() {
        let store = MemoryStore::new();
        store.add_project("p", "Project");
        let p = "p".to_owned();
        let s = "s1".to_owned();
        pollster::block_on(async {
            let a = store.load_annotations(&p, &s).await.unwrap();
            assert_eq!(a.revision, 0);
            let r1 = store
                .save_annotations(&p, &s, AnnotationSet::empty().features, a.revision)
                .await
                .unwrap();
            assert_eq!(r1, 1);
            let err = store
                .save_annotations(&p, &s, AnnotationSet::empty().features, 0)
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                PatinaError::Conflict {
                    expected: 0,
                    actual: 1
                }
            ));
        });
    }
}
