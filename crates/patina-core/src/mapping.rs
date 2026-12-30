//! Clean names for published channels and channel groups. A dataset's
//! mapping also holds its annotation labels: see [`crate::labels`].
//!
//! A dataset's files name their channels however the publisher did
//! (`06_CD68_Argo535`). A **mapping** (`catalog/mappings/<dataset>.toml`)
//! says what each published name means: the marker, the dye, the antibody,
//! what the marker shows and where each fact comes from. Marker facts that
//! hold for any dataset are in the shared list (`catalog/lists/markers.toml`).
//!
//! Applying a mapping to a project slide keeps a copy with the slide, as a
//! key-value pair ([`KEY_MAPPING`]). [`crate::Slide::apply_to`] then shows
//! the clean names and puts a [`ChannelCard`] on each channel. The file, and
//! the names stored for it, never change; removing the pair brings the
//! published names back. Because the slide holds its own copy, a newer
//! mapping in a newer Patina changes nothing until someone takes it.
//!
//! The format is described in `docs/reference/mappings.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::markers::parse_name;
use crate::project::{ProjectId, ProjectStore, SlideId};
use crate::views::key;
use crate::{ChannelInfo, ChannelView, Slide, ViewChannel};

/// The mapping format version this crate reads.
pub const SCHEMA: u32 = 1;
/// Source of the pair a mapping is kept under.
pub const SOURCE_MAPPING: &str = "mapping";
/// The mapping on a slide, as JSON ([`Applied`]). Kept with the slide but
/// not shown as a column or in the pairs list.
pub const KEY_MAPPING: &str = "Channel mapping";

const MARKERS: &str = include_str!("../../../catalog/lists/markers.toml");
/// Every file in `catalog/mappings/` (a test checks none is missing).
const MAPPINGS: &[(&str, &str)] = &[
    (
        "bonemarrowwsi-pediatricleukemia.toml",
        include_str!("../../../catalog/mappings/bonemarrowwsi-pediatricleukemia.toml"),
    ),
    (
        "camelyon16.toml",
        include_str!("../../../catalog/mappings/camelyon16.toml"),
    ),
    (
        "camelyon17.toml",
        include_str!("../../../catalog/mappings/camelyon17.toml"),
    ),
    (
        "cobra-resections.toml",
        include_str!("../../../catalog/mappings/cobra-resections.toml"),
    ),
    (
        "htan-ohsu.toml",
        include_str!("../../../catalog/mappings/htan-ohsu.toml"),
    ),
    (
        "monkey.toml",
        include_str!("../../../catalog/mappings/monkey.toml"),
    ),
    (
        "orion-crc.toml",
        include_str!("../../../catalog/mappings/orion-crc.toml"),
    ),
    (
        "tcga-blca.toml",
        include_str!("../../../catalog/mappings/tcga-blca.toml"),
    ),
    (
        "tcga-brca.toml",
        include_str!("../../../catalog/mappings/tcga-brca.toml"),
    ),
    (
        "tcga-cesc.toml",
        include_str!("../../../catalog/mappings/tcga-cesc.toml"),
    ),
    (
        "tcga-coad.toml",
        include_str!("../../../catalog/mappings/tcga-coad.toml"),
    ),
    (
        "tcga-esca.toml",
        include_str!("../../../catalog/mappings/tcga-esca.toml"),
    ),
    (
        "tcga-gbm.toml",
        include_str!("../../../catalog/mappings/tcga-gbm.toml"),
    ),
    (
        "tcga-hnsc.toml",
        include_str!("../../../catalog/mappings/tcga-hnsc.toml"),
    ),
    (
        "tcga-kirc.toml",
        include_str!("../../../catalog/mappings/tcga-kirc.toml"),
    ),
    (
        "tcga-kirp.toml",
        include_str!("../../../catalog/mappings/tcga-kirp.toml"),
    ),
    (
        "tcga-lgg.toml",
        include_str!("../../../catalog/mappings/tcga-lgg.toml"),
    ),
    (
        "tcga-lihc.toml",
        include_str!("../../../catalog/mappings/tcga-lihc.toml"),
    ),
    (
        "tcga-luad.toml",
        include_str!("../../../catalog/mappings/tcga-luad.toml"),
    ),
    (
        "tcga-lusc.toml",
        include_str!("../../../catalog/mappings/tcga-lusc.toml"),
    ),
    (
        "tcga-ov.toml",
        include_str!("../../../catalog/mappings/tcga-ov.toml"),
    ),
    (
        "tcga-paad.toml",
        include_str!("../../../catalog/mappings/tcga-paad.toml"),
    ),
    (
        "tcga-pcpg.toml",
        include_str!("../../../catalog/mappings/tcga-pcpg.toml"),
    ),
    (
        "tcga-prad.toml",
        include_str!("../../../catalog/mappings/tcga-prad.toml"),
    ),
    (
        "tcga-read.toml",
        include_str!("../../../catalog/mappings/tcga-read.toml"),
    ),
    (
        "tcga-sarc.toml",
        include_str!("../../../catalog/mappings/tcga-sarc.toml"),
    ),
    (
        "tcga-skcm.toml",
        include_str!("../../../catalog/mappings/tcga-skcm.toml"),
    ),
    (
        "tcga-stad.toml",
        include_str!("../../../catalog/mappings/tcga-stad.toml"),
    ),
    (
        "tcga-thca.toml",
        include_str!("../../../catalog/mappings/tcga-thca.toml"),
    ),
    (
        "tcga-thym.toml",
        include_str!("../../../catalog/mappings/tcga-thym.toml"),
    ),
    (
        "tcga-ucec.toml",
        include_str!("../../../catalog/mappings/tcga-ucec.toml"),
    ),
    (
        "tcga-uvm.toml",
        include_str!("../../../catalog/mappings/tcga-uvm.toml"),
    ),
    (
        "tiger.toml",
        include_str!("../../../catalog/mappings/tiger.toml"),
    ),
];

