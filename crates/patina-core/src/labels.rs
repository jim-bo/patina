//! Clean names for published annotation labels.
//!
//! The same word means different things in different datasets, so a label
//! is never only renamed. A row of a dataset's mapping
//! ([`crate::mapping::Mapping::labels`]) points a published label
//! (`tumor-associated stroma`) to an entry of the shared list
//! (`catalog/lists/labels.toml`): the class to show, what one shape stands
//! for ([`Label::kind`]) and a standard term. The row says how closely the
//! published label fits that term, what it means and where that is written.
//!
//! The published label stays on every shape ([`stamp`]), so nothing is lost
//! when two labels look alike in the panel.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::mapping::{self, Evidence, Mapping, SCHEMA};

const LABELS: &str = include_str!("../../../catalog/lists/labels.toml");

/// `source` of a row that covers every shape of a layer without classes.
pub const EVERY: &str = "*";

/// What one shape of a label can stand for, with the words shown for it.
const KINDS: &[(&str, &str)] = &[
    ("region", "Marks an area of tissue"),
    ("cell", "Marks single cells"),
    ("spot", "Marks single spots that are not one type of cell"),
    (
        "cut-out",
        "Cut out of another outline, not a type of tissue",
    ),
    (
        "frame",
        "Shows where labels were made, not a type of tissue",
    ),
    ("other", "Everything else, not one type of tissue"),
];

/// How a published label can relate to the standard term, in words.
const FITS: &[(&str, &str)] = &[
    ("exact", "same meaning"),
    ("narrower", "the label is narrower"),
    ("broader", "the label is broader"),
    ("close", "close, but not the same"),
];

/// A label in the shared list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Label {
    /// Fixed for good; mappings point to it.
    pub id: String,
    /// The class people see.
    pub label: String,
    /// What one shape stands for: `region`, `cell`, `spot`, `cut-out`,
    /// `frame` or `other`. All but the first two are not types of tissue or
    /// cell and have no term.
    pub kind: String,
    /// Its colour (`rrggbb`).
    pub color: String,
    /// The standard term: whose it is, its name and its code.
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub term: String,
    #[serde(default)]
    pub code: String,
}

impl Label {
    /// Whether it names a type of tissue or cell.
    pub fn is_type(&self) -> bool {
        matches!(self.kind.as_str(), "region" | "cell")
    }

    /// Whether it is put on single cells or spots, hundreds to a slide.
    pub fn is_spot(&self) -> bool {
        matches!(self.kind.as_str(), "cell" | "spot")
    }

    /// The colour as RGB.
    pub fn rgb(&self) -> [u8; 3] {
        mapping::hex(&self.color).unwrap_or([255, 200, 0])
    }

    /// A page about the standard term.
    pub fn url(&self) -> Option<String> {
        let c = &self.code;
        match self.system.as_str() {
            "NCI Thesaurus" => Some(format!(
                "https://evsexplore.semantics.cancer.gov/evsexplore/concept/ncit/{c}"
            )),
            "Cell Ontology" => Some(format!(
                "https://purl.obolibrary.org/obo/{}",
                c.replace(':', "_")
            )),
            "SNOMED CT" => Some(format!("https://snomed.info/id/{c}")),
            _ => None,
        }
    }
}

/// One published label of a dataset's annotation layer.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelRow {
    /// The layer's id in the catalog entry.
    pub layer: String,
    /// The label exactly as published, or [`EVERY`].
    pub source: String,
    /// The id of its entry in the shared list.
    pub label: String,
    /// The class Patina gave it before it had a mapping, where that
    /// differed: shapes loaded then are still recognised.
    #[serde(default)]
    pub was: String,
    /// How it relates to the standard term: `exact`, `narrower`, `broader`
    /// or `close`. Empty for a label that is no type of tissue or cell.
    #[serde(default)]
    pub fit: String,
    /// What it means in this dataset.
    pub meaning: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

/// What is known about one published label.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LabelCard {
    /// The label as published; empty for a layer without classes.
    pub published: String,
    /// The class shown.
    pub label: String,
    pub kind: String,
    /// What one shape stands for, in words.
    pub marks: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub system: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub term: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fit: String,
    pub meaning: String,
    pub sources: Vec<Evidence>,
}

fn words(list: &[(&str, &str)], key: &str) -> String {
    list.iter()
        .find(|(k, _)| *k == key)
        .map(|(_, w)| (*w).to_owned())
        .unwrap_or_default()
}

