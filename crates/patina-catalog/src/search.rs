//! Searching the catalog: free text plus facets.
//!
//! A [`Query`] is words and `facet:value` terms, as typed in the Data
//! catalog's search box, `patina catalog search` or the `catalog.search`
//! command: `breast has:region-annotations licence:open`. Every word must
//! appear somewhere in the entry; values of one facet are alternatives
//! (`organ:breast organ:lung` is either), and different facets must all
//! hold. Retired entries only show when asked for with `state:retired`.
//!
//! [`facet_counts`] gives, for each facet value, how many entries the query
//! would match if that value were picked, the way catalog sites show counts
//! beside their filters.

use std::collections::{BTreeMap, BTreeSet};

use patina_core::terms::{self, Kind};

use crate::Entry;

/// A facet of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Facet {
    /// How the slides load: `streams` or `download`.
    Loads,
    /// What the dataset holds (`contents`).
    Has,
    Organ,
    Stain,
    Modality,
    /// `open`, `non-commercial`, `not-stated` or `other`.
    Licence,
    /// `open`, or `needs-access` when each person needs their own.
    Access,
    /// Where the data lives, such as `aws`.
    Source,
    /// `loadable`, `verified` or `retired`.
    State,
}

impl Facet {
    pub const ALL: [Facet; 9] = [
        Facet::Loads,
        Facet::Has,
        Facet::Organ,
        Facet::Stain,
        Facet::Modality,
        Facet::Licence,
        Facet::Access,
        Facet::Source,
        Facet::State,
    ];

    /// The name used in queries (`has:` …).
    pub fn key(self) -> &'static str {
        match self {
            Facet::Loads => "loads",
            Facet::Has => "has",
            Facet::Organ => "organ",
            Facet::Stain => "stain",
            Facet::Modality => "modality",
            Facet::Licence => "licence",
            Facet::Access => "access",
            Facet::Source => "source",
            Facet::State => "state",
        }
    }

    /// The heading shown above the facet's values.
    pub fn title(self) -> &'static str {
        match self {
            Facet::Loads => "How it loads",
            Facet::Has => "Contains",
            Facet::Organ => "Organ",
            Facet::Stain => "Stain",
            Facet::Modality => "Image type",
            Facet::Licence => "Licence",
            Facet::Access => "Access",
            Facet::Source => "Source",
            Facet::State => "State",
        }
    }

    pub fn from_key(k: &str) -> Option<Facet> {
        let k = k.to_ascii_lowercase();
        let k = match k.as_str() {
            "license" => "licence",
            "contains" | "contents" => "has",
            "site" => "organ",
            other => other,
        };
        Facet::ALL.into_iter().find(|f| f.key() == k)
    }

    /// The entry's values for this facet, in lower case.
    pub fn values(self, e: &Entry) -> Vec<String> {
        let low = |v: &[String]| v.iter().map(|s| s.to_lowercase()).collect();
        match self {
            Facet::Loads => vec![loads(e).to_owned()],
            Facet::Has => low(&e.contents),
            Facet::Organ => shared(Kind::Organ, &e.organs),
            Facet::Stain => shared(Kind::Stain, &e.stains)
                .into_iter()
                // An entry lists methods; its slides say which antibody.
                .filter(|s| !s.contains(": "))
                .collect(),
            Facet::Modality => grouped(&e.modalities, modality_group),
            Facet::Licence => vec![licence_class(&e.licence).to_owned()],
            Facet::Access => vec![access(e).to_owned()],
            Facet::Source => vec![source(e).to_owned()],
            Facet::State => vec![e.state.clone()],
        }
    }
}

fn grouped(v: &[String], f: fn(&str) -> String) -> Vec<String> {
    let mut out: Vec<String> = v.iter().map(|s| f(s)).collect();
    out.sort();
    out.dedup();
    out
}

/// The shared terms of an entry's organs or stains, in lower case.
fn shared(kind: Kind, v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = v
        .iter()
        .flat_map(|s| terms::terms(kind, s))
        .map(|t| t.to_lowercase())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// An image type's family: every multiplex method is `multiplex`.
pub fn modality_group(m: &str) -> String {
    let m = m.to_lowercase();
    if m.starts_with("multiplex") {
        return "multiplex".into();
    }
    m
}

/// How the dataset's slides load: `streams` when any slide rule streams,
/// else `download` (scans are fetched when opened). A rule that names no
/// action goes by the file's type, as in `resolve`.
pub fn loads(e: &Entry) -> &'static str {
    // IDC slides always stream; its scans are fetched when opened.
    let streams = (e.source.adapter == "idc" && e.slides > 0)
        || e.files.iter().any(|r| {
            r.role == "slide"
                && match r.action.as_str() {
                    "" => crate::streams(&r.pattern),
                    a => a == "stream",
                }
        });
    if streams { "streams" } else { "download" }
}