/// A marker in the shared list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    /// Fixed for good; mappings point to it.
    pub id: String,
    /// The name people see.
    pub label: String,
    /// Its full name.
    pub name: String,
    /// HGNC gene symbols, for a gene's product.
    #[serde(default)]
    pub genes: Vec<String>,
    /// Other spellings of the same marker.
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkerList {
    schema: u32,
    markers: Vec<Marker>,
}

/// Where a fact comes from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Evidence {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

/// A dataset's mapping file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub schema: u32,
    /// The catalog entry and version it was made for: `orion-crc@2023.1`.
    pub dataset: String,
    /// Why the panel has the markers it has.
    #[serde(default)]
    pub panel: String,
    #[serde(default)]
    pub panel_evidence: Vec<String>,
    /// Sources, by the short names the rows cite.
    #[serde(default)]
    pub evidence: BTreeMap<String, Evidence>,
    /// The dataset's panels, where its slides do not all have the same
    /// channels.
    #[serde(default)]
    pub panels: Vec<Panel>,
    #[serde(default)]
    pub channels: Vec<ChannelRow>,
    #[serde(default)]
    pub groups: Vec<GroupRow>,
    /// The published labels of its annotation layers (see
    /// [`crate::labels`]).
    #[serde(default)]
    pub labels: Vec<crate::labels::LabelRow>,
}

/// One set of channels, and the slides that have it.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    /// Rows point to it by this name.
    pub name: String,
    /// The published names, as the files order them.
    pub channels: Vec<String>,
    /// The slides that have it, by their names in the catalog.
    #[serde(default)]
    pub slides: Vec<String>,
    /// What the panel is for.
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

/// One published channel.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelRow {
    /// The name exactly as published.
    pub source: String,
    /// The panels it describes; every panel with this name when left out.
    /// A row that names a panel wins there.
    #[serde(default)]
    pub panels: Vec<String>,
    /// The marker's id in the shared list; empty for a blank channel.
    #[serde(default)]
    pub marker: String,
    /// The name to show; the marker's label when left out.
    #[serde(default)]
    pub label: String,
    /// `nuclear`, `autofluorescence`, `blank`, or empty for a marker.
    #[serde(default)]
    pub role: String,
    /// The number in the published name.
    #[serde(default)]
    pub number: Option<u32>,
    #[serde(default)]
    pub dye: String,
    #[serde(default)]
    pub excitation_nm: Option<f64>,
    #[serde(default)]
    pub emission_nm: Option<f64>,
    /// The exact target, where it is narrower than the marker (`CD3e`).
    #[serde(default)]
    pub target: String,
    /// The antibody's clone and its registry id.
    #[serde(default)]
    pub clone: String,
    #[serde(default)]
    pub antibody: String,
    /// Why the authors have it on the panel, in their words.
    #[serde(default)]
    pub purpose: String,
    /// The cells or structures it shows.
    #[serde(default)]
    pub shows: String,
    /// Something to know before trusting it: sources that disagree, or a
    /// part of the name nobody explains.
    #[serde(default)]
    pub note: String,
    /// What a person still has to decide. A row with a question is a
    /// draft: the channel keeps its published name until it is settled.
    #[serde(default)]
    pub question: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

/// One channel group, shown as a view.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupRow {
    pub name: String,
    /// The published group it replaces; empty for a new one.
    #[serde(default)]
    pub source: String,
    /// Marker ids, each with a colour (`rrggbb`).
    pub markers: Vec<String>,
    pub colors: Vec<String>,
    /// Where the name comes from.
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

/// What is known about one channel beyond its name.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(default)]
pub struct ChannelCard {
    /// The channel's name in the file.
    pub published: String,
    /// The clean name.
    pub label: String,
    /// The marker's id in the shared list.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub marker: String,
    /// The marker's full name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub genes: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub dye: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excitation_nm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emission_nm: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub clone: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub antibody: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub purpose: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub shows: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
}

impl ChannelCard {
    /// The card as short lines of text, for a hover card: what the channel
    /// shows, then how it was stained, its published name and the sources.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.shows.is_empty() {
            out.push(format!("Shows: {}", self.shows));
        }
        if !self.name.is_empty() {
            out.push(if self.genes.is_empty() {
                self.name.clone()
            } else {
                format!("{} ({})", self.name, self.genes.join(", "))
            });
        }
        if !self.target.is_empty() {
            out.push(format!("Exact target: {}", self.target));
        }
        if !self.purpose.is_empty() {
            out.push(format!("Purpose on the panel: {}", self.purpose));
        }
        let mut stain = Vec::new();
        if !self.dye.is_empty() {
            stain.push(format!("Dye {}", self.dye));
        }
        if let Some(nm) = self.excitation_nm {
            stain.push(format!("excitation {nm:.0} nm"));
        }
        if let Some(nm) = self.emission_nm {
            stain.push(format!("emission {nm:.0} nm"));
        }
        if !stain.is_empty() {
            let line = stain.join(", ");
            out.push(line[..1].to_uppercase() + &line[1..]);
        }
        if !self.clone.is_empty() {
            out.push(match self.antibody.as_str() {
                "" => format!("Antibody clone {}", self.clone),
                a => format!("Antibody clone {} ({a})", self.clone),
            });
        }
        if !self.note.is_empty() {
            out.push(format!("Note: {}", self.note));
        }
        out.push(format!("Published as {}", self.published));
        for e in &self.evidence {
            out.push(format!("Source: {}", e.text));
        }
        out
    }
}