impl LabelCard {
    fn new(m: &Mapping, r: &LabelRow) -> Option<Self> {
        let l = label(&r.label)?;
        Some(Self {
            published: if r.source == EVERY {
                String::new()
            } else {
                r.source.clone()
            },
            label: l.label.clone(),
            kind: l.kind.clone(),
            marks: words(KINDS, &l.kind),
            system: l.system.clone(),
            term: l.term.clone(),
            code: l.code.clone(),
            url: l.url(),
            fit: r.fit.clone(),
            meaning: r.meaning.clone(),
            sources: m.cite(&r.evidence),
        })
    }

    /// The standard term and how the label fits it, on one line; empty
    /// where there is none.
    pub fn standard(&self) -> String {
        if self.term.is_empty() {
            return String::new();
        }
        format!(
            "{} ({} {}), {}",
            self.term,
            self.system,
            self.code,
            words(FITS, &self.fit)
        )
    }

    /// The card as short lines of text, for a hover card.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![self.meaning.clone(), self.marks.clone()];
        if !self.published.is_empty() {
            out.push(format!("Published as {}", self.published));
        }
        if !self.term.is_empty() {
            out.push(format!("Standard term: {}", self.standard()));
        }
        for e in &self.sources {
            out.push(format!("Source: {}", e.text));
        }
        out
    }
}

/// The shared label list.
pub fn labels() -> &'static [Label] {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct List {
        schema: u32,
        labels: Vec<Label>,
    }
    static LIST: OnceLock<Vec<Label>> = OnceLock::new();
    LIST.get_or_init(|| {
        let l: List =
            toml::from_str(LABELS).unwrap_or_else(|e| panic!("catalog/lists/labels.toml: {e}"));
        assert_eq!(l.schema, SCHEMA, "catalog/lists/labels.toml: schema");
        l.labels
    })
}

fn label(id: &str) -> Option<&'static Label> {
    labels().iter().find(|l| l.id == id)
}

/// The label rows of a catalog layer (`tiger/regions`), with their mapping.
fn rows(tag: &str) -> impl Iterator<Item = (&'static Mapping, &'static LabelRow)> {
    let (id, layer) = tag.split_once('/').unwrap_or_default();
    let (id, layer) = (id.to_owned(), layer.to_owned());
    mapping::builtin()
        .iter()
        .filter(move |m| m.dataset.split('@').next() == Some(&id))
        .flat_map(|m| m.labels.iter().map(move |r| (m, r)))
        .filter(move |(_, r)| r.layer == layer)
}

/// The shared entry a layer's published label is shown as.
pub fn shown(tag: &str, published: &str) -> Option<&'static Label> {
    rows(tag)
        .find(|(_, r)| r.source == published)
        .and_then(|(_, r)| label(&r.label))
}

/// The card of a layer's published label ([`EVERY`] for a layer without
/// classes).
pub fn card(tag: &str, published: &str) -> Option<LabelCard> {
    rows(tag)
        .find(|(_, r)| r.source == published)
        .and_then(|(m, r)| LabelCard::new(m, r))
}

/// The card of a shape that carries only its class, loaded before shapes
/// kept their published label. None when the class covered several labels.
pub fn card_of_class(tag: &str, class: &str) -> Option<LabelCard> {
    let mut hits = rows(tag).filter(|(_, r)| {
        r.source != EVERY
            && if r.was.is_empty() {
                r.source == class || label(&r.label).is_some_and(|l| l.label == class)
            } else {
                r.was == class
            }
    });
    let (m, r) = hits.next()?;
    hits.next()
        .is_none()
        .then(|| LabelCard::new(m, r))
        .flatten()
}

/// What each shape keeps of its published label, as the GeoJSON property
/// `catalogLabel`: the label itself and, where the dataset has a mapping,
/// its kind, standard term and fit, so they travel with an export.
pub fn stamp(tag: &str, published: &str) -> Value {
    let mut v = json!({ "published": published });
    if let Some(c) = card(tag, published) {
        v["kind"] = json!(c.kind);
        if !c.term.is_empty() {
            v["system"] = json!(c.system);
            v["term"] = json!(c.term);
            v["code"] = json!(c.code);
            v["fit"] = json!(c.fit);
        }
    }
    v
}