/// A licence's class for filtering: `open` (CC0, CC BY, public domain and
/// permissive software licences), `non-commercial` (any NC licence),
/// `not-stated` (`NOASSERTION`) or `other`.
pub fn licence_class(spdx: &str) -> &'static str {
    let l = spdx.to_ascii_uppercase();
    if l.is_empty() || l == "NOASSERTION" {
        "not-stated"
    } else if l.contains("-NC") {
        "non-commercial"
    } else if l.starts_with("CC0")
        || l.starts_with("CC-BY")
        || l.starts_with("PDDL")
        || l.starts_with("ODC-BY")
        || ["MIT", "APACHE-2.0", "BSD-3-CLAUSE"].contains(&l.as_str())
    {
        "open"
    } else {
        "other"
    }
}

/// Who can read the slides: `open` for anyone, `needs-access` for people with
/// an account at the source who accepted the dataset's terms.
pub fn access(e: &Entry) -> &'static str {
    if e.needs_account() {
        "needs-access"
    } else {
        "open"
    }
}

/// Where the data lives, as a short word: `aws`, `google`, or the adapter.
pub fn source(e: &Entry) -> &str {
    match e.source.adapter.as_str() {
        "s3" | "idc" => "aws",
        "gcs" => "google",
        // Named after the form; the publishers are several.
        "xenium" | "visium-hd" => {
            let home = &e.homepage;
            [
                ("ncbi.nlm.nih.gov", "geo"),
                ("zenodo", "zenodo"),
                ("ebi.ac.uk", "biostudies"),
                ("figshare", "figshare"),
                ("10xgenomics", "10x"),
            ]
            .iter()
            .find(|(host, _)| home.contains(host))
            .map_or(e.source.adapter.as_str(), |(_, name)| name)
        }
        a => a,
    }
}

/// Words and facet terms.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// Lower-case words that must all appear.
    pub words: Vec<String>,
    /// Picked values per facet, lower case.
    pub facets: BTreeMap<Facet, BTreeSet<String>>,
}

impl Query {
    /// Parse `breast has:region-annotations "lymph node"`. A `key:value`
    /// whose key is no facet is kept as a word. Quotes keep spaces in a
    /// word or value (`organ:"lymph node"`).
    pub fn parse(text: &str) -> Query {
        let mut q = Query::default();
        for tok in split(text) {
            match tok
                .split_once(':')
                .and_then(|(k, v)| Some((Facet::from_key(k)?, v)))
            {
                Some((f, v)) if !v.is_empty() => q.pick(f, v),
                _ => {
                    let w = tok.to_lowercase();
                    if !w.is_empty() {
                        q.words.push(w);
                    }
                }
            }
        }
        q
    }

    /// Add a facet value.
    pub fn pick(&mut self, f: Facet, v: &str) {
        self.facets.entry(f).or_default().insert(v.to_lowercase());
    }

    /// Remove a facet value (and the facet when none are left).
    pub fn unpick(&mut self, f: Facet, v: &str) {
        if let Some(s) = self.facets.get_mut(&f) {
            s.remove(&v.to_lowercase());
            if s.is_empty() {
                self.facets.remove(&f);
            }
        }
    }

    pub fn picked(&self, f: Facet, v: &str) -> bool {
        self.facets
            .get(&f)
            .is_some_and(|s| s.contains(&v.to_lowercase()))
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.facets.is_empty()
    }

    /// The query written back as text (words, then `facet:value` terms).
    pub fn text(&self) -> String {
        let quote = |s: &str| {
            if s.contains(' ') {
                format!("\"{s}\"")
            } else {
                s.to_owned()
            }
        };
        let mut parts: Vec<String> = self.words.iter().map(|w| quote(w)).collect();
        for (f, vs) in &self.facets {
            for v in vs {
                parts.push(format!("{}:{}", f.key(), quote(v)));
            }
        }
        parts.join(" ")
    }

    /// Does the entry match, leaving out one facet (for counts)?
    fn matches_except(&self, e: &Entry, skip: Option<Facet>) -> bool {
        // Retired entries only with a state pick; when counting the state
        // facet itself they count, so "retired" can be picked.
        if e.state == "retired"
            && !self.facets.contains_key(&Facet::State)
            && skip != Some(Facet::State)
        {
            return false;
        }
        for (f, want) in &self.facets {
            if Some(*f) == skip {
                continue;
            }
            let have = f.values(e);
            if !want.iter().any(|w| have.iter().any(|h| h == w)) {
                return false;
            }
        }
        if self.words.is_empty() {
            return true;
        }
        let hay = haystack(e);
        self.words.iter().all(|w| hay.contains(w.as_str()))
    }

    pub fn matches(&self, e: &Entry) -> bool {
        self.matches_except(e, None)
    }
}