/// A mapping as a slide keeps it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Applied {
    pub dataset: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub panel: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panel_evidence: Vec<Evidence>,
    pub channels: Vec<ChannelCard>,
}

impl Applied {
    /// The mapping kept with a slide, if any.
    pub fn of(slide: &Slide) -> Option<Self> {
        let kv = slide
            .metadata
            .iter()
            .find(|kv| kv.source == SOURCE_MAPPING && kv.key == KEY_MAPPING)?;
        serde_json::from_str(&kv.value).ok()
    }

    /// The card of the channel published as `name`.
    pub fn card(&self, name: &str) -> Option<&ChannelCard> {
        self.channels.iter().find(|c| c.published == name)
    }
}

/// The shared marker list.
pub fn markers() -> &'static [Marker] {
    static LIST: OnceLock<Vec<Marker>> = OnceLock::new();
    LIST.get_or_init(|| {
        let l: MarkerList =
            toml::from_str(MARKERS).unwrap_or_else(|e| panic!("catalog/lists/markers.toml: {e}"));
        assert_eq!(l.schema, SCHEMA, "catalog/lists/markers.toml: schema");
        l.markers
    })
}

pub(crate) fn marker(id: &str) -> Option<&'static Marker> {
    markers().iter().find(|m| m.id == id)
}

fn spelling(name: &str) -> Option<&'static str> {
    static KEYS: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    KEYS.get_or_init(|| {
        let mut out = HashMap::new();
        for m in markers() {
            for s in [&m.id, &m.label].into_iter().chain(&m.aliases) {
                out.insert(key(s), m.id.as_str());
            }
        }
        out
    })
    .get(&key(name))
    .copied()
}

/// A dye at the end of a channel name: `Argo535`, `AF647`, `Opal570`, `Cy5`.
fn is_dye(part: &str) -> bool {
    let p = key(part);
    [
        "argofluor",
        "argo",
        "alexafluor",
        "alexa",
        "af",
        "opal",
        "cy",
    ]
    .iter()
    .any(|d| {
        p.strip_prefix(d)
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
    }) || matches!(p.as_str(), "fitc" | "tritc" | "pe" | "apc")
}

/// The id of the marker a channel name spells, by the shared list:
/// `06_CD68_Argo535`, `CD68` and `Cycle 2: CD68` are all `cd68`. A leading
/// number or cycle and a dye at the end are set aside; anything else left
/// over (`CD8A_2`, a second CD8 on the panel) means no match, so two
/// channels are never taken for one.
pub fn marker_id(name: &str) -> Option<&'static str> {
    if let Some(id) = spelling(name) {
        return Some(id);
    }
    let m = parse_name(name).marker;
    if let Some(id) = spelling(&m) {
        return Some(id);
    }
    let mut parts: Vec<&str> = m.split(['_', ' ']).filter(|p| !p.is_empty()).collect();
    if parts.len() > 1 && parts[0].chars().all(|c| c.is_ascii_digit()) {
        parts.remove(0);
    }
    if parts.len() > 1 && is_dye(parts[parts.len() - 1]) {
        parts.pop();
    }
    spelling(&parts.join(" "))
}

/// Which of `channels` the name `was` means: the channel called that, the
/// one published as that, or the only one of the same marker.
pub fn channel_for(was: &str, channels: &[ChannelInfo]) -> Option<usize> {
    if let Some(i) = channels.iter().position(|c| c.name == was) {
        return Some(i);
    }
    if let Some(i) = channels
        .iter()
        .position(|c| c.card.as_ref().is_some_and(|k| k.published == was))
    {
        return Some(i);
    }
    let id = marker_id(was)?;
    let mut same = channels
        .iter()
        .enumerate()
        .filter(|(_, c)| marker_id(&c.name) == Some(id))
        .map(|(i, _)| i);
    let i = same.next()?;
    same.next().is_none().then_some(i)
}

/// The mappings Patina ships, one per dataset.
pub fn builtin() -> &'static [Mapping] {
    static LIST: OnceLock<Vec<Mapping>> = OnceLock::new();
    LIST.get_or_init(|| {
        MAPPINGS
            .iter()
            .map(|(f, t)| Mapping::parse(t).unwrap_or_else(|e| panic!("catalog/mappings/{f}: {e}")))
            .collect()
    })
}

/// The shipped mapping of a catalog dataset's channels at one version. A
/// mapping of its annotation labels alone is not one.
pub fn for_dataset(id: &str, version: &str) -> Option<&'static Mapping> {
    builtin()
        .iter()
        .find(|m| !m.channels.is_empty() && m.dataset.split_once('@') == Some((id, version)))
}