/// What is wrong with a mapping's label rows.
pub(crate) fn check(m: &Mapping) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for r in &m.labels {
        let at = format!("{}/{}", r.layer, r.source);
        if r.layer.is_empty() || r.source.is_empty() || !seen.insert((&r.layer, &r.source)) {
            out.push(format!("label {at:?} is missing or twice"));
        }
        if r.meaning.is_empty() {
            out.push(format!("{at}: no meaning"));
        }
        if r.evidence.is_empty() {
            out.push(format!("{at}: no evidence"));
        }
        for k in r.evidence.iter().filter(|k| !m.evidence.contains_key(*k)) {
            out.push(format!("{at}: unknown evidence {k:?}"));
        }
        let Some(l) = label(&r.label) else {
            out.push(format!("{at}: unknown label {:?}", r.label));
            continue;
        };
        if l.is_type() && words(FITS, &r.fit).is_empty() {
            out.push(format!("{at}: unknown fit {:?}", r.fit));
        }
        if !l.is_type() && !r.fit.is_empty() {
            out.push(format!("{at}: a {} has no term to fit", l.kind));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shared_list_holds_together() {
        let (mut ids, mut names) = (
            std::collections::BTreeSet::new(),
            std::collections::BTreeSet::new(),
        );
        for l in labels() {
            assert!(ids.insert(&l.id), "{} twice", l.id);
            assert!(names.insert(l.label.to_lowercase()), "{} twice", l.label);
            assert!(!words(KINDS, &l.kind).is_empty(), "{}: kind", l.id);
            assert!(mapping::hex(&l.color).is_some(), "{}: colour", l.id);
            // A type has a term with a code of its system; the rest none.
            let code = match l.system.as_str() {
                "NCI Thesaurus" => l.code.strip_prefix('C'),
                "Cell Ontology" => l.code.strip_prefix("CL:"),
                "SNOMED CT" => Some(l.code.as_str()),
                _ => None,
            };
            let good = code.is_some_and(|c| c.parse::<u64>().is_ok()) && !l.term.is_empty();
            assert_eq!(good, l.is_type(), "{}: term", l.id);
            assert_eq!(l.url().is_some(), l.is_type(), "{}", l.id);
        }
    }

    #[test]
    fn a_label_keeps_its_published_name_and_how_it_fits() {
        let c = card("tiger/regions", "inflamed stroma").unwrap();
        assert_eq!(
            (c.label.as_str(), c.kind.as_str()),
            ("Inflamed stroma", "region")
        );
        assert_eq!(
            c.standard(),
            "Stroma (NCI Thesaurus C67387), the label is narrower"
        );
        assert!(
            c.lines()
                .contains(&"Published as inflamed stroma".to_owned())
        );
        // A cut-out is no type of tissue: no term.
        let c = card("camelyon16/tumour-contours", "Exclusion").unwrap();
        assert_eq!((c.kind.as_str(), c.standard().as_str()), ("cut-out", ""));
        let s = stamp("monkey/inflammatory-cells", "lymphocytes");
        assert_eq!(
            s,
            json!({"published": "lymphocytes", "kind": "cell", "system": "Cell Ontology",
                "term": "lymphocyte", "code": "CL:0000542", "fit": "narrower"})
        );
        // A label or layer nobody mapped keeps what it has.
        assert_eq!(stamp("tiger/regions", "new"), json!({"published": "new"}));
        assert!(shown("nope/x", "Tumor").is_none());
        let c = card("tcga-uvm/nuclei", EVERY).unwrap();
        assert_eq!((c.label.as_str(), c.published.as_str()), ("Nucleus", ""));
    }

    /// Shapes loaded before they kept their published label.
    #[test]
    fn an_older_shape_is_recognised_only_when_its_class_had_one_label() {
        let of = |t: &str, c: &str| card_of_class(t, c).map(|c| c.published);
        assert_eq!(
            of("camelyon16/tumour-contours", "Tumor").as_deref(),
            Some("Tumor")
        );
        assert_eq!(
            of("tiger/regions", "Immune cells").as_deref(),
            Some("lymphocytes and plasma cells")
        );
        assert_eq!(of("tiger/regions", "rest").as_deref(), Some("rest"));
        // Invasive tumour or tumour bulk: nobody can say which.
        assert_eq!(of("tiger/regions", "Tumor"), None);
    }

    #[test]
    fn check_finds_what_a_row_lacks() {
        let text = r#"
schema = 1
dataset = "x@1"
[evidence.a]
text = "A"
[[labels]]
layer = "l"
source = "Tumor"
label = "tumor"
meaning = "m"
evidence = ["b"]
[[labels]]
layer = "l"
source = "Tumor"
label = "nope"
meaning = ""
[[labels]]
layer = "l"
source = "Hole"
label = "exclusion"
fit = "exact"
meaning = "m"
evidence = ["a"]
"#;
        let e = Mapping::parse(text).unwrap_err();
        for want in [
            "unknown fit",
            "unknown evidence \"b\"",
            "is missing or twice",
            "unknown label \"nope\"",
            "no meaning",
            "no evidence",
            "has no term to fit",
        ] {
            assert!(e.contains(want), "{want}: {e}");
        }
    }
}