/// Split on spaces, keeping quoted runs together and dropping the quotes.
fn split(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Everything a word can match, in lower case.
fn haystack(e: &Entry) -> String {
    let mut parts = vec![
        e.id.clone(),
        e.title.clone(),
        e.description.clone(),
        e.citation.clone(),
        e.licence.clone(),
        e.homepage.clone(),
        e.source_url(),
        e.kb.clone(),
    ];
    parts.extend(e.organs.iter().cloned());
    parts.extend(e.stains.iter().cloned());
    parts.extend(e.modalities.iter().cloned());
    // "region-annotations" also matches "region annotations" and "annotations".
    parts.extend(e.contents.iter().map(|c| c.replace('-', " ")));
    parts.join("\n").to_lowercase()
}

/// How well an entry fits the words: title hits count most.
fn score(e: &Entry, q: &Query) -> u32 {
    let title = format!("{} {}", e.id, e.title).to_lowercase();
    let tags = [&e.organs, &e.stains, &e.modalities, &e.contents]
        .iter()
        .flat_map(|v| v.iter())
        .map(|s| s.to_lowercase().replace('-', " "))
        .collect::<Vec<_>>()
        .join(" ");
    q.words
        .iter()
        .map(|w| {
            if title.contains(w.as_str()) {
                4
            } else if tags.contains(w.as_str()) {
                2
            } else {
                1
            }
        })
        .sum::<u32>()
        + u32::from(e.state == "verified")
}

/// The entries that match, best first (then by title).
pub fn search<'a>(entries: &'a [Entry], q: &Query) -> Vec<&'a Entry> {
    let mut hits: Vec<(&Entry, u32)> = entries
        .iter()
        .filter(|e| q.matches(e))
        .map(|e| (e, score(e, q)))
        .collect();
    hits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.title.cmp(&b.0.title)));
    hits.into_iter().map(|(e, _)| e).collect()
}

/// One facet value and how many entries the query matches with it picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetCount {
    pub value: String,
    pub count: usize,
    pub picked: bool,
}