/// The shipped mapping that knows every one of these published channel
/// names (and there are at least three, so a DAPI-only slide matches none).
pub fn for_channels<S: AsRef<str>>(published: &[S]) -> Option<&'static Mapping> {
    (published.len() >= 3)
        .then(|| builtin().iter().find(|m| m.knows(published)))
        .flatten()
}

pub(crate) fn hex(s: &str) -> Option<[u8; 3]> {
    let v = u32::from_str_radix(s, 16).ok()?;
    (s.len() == 6).then_some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

impl Mapping {
    /// Parse and check a finished mapping: a row that still waits for a
    /// person is a problem here.
    pub fn parse(text: &str) -> Result<Self, String> {
        let m = Self::read(text)?;
        let mut problems = m.check();
        problems.extend(
            m.channels
                .iter()
                .filter(|c| !c.question.is_empty())
                .map(|c| format!("{}: still open: {}", c.source, c.question)),
        );
        if problems.is_empty() {
            Ok(m)
        } else {
            Err(problems.join("; "))
        }
    }

    /// Read a mapping without checking it (see [`crate::mapping_draft`]).
    pub fn read(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|e| e.to_string())
    }

    /// What is wrong with it: unknown markers, the same name twice, a fact
    /// with no source.
    pub fn check(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.schema != SCHEMA {
            out.push(format!(
                "mapping schema {} (this Patina reads {SCHEMA})",
                self.schema
            ));
        }
        if !self
            .dataset
            .split_once('@')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
        {
            out.push(format!(
                "dataset is <catalog id>@<version>, not {:?}",
                self.dataset
            ));
        }
        for (k, e) in &self.evidence {
            if e.text.is_empty() || !(e.url.is_empty() || e.url.starts_with("https://")) {
                out.push(format!(
                    "evidence {k}: needs text, and an https link if any"
                ));
            }
        }
        let mut cites = |what: &str, keys: &[String], need: bool| {
            if need && keys.is_empty() {
                out.push(format!("{what}: no evidence"));
            }
            for k in keys.iter().filter(|k| !self.evidence.contains_key(*k)) {
                out.push(format!("{what}: unknown evidence {k:?}"));
            }
        };
        cites("panel", &self.panel_evidence, !self.panel.is_empty());
        for p in &self.panels {
            cites(&p.name, &p.evidence, !p.about.is_empty());
        }
        for c in &self.channels {
            let need = c.role != "blank" && c.question.is_empty();
            cites(&c.source, &c.evidence, need);
        }
        for g in &self.groups {
            cites(&g.name, &g.evidence, true);
        }
        self.check_channels(&mut out);
        let mut names = BTreeSet::new();
        for g in &self.groups {
            if g.name.is_empty() || !names.insert(g.name.to_lowercase()) {
                out.push(format!("group {:?} is missing or twice", g.name));
            }
            if g.markers.is_empty() || g.markers.len() != g.colors.len() {
                out.push(format!("group {}: one colour per marker", g.name));
            }
            for m in &g.markers {
                if !self.channels.iter().any(|c| &c.marker == m) {
                    out.push(format!("group {}: no channel is {m:?}", g.name));
                }
            }
            if !self.panels.is_empty()
                && !self
                    .panels
                    .iter()
                    .any(|p| self.for_panel(Some(p)).groups.contains(g))
            {
                out.push(format!("group {}: no panel has all its markers", g.name));
            }
            for c in g.colors.iter().filter(|c| hex(c).is_none()) {
                out.push(format!("group {}: colours are rrggbb, not {c:?}", g.name));
            }
        }
        out.extend(crate::labels::check(self));
        out
    }

    fn check_channels(&self, out: &mut Vec<String>) {
        let mut rows = BTreeSet::new();
        for c in &self.channels {
            let everywhere = [String::new()];
            let on: &[String] = if c.panels.is_empty() {
                &everywhere
            } else {
                &c.panels
            };
            if c.source.is_empty() || !on.iter().all(|p| rows.insert((&c.source, p.clone()))) {
                out.push(format!("channel {:?} is missing or twice", c.source));
            }
            for p in &c.panels {
                match self.panels.iter().find(|q| &q.name == p) {
                    None => out.push(format!("{}: unknown panel {p:?}", c.source)),
                    Some(q) if !q.channels.contains(&c.source) => {
                        out.push(format!("{}: panel {p} has no such channel", c.source));
                    }
                    Some(_) => {}
                }
            }
            if !["", "nuclear", "autofluorescence", "blank"].contains(&c.role.as_str()) {
                out.push(format!("{}: unknown role {:?}", c.source, c.role));
            }
            if c.marker.is_empty() {
                if c.label.is_empty() && c.question.is_empty() {
                    out.push(format!("{}: needs a marker or a label", c.source));
                }
            } else if marker(&c.marker).is_none() {
                out.push(format!("{}: unknown marker {:?}", c.source, c.marker));
            }
        }
        // Two channels of one slide never get one name.
        let mut twice = |rows: &mut dyn Iterator<Item = &ChannelRow>| {
            let mut labels = BTreeSet::new();
            for c in rows {
                let label = self.label(c);
                if !label.is_empty() && !labels.insert(key(&label)) {
                    out.push(format!("two channels would be called {label:?}"));
                }
            }
        };
        if self.panels.is_empty() {
            twice(&mut self.channels.iter());
        }
        for p in &self.panels {
            twice(&mut p.channels.iter().filter_map(|n| self.row(n, Some(p))));
        }
        let mut names = BTreeSet::new();
        let mut slides = BTreeSet::new();
        for p in &self.panels {
            if p.name.is_empty() || !names.insert(&p.name) {
                out.push(format!("panel {:?} is missing or twice", p.name));
            }
            for n in p.channels.iter().filter(|n| self.row(n, Some(p)).is_none()) {
                out.push(format!("panel {}: no row for channel {n:?}", p.name));
            }
            for s in p.slides.iter().filter(|s| !slides.insert(*s)) {
                out.push(format!("slide {s} is in two panels"));
            }
        }
        for c in &self.channels {
            if !self.panels.is_empty()
                && !self.panels.iter().any(|p| p.channels.contains(&c.source))
            {
                out.push(format!("{}: no panel has this channel", c.source));
            }
        }
    }

    /// The row for a published name on a panel.
    pub(crate) fn row(&self, name: &str, panel: Option<&Panel>) -> Option<&ChannelRow> {
        let mut rows = self.channels.iter().filter(|c| c.source == name);
        let own = panel.and_then(|p| rows.clone().find(|c| c.panels.contains(&p.name)));
        own.or_else(|| rows.find(|c| c.panels.is_empty()))
    }

    /// The panel with exactly these published names, in any order.
    pub fn panel_of<S: AsRef<str>>(&self, published: &[S]) -> Option<&Panel> {
        let mut names: Vec<&str> = published.iter().map(AsRef::as_ref).collect();
        names.sort_unstable();
        self.panels.iter().find(|p| {
            let mut have: Vec<&str> = p.channels.iter().map(String::as_str).collect();
            have.sort_unstable();
            have == names
        })
    }

    /// The panel of a catalog slide.
    pub fn panel_for_slide(&self, name: &str) -> Option<&Panel> {
        self.panels
            .iter()
            .find(|p| p.slides.iter().any(|s| s == name))
    }

    /// Whether it describes a slide with these published names: one of its
    /// panels, or every name for a mapping without panels.
    pub fn knows<S: AsRef<str>>(&self, published: &[S]) -> bool {
        if self.panels.is_empty() {
            self.uncovered(published).is_empty()
        } else {
            self.panel_of(published).is_some()
        }
    }

    /// The mapping for one panel's slides alone. Rows that wait for a
    /// person are left out, so those channels keep their published names,
    /// and so are groups with a marker the panel does not have.
    pub fn for_panel(&self, panel: Option<&Panel>) -> Mapping {
        let mut m = self.clone();
        m.panels.clear();
        m.channels = match panel {
            None => self.channels.clone(),
            Some(p) => p
                .channels
                .iter()
                .filter_map(|n| self.row(n, panel).cloned())
                .collect(),
        };
        m.channels.retain(|c| c.question.is_empty());
        m.groups.retain(|g| {
            g.markers
                .iter()
                .all(|k| m.channels.iter().any(|c| &c.marker == k))
        });
        if let Some(p) = panel
            && !p.about.is_empty()
        {
            m.panel.clone_from(&p.about);
            m.panel_evidence.clone_from(&p.evidence);
        }
        m
    }

    /// The mapping for one project slide: by its stored channel names, or
    /// by its name in the catalog when it has not been read. None when
    /// neither says which panel it has.
    pub fn for_slide(&self, slide: &Slide) -> Option<Mapping> {
        if !slide.channel_names.is_empty() && self.knows(&slide.channel_names) {
            return Some(self.for_names(&slide.channel_names));
        }
        if self.panels.is_empty() {
            return Some(self.for_panel(None));
        }
        let p = self.panel_for_slide(&slide.name)?;
        Some(self.for_panel(Some(p)))
    }

    /// The mapping for a slide with these published names.
    pub fn for_names<S: AsRef<str>>(&self, published: &[S]) -> Mapping {
        self.for_panel(self.panel_of(published))
    }

    pub(crate) fn label(&self, c: &ChannelRow) -> String {
        if c.label.is_empty() {
            marker(&c.marker)
                .map(|m| m.label.clone())
                .unwrap_or_default()
        } else {
            c.label.clone()
        }
    }

    pub(crate) fn cite(&self, keys: &[String]) -> Vec<Evidence> {
        keys.iter()
            .filter_map(|k| self.evidence.get(k).cloned())
            .collect()
    }

    /// The published names it has no row for.
    pub fn uncovered<S: AsRef<str>>(&self, published: &[S]) -> Vec<String> {
        published
            .iter()
            .map(AsRef::as_ref)
            .filter(|n| !self.channels.iter().any(|c| c.source == *n))
            .map(str::to_owned)
            .collect()
    }

    /// The mapping as a slide keeps it.
    pub fn applied(&self) -> Applied {
        Applied {
            dataset: self.dataset.clone(),
            panel: self.panel.clone(),
            panel_evidence: self.cite(&self.panel_evidence),
            channels: self
                .channels
                .iter()
                .map(|c| {
                    let m = marker(&c.marker);
                    ChannelCard {
                        published: c.source.clone(),
                        label: self.label(c),
                        marker: c.marker.clone(),
                        name: m.map(|m| m.name.clone()).unwrap_or_default(),
                        genes: m.map(|m| m.genes.clone()).unwrap_or_default(),
                        role: c.role.clone(),
                        number: c.number,
                        dye: c.dye.clone(),
                        excitation_nm: c.excitation_nm,
                        emission_nm: c.emission_nm,
                        target: c.target.clone(),
                        clone: c.clone.clone(),
                        antibody: c.antibody.clone(),
                        purpose: c.purpose.clone(),
                        shows: c.shows.clone(),
                        note: c.note.clone(),
                        evidence: self.cite(&c.evidence),
                    }
                })
                .collect(),
        }
    }

    fn view_source(&self) -> String {
        format!("mapping:{}", self.dataset)
    }

    /// Its groups as channel views.
    pub fn views(&self) -> Vec<ChannelView> {
        self.groups
            .iter()
            .map(|g| ChannelView {
                name: g.name.clone(),
                published: g.source.clone(),
                about: g.about.clone(),
                source: self.view_source(),
                channels: g
                    .markers
                    .iter()
                    .zip(&g.colors)
                    .filter_map(|(m, c)| {
                        let row = self.channels.iter().find(|r| &r.marker == m)?;
                        Some(ViewChannel {
                            marker: self.label(row),
                            color: hex(c)?,
                        })
                    })
                    .collect(),
            })
            .collect()
    }

    /// `views` with this mapping's groups in place of the published ones
    /// and of its own earlier ones. A view a person saved stays, unless a
    /// group has its name.
    pub fn views_over(&self, views: &[ChannelView]) -> Vec<ChannelView> {
        let mut out = self.views();
        let kept: Vec<ChannelView> = views
            .iter()
            .filter(|v| {
                let ours = v.source.starts_with("mapping:");
                let replaced = !v.source.is_empty()
                    && self
                        .groups
                        .iter()
                        .any(|g| !g.source.is_empty() && g.source == v.name);
                let taken = out.iter().any(|o| o.name.eq_ignore_ascii_case(&v.name));
                !(ours || replaced || taken)
            })
            .cloned()
            .collect();
        out.extend(kept);
        out
    }

    /// Put the mapping on project slides: the cards with each slide, and
    /// the groups as its views. Files and stored channel names stay.
    pub async fn put_on(
        &self,
        store: &dyn ProjectStore,
        p: &ProjectId,
        slides: &[SlideId],
    ) -> crate::Result<()> {
        let json = serde_json::to_string(&self.applied())
            .map_err(|e| crate::PatinaError::Backend(e.to_string()))?;
        store
            .set_metadata(p, slides, SOURCE_MAPPING, &[(KEY_MAPPING.to_owned(), json)])
            .await?;
        for sid in slides {
            let mut d = store.load_display(p, sid).await?.unwrap_or_default();
            d.views = self.views_over(&d.views);
            store
                .save_display(p, std::slice::from_ref(sid), Some(&d))
                .await?;
        }
        Ok(())
    }

    /// Take a mapping off project slides: published names again, and the
    /// published groups under their own names. Groups that were new go.
    pub async fn take_off(
        &self,
        store: &dyn ProjectStore,
        p: &ProjectId,
        slides: &[SlideId],
    ) -> crate::Result<()> {
        store
            .remove_metadata(p, slides, Some(SOURCE_MAPPING), &[KEY_MAPPING.to_owned()])
            .await?;
        for sid in slides {
            let Some(mut d) = store.load_display(p, sid).await? else {
                continue;
            };
            d.views = published_views(&d.views);
            store
                .save_display(p, std::slice::from_ref(sid), Some(&d))
                .await?;
        }
        Ok(())
    }
}

/// Views with a mapping's groups back under their published names, and the
/// groups that had none left out.
pub fn published_views(views: &[ChannelView]) -> Vec<ChannelView> {
    views
        .iter()
        .filter(|v| !(v.source.starts_with("mapping:") && v.published.is_empty()))
        .map(|v| {
            if !v.source.starts_with("mapping:") {
                return v.clone();
            }
            ChannelView {
                name: v.published.clone(),
                channels: v.channels.clone(),
                source: "published".into(),
                ..Default::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::KeyValue;
    use crate::{Channels, PixelType, SlideInfo, TileSource};

    /// ORION's channel names as the OME-TIFF has them.
    const ORION: [&str; 19] = [
        "01_Hoechst",
        "AF1",
        "04_CD31_Argo515",
        "05_CD45_Argo555L",
        "06_CD68_Argo535",
        "07_Blank_Argo550",
        "08_CD4_Argo572",
        "09_FOXP3_Argo584",
        "10_CD8a_Argo602",
        "11_CD45RO_Argo624",
        "12_CD20_Argo660L",
        "13_PD-L1_Argo662",
        "14_CD3e_Argo686",
        "15_CD163_Argo706",
        "16_E-Cadherin_Argo730",
        "17_PD-1_Argo760",
        "18_Ki-67_Argo795",
        "19_Pan-CK_Argo845",
        "20_SMA_Argo875",
    ];

    /// The marker columns of ORION's cell table.
    const TABLE: [&str; 19] = [
        "Hoechst",
        "AF1",
        "CD31",
        "CD45",
        "CD68",
        "Argo550",
        "CD4",
        "FOXP3",
        "CD8a",
        "CD45RO",
        "CD20",
        "PD-L1",
        "CD3e",
        "CD163",
        "E-cadherin",
        "PD-1",
        "Ki67",
        "Pan-CK",
        "SMA",
    ];

    fn info() -> SlideInfo {
        let mut i = crate::SyntheticSource::multiplex(1000, 1000, 256, 19)
            .info()
            .clone();
        i.channels = Channels::Multi {
            pixel_type: PixelType::U16,
            channels: ORION
                .iter()
                .map(|n| ChannelInfo {
                    name: (*n).into(),
                    ..Default::default()
                })
                .collect(),
        };
        i
    }

    fn channels(i: &SlideInfo) -> &[ChannelInfo] {
        match &i.channels {
            Channels::Multi { channels, .. } => channels,
            Channels::Rgb => &[],
        }
    }

    fn mapped() -> Slide {
        Slide {
            channel_names: ORION.map(String::from).to_vec(),
            metadata: vec![KeyValue {
                key: KEY_MAPPING.into(),
                value: serde_json::to_string(&for_channels(&ORION).unwrap().applied()).unwrap(),
                source: SOURCE_MAPPING.into(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn every_mapping_file_is_shipped_and_sound() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../catalog/mappings");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        let listed: Vec<&str> = MAPPINGS.iter().map(|m| m.0).collect();
        assert_eq!(files, listed, "list catalog/mappings/ files in MAPPINGS");
        for m in builtin() {
            assert_eq!(m.check(), Vec::<String>::new(), "{}", m.dataset);
        }
        // The check a drafter runs (docs/reference/mappings.md) passes too.
        for (f, text) in MAPPINGS {
            let r = crate::mapping_draft::review(text, None);
            assert_eq!(r.problems, Vec::<String>::new(), "{f}");
        }
        // No spelling belongs to two markers.
        let mut seen = BTreeMap::new();
        for m in markers() {
            for s in [&m.id, &m.label].into_iter().chain(&m.aliases) {
                let was = seen.insert(key(s), &m.id);
                assert!(
                    was.is_none_or(|w| w == &m.id),
                    "{s} is {was:?} and {}",
                    m.id
                );
            }
        }
    }

    #[test]
    fn a_mapping_with_mistakes_says_which() {
        let bad = r#"
schema = 1
dataset = "x"
[[channels]]
source = "a"
marker = "cd99999"
[[channels]]
source = "b"
marker = "cd3"
evidence = ["nowhere"]
[[groups]]
name = "G"
markers = ["cd4"]
colors = ["red"]
"#;
        let e = Mapping::parse(bad).unwrap_err();
        for part in [
            "<catalog id>@<version>",
            "unknown marker \"cd99999\"",
            "a: no evidence",
            "unknown evidence \"nowhere\"",
            "no channel is \"cd4\"",
            "rrggbb",
        ] {
            assert!(e.contains(part), "{part}: {e}");
        }
        assert!(Mapping::parse("schema = 1\ndataset = \"a@1\"\nextra = 1").is_err());
    }

    #[test]
    fn spellings_of_one_marker_meet_and_others_stay_apart() {
        for (name, id) in [
            ("06_CD68_Argo535", "cd68"),
            ("Cycle 2: CD3", "cd3"),
            ("CD3e", "cd3"),
            ("18_Ki-67_Argo795", "ki67"),
            ("KI67", "ki67"),
            ("α-SMA", "sma"),
            ("alpha-SMA", "sma"),
            ("CD8 Opal570", "cd8"),
        ] {
            assert_eq!(marker_id(name), Some(id), "{name}");
        }
        for name in [
            "CD8A_2",
            "CD45RA",
            "CD31 CD3",
            "07_Blank_Argo550",
            "",
            "CD4_mask",
        ] {
            assert_eq!(marker_id(name), None, "{name}");
        }
        assert_ne!(marker_id("CD45RO"), marker_id("CD45"));
    }

    #[test]
    fn orion_slides_show_clean_names_and_keep_the_published() {
        assert!(for_channels(&["DAPI"]).is_none());
        assert!(for_dataset("orion-crc", "2023.1").is_some());
        assert!(for_dataset("orion-crc", "2099").is_none());
        let raw = info();
        assert_eq!(
            Slide::default().apply_to(&raw),
            raw,
            "no mapping, no change"
        );
        let shown = mapped().apply_to(&raw);
        let c = channels(&shown);
        let names: Vec<&str> = c.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names[4], "CD68");
        assert_eq!(names[12], "CD3");
        assert_eq!(names[18], "α-SMA");
        assert_eq!(names, mapped().shown_channel_names());
        let k = c[4].card.as_ref().unwrap();
        assert_eq!(k.published, "06_CD68_Argo535");
        assert_eq!(k.dye, "ArgoFluor 535");
        let lines = k.lines().join("\n");
        assert!(lines.contains("Shows: Macrophages"), "{lines}");
        assert!(lines.contains("RRID:AB_2922786"), "{lines}");
        assert!(lines.contains("Published as 06_CD68_Argo535"), "{lines}");
        assert!(lines.contains("Supplementary Table 2"), "{lines}");
        // A name someone typed wins, and the card stays.
        let mut s = mapped();
        s.channel_names[4] = "My CD68".into();
        let c = s.apply_to(&raw);
        assert_eq!(channels(&c)[4].name, "My CD68");
        assert!(channels(&c)[4].card.is_some());
        assert_eq!(channels(&c)[5].name, "Blank (Argo 550)");
    }

    #[test]
    fn a_dataset_with_several_panels_maps_each_slide_by_its_own() {
        let m = for_dataset("htan-ohsu", "idc-v26").unwrap();
        let on = |name: &str| {
            let p = m.panels.iter().find(|p| p.name == name).unwrap();
            assert_eq!(for_channels(&p.channels), Some(m), "{name}");
            m.for_names(&p.channels)
        };
        let myeloid = on("Myeloid").applied();
        assert_eq!(myeloid.channels.len(), 12);
        assert_eq!(myeloid.card("CD320NKP46").unwrap().label, "CD3/CD20/NKp46");
        assert_eq!(myeloid.card("CD45").unwrap().clone, "H130");
        // The same name on the other method: no antibody recorded.
        let cycif = on("CycIF, 55 channels");
        assert_eq!(cycif.applied().card("CD45").unwrap().clone, "");
        assert_eq!(cycif.applied().card("DAPI11").unwrap().label, "DAPI 11");
        let groups: Vec<String> = cycif.views().into_iter().map(|v| v.name).collect();
        assert_eq!(groups, ["Tumor and stroma", "Proliferation"]);
        // By name in the catalog, before anyone has read the slide.
        let slide = |name: &str| Slide {
            name: name.into(),
            ..Default::default()
        };
        assert_eq!(m.for_slide(&slide("HTA9_1_19356")), Some(on("Myeloid")));
        assert_eq!(
            m.for_slide(&slide("HTA9_1_19349")),
            None,
            "unnamed channels"
        );
        // Part of a panel is some other image.
        assert!(for_channels(&["NUCLEI", "CD68", "CD45"]).is_none());
    }

    #[test]
    fn channels_find_the_cell_table_s_measurements() {
        let cols: Vec<String> = TABLE.iter().map(|t| format!("Cell: {t} mean")).collect();
        let shown = mapped().apply_to(&info());
        for (c, t) in channels(&shown).iter().zip(TABLE) {
            let got = crate::markers::measurements_of(&cols, &c.name);
            if c.name.starts_with("Blank") {
                assert!(got.is_empty(), "the empty channel is no marker");
            } else {
                assert_eq!(got, [&format!("Cell: {t} mean")], "{}", c.name);
            }
        }
        // Two spellings of one marker: nothing says which is meant.
        let two: Vec<String> = ["Cell: CD3e mean", "Cell: CD3d mean"]
            .map(String::from)
            .into();
        assert!(crate::markers::measurements_of(&two, "CD3").is_empty());
        assert_eq!(crate::markers::measurements_of(&two, "CD3d").len(), 1);
    }

    #[test]
    fn groups_replace_the_published_views_and_go_back() {
        let m = for_channels(&ORION).unwrap();
        let view = |name: &str, source: &str| ChannelView {
            name: name.into(),
            source: source.into(),
            channels: vec![ViewChannel {
                marker: "CD3e".into(),
                color: [1, 2, 3],
            }],
            ..Default::default()
        };
        let had = [
            view("Immune 2", "https://story"),
            view("H&E", "https://story"),
            view("Mine", ""),
        ];
        let now = m.views_over(&had);
        let names: Vec<&str> = now.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Tissue overview",
                "Lymphocytes",
                "Macrophages",
                "T cells",
                "Checkpoint",
                "Tumor",
                "Autofluorescence",
                "H&E",
                "Mine"
            ]
        );
        assert_eq!(m.views_over(&now), now, "taking it twice changes nothing");
        let shown = mapped().apply_to(&info());
        let clean: Vec<&str> = channels(&shown).iter().map(|c| c.name.as_str()).collect();
        for v in m.views() {
            assert!(v.missing(&clean).is_empty(), "{}", v.name);
            assert!(v.missing(&ORION).is_empty(), "{} by published name", v.name);
        }
        let macrophages: Vec<usize> = now[2].resolve(&clean).iter().map(|p| p.0).collect();
        assert_eq!(macrophages, [0, 4, 11, 13, 16]);
        let back: Vec<String> = published_views(&now).into_iter().map(|v| v.name).collect();
        assert_eq!(
            back,
            [
                "Overview",
                "Immune 1",
                "Immune 2",
                "Immune 3",
                "Autofluorescence",
                "H&E",
                "Mine"
            ]
        );
        let again = m.views_over(&published_views(&now));
        assert_eq!(again, now);
    }

    #[test]
    fn gates_follow_renamed_channels_both_ways() {
        use crate::multiplex::{Gating, MarkerGate, Phenotype};
        let gate = |m: &str| MarkerGate {
            marker: m.into(),
            measurement: format!("Cell: {m} mean"),
            threshold: 1.0,
        };
        let mut g = Gating {
            markers: vec![gate("06_CD68_Argo535"), gate("Other")],
            phenotypes: vec![Phenotype {
                name: "Macrophage".into(),
                color: Some([0, 0, 0]),
                positive: vec!["06_CD68_Argo535".into()],
                negative: vec![],
                parent: None,
            }],
            ..Default::default()
        };
        let raw = info();
        assert!(!g.follow_names(channels(&raw)));
        assert!(g.follow_names(channels(&mapped().apply_to(&raw))));
        assert_eq!(g.markers[0].marker, "CD68");
        assert_eq!(g.markers[0].measurement, "Cell: 06_CD68_Argo535 mean");
        assert_eq!(g.markers[1].marker, "Other");
        assert_eq!(g.phenotypes[0].positive, ["CD68"]);
        assert!(g.follow_names(channels(&raw)));
        assert_eq!(g.markers[0].marker, "06_CD68_Argo535");
    }
}