/// For each facet, its values across the catalog with counts: the entries
/// that match the query with that facet's own picks left out and this
/// value picked instead. Values with no matches are kept when picked, so a
/// pick can always be undone.
pub fn facet_counts(entries: &[Entry], q: &Query) -> Vec<(Facet, Vec<FacetCount>)> {
    Facet::ALL
        .into_iter()
        .map(|f| {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for e in entries {
                // Every value an entry has, even when it does not match, so
                // the list of values stays put as picks change.
                let vals = f.values(e);
                let ok = q.matches_except(e, Some(f));
                for v in vals {
                    let n = counts.entry(v).or_insert(0);
                    if ok {
                        *n += 1;
                    }
                }
            }
            if let Some(p) = q.facets.get(&f) {
                for v in p {
                    counts.entry(v.clone()).or_insert(0);
                }
            }
            let mut list: Vec<FacetCount> = counts
                .into_iter()
                .filter(|(v, n)| *n > 0 || q.picked(f, v))
                .map(|(value, count)| FacetCount {
                    picked: q.picked(f, &value),
                    value,
                    count,
                })
                .collect();
            list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
            (f, list)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few entries of the catalog, so these tests stay put as it grows.
    fn entries() -> Vec<Entry> {
        const SOME: [&str; 8] = [
            "camelyon16",
            "cmb-pca",
            "cptac-coad",
            "cptac-ov",
            "orion-crc",
            "tcga-chol",
            "tcga-dlbc",
            "tcga-uvm",
        ];
        crate::builtin()
            .into_iter()
            .filter(|e| SOME.contains(&e.id.as_str()))
            .collect()
    }

    #[test]
    fn a_dataset_whose_files_cannot_stream_says_download() {
        let all = crate::builtin();
        let of = |id: &str| loads(all.iter().find(|e| e.id == id).unwrap());
        // CZI files; its rule names no action.
        assert_eq!(of("surgen"), "download");
        assert_eq!(of("acrobat"), "download");
        assert_eq!(of("camelyon16"), "streams");
        assert_eq!(of("multi-scanner-scc"), "streams");
        assert_eq!(of("cptac-coad"), "streams");
    }

    #[test]
    fn the_whole_catalog_groups_stains_and_image_types() {
        let all = crate::builtin();
        let counts = facet_counts(&all, &Query::default());
        let values = |f: Facet| -> Vec<&str> {
            let (_, v) = counts.iter().find(|(g, _)| *g == f).unwrap();
            v.iter().map(|c| c.value.as_str()).collect()
        };
        for s in ["h&e", "ihc", "pas", "multiplex if"] {
            assert!(values(Facet::Stain).contains(&s), "{s}");
        }
        // Families, not one value per marker.
        assert!(values(Facet::Stain).len() < 15);
        assert_eq!(
            values(Facet::Modality),
            [
                "brightfield",
                "ct",
                "spatial transcriptomics",
                "mr",
                "pet",
                "multiplex",
                "electron microscopy"
            ]
        );
        // Every entry says how much it holds.
        for e in &all {
            assert!(e.slides + e.scans > 0 && e.size_bytes > 0, "{}", e.id);
            assert_eq!(e.contents.iter().any(|c| c == "scans"), e.scans > 0);
        }
    }

    #[test]
    fn parses_words_and_facets() {
        let q = Query::parse(r#"Breast has:region-annotations organ:"lymph node" foo:bar"#);
        assert_eq!(q.words, vec!["breast", "foo:bar"]);
        assert!(q.picked(Facet::Has, "region-annotations"));
        assert!(q.picked(Facet::Organ, "lymph node"));
        assert_eq!(Query::parse(&q.text()), q);
        assert!(Query::parse("license:open").picked(Facet::Licence, "open"));
    }

    #[test]
    fn licence_classes() {
        assert_eq!(licence_class("CC0-1.0"), "open");
        assert_eq!(licence_class("CC-BY-4.0"), "open");
        assert_eq!(licence_class("CC-BY-NC-SA-4.0"), "non-commercial");
        assert_eq!(licence_class("NOASSERTION"), "not-stated");
        assert_eq!(licence_class("Custom-terms"), "other");
    }

    #[test]
    fn words_and_facets_narrow_the_builtin_catalog() {
        let e = entries();
        let ids = |q: &str| -> Vec<String> {
            search(&e, &Query::parse(q))
                .iter()
                .map(|e| e.id.clone())
                .collect()
        };
        assert_eq!(ids("").len(), e.len());
        assert_eq!(ids("camelyon"), vec!["camelyon16"]);
        assert_eq!(
            ids("breast tumour annotations").first().map(String::as_str),
            Some("camelyon16")
        );
        assert_eq!(ids("has:region-annotations"), vec!["camelyon16"]);
        assert_eq!(
            ids("licence:open"),
            vec!["camelyon16", "cmb-pca", "cptac-coad", "cptac-ov"]
        );
        assert_eq!(ids("ovary"), vec!["cptac-ov"]);
        // Values of one facet are alternatives.
        let mut two = ids("organ:eye organ:\"bile duct\"");
        two.sort();
        assert_eq!(two, vec!["tcga-chol", "tcga-uvm"]);
        // Different facets must all hold.
        assert!(ids("organ:eye licence:open").is_empty());
        // TCGA ranks its own studies by title.
        assert!(ids("tcga").iter().all(|i| i.starts_with("tcga-")));
    }

    #[test]
    fn everyday_names_find_datasets_titled_with_the_precise_one() {
        let all = crate::builtin();
        for (typed, id) in [
            ("kidney cancer", "tcga-kirc"),
            ("kidney cancer", "cptac-ccrcc"),
            ("liver cancer", "tcga-lihc"),
            ("liver cancer", "hcc-tace-seg"),
            ("bladder cancer", "tcga-blca"),
            ("ovarian cancer", "tcga-ov"),
            ("cervical cancer", "tcga-cesc"),
            ("stomach cancer", "tcga-stad"),
            ("breast cancer", "tcga-brca"),
            ("breast chemotherapy", "ispy2"),
            ("lung radiotherapy", "4d-lung"),
        ] {
            let found = search(&all, &Query::parse(typed));
            assert!(found.iter().any(|e| e.id == id), "{typed} misses {id}");
        }
    }

    #[test]
    fn counts_leave_out_their_own_facet() {
        let e = entries();
        let q = Query::parse("organ:eye");
        let counts = facet_counts(&e, &q);
        let organ = &counts.iter().find(|(f, _)| *f == Facet::Organ).unwrap().1;
        // Picking eye does not hide the other organs from the organ list.
        assert!(
            organ
                .iter()
                .any(|c| c.value == "breast" && c.count == 1 && !c.picked)
        );
        assert!(organ.iter().any(|c| c.value == "eye" && c.picked));
        let licence = &counts.iter().find(|(f, _)| *f == Facet::Licence).unwrap().1;
        // Other facets count within the eye entries only.
        assert_eq!(licence.iter().map(|c| c.count).sum::<usize>(), 1);
    }

    #[test]
    fn retired_entries_hide_unless_asked() {
        let mut e = entries();
        e[0].state = "retired".into();
        e[0].retired = "2026-12-15: test".into();
        let id = e[0].id.clone();
        assert!(!search(&e, &Query::default()).iter().any(|x| x.id == id));
        assert!(
            search(&e, &Query::parse("state:retired"))
                .iter()
                .any(|x| x.id == id)
        );
    }
}
