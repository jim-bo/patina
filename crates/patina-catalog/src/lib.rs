//! Public slide datasets, described once and loaded from where they are
//! published.
//!
//! Patina never hosts or re-serves data. A **catalog entry** (TOML, one
//! file per dataset, in the repository's `catalog/` folder or a group's own
//! folder) says where a dataset lives, its licence and terms, and how its
//! files map to cases, slides and roles. [`resolve`] asks the source for its
//! current file list and returns a [`Lock`]: one row per file with its URL,
//! size and checksum, written as a TSV lock file so a study can be
//! reproduced and drift between two resolves is visible ([`Lock::diff`]).
//! Slides in a lock are then streamed in place (`patina_slide::open_url`)
//! or fetched whole with a size-then-checksum check ([`fetch`]). A study can
//! also be kept on a disk, filled in behind while its slides stream
//! ([`copies`]).
//!
//! The format is described in `docs/reference/catalog.md`. Schema version
//! [`SCHEMA`] is the one this crate reads.

use std::collections::BTreeMap;
use std::path::Path;

use patina_slide::accounts::Site;
use serde::{Deserialize, Serialize};

pub mod api;
pub mod apply;
mod aspera;
pub mod aspera_setup;
pub mod clinical;
pub mod copies;
pub mod croissant;
pub(crate) mod fetch;
pub mod health;
pub mod layers;
mod lock;
pub mod names;
pub mod outlines;
mod resolve;
mod runs;
pub mod search;
pub mod slides;
pub mod stacks;
pub mod table;
mod zipped;

pub mod cli;

pub use apply::{Ctl, has_views, layers_onto, views_onto};
pub use copies::{Copies, CopyState, CopyStatus};
pub use fetch::{
    FetchError, FetchOutcome, Watch, bytes_needed, check_space, check_space_against, complete,
    destination, fetch, fetch_unless, fetch_watched, free_space, landed,
};
pub use layers::{Layer, LayerShape, merge as merge_layer, read_asap};
pub use lock::{Drift, Lock, LockRow};
pub use resolve::{Listing, Object, list_keys, list_s3, resolve, resolve_listing};
pub use runs::{run_dataset, run_name};
pub use search::{Facet, FacetCount, Query, facet_counts, search};
pub use slides::{SlideQuery, SlideRow, slide_facets, slide_rows};
pub use stacks::is_electron_microscopy;
pub use table::{SlideTable, resolve_table, table};

/// The catalog format version this crate reads.
pub const SCHEMA: u32 = 1;

/// This repository's `catalog/` folder, compiled in by `build.rs`: the
/// entries, and their slide tables gzipped.
mod compiled {
    include!(concat!(env!("OUT_DIR"), "/builtin.rs"));
}

/// One dataset.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub schema: u32,
    pub id: String,
    /// The dataset's own release, or the date the entry was pinned.
    pub version: String,
    pub title: String,
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub citation: String,
    /// SPDX identifier, or `NOASSERTION` when the publisher states none.
    pub licence: String,
    /// What the licence field cannot say: attribution asked for, or why
    /// there is no licence.
    #[serde(default)]
    pub licence_note: String,
    /// `none`, `accept-on-source`, `login`, `request` or `controlled`.
    pub terms: String,
    #[serde(default)]
    pub modalities: Vec<String>,
    #[serde(default)]
    pub stains: Vec<String>,
    /// Slide count and total size from the last resolve, for the list.
    #[serde(default)]
    pub slides: u64,
    /// CT, MR and PET scans (DICOM series), beside or instead of slides.
    #[serde(default)]
    pub scans: u64,
    #[serde(default)]
    pub size_bytes: u64,
    /// Bytes kept on disk when only selected files are extracted from larger
    /// downloaded archives; `0` means `size_bytes`.
    #[serde(default)]
    pub kept_bytes: u64,
    #[serde(default)]
    pub description: String,
    /// Organs or body sites the slides come from, in lower case, such as
    /// `breast` or `lymph node`. A search facet.
    #[serde(default)]
    pub organs: Vec<String>,
    /// What the dataset holds, from [`CONTENTS`]. A search facet.
    #[serde(default)]
    pub contents: Vec<String>,
    /// The dataset's id in the knowledge base (`core/wiki/datasets/<kb>.md`
    /// in jim-bo/knowledge-claude), for "what the literature says".
    #[serde(default)]
    pub kb: String,
    /// `loadable` (the default), `verified` (slides opened and the lock
    /// committed) or `retired`.
    #[serde(default = "loadable")]
    pub state: String,
    /// For a retired entry: when and why. Retired entries stay in the
    /// catalog so projects that used them still say where slides came from.
    #[serde(default)]
    pub retired: String,
    pub source: Source,
    /// Rules mapping the source's files to rows; the first that matches a
    /// file wins, and files no rule matches are left out.
    #[serde(default)]
    pub files: Vec<FileRule>,
    /// Annotation layers made for the slides (see [`layers`]).
    #[serde(default)]
    pub layers: Vec<Layer>,
    /// Channel views for the dataset's multiplex slides, read from the
    /// publisher's Minerva story when the slides are loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub views: Option<Views>,
}

/// Where a dataset's channel views come from: a Minerva story (an HTAN
/// viewer page) whose channel groups, such as "Immune 1", become one-tap
/// views on each slide (see [`patina_core::views`]). Views name markers,
/// so one story serves every case of a panel.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Views {
    /// The story's `index.html` or `exhibit.json`.
    pub minerva: String,
    /// Only slides of this stain get the views; empty for every slide.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stain: String,
}

/// Where the dataset lives.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// `s3`, `idc` (Imaging Data Commons DICOM series, from a slide table)
    /// `zenodo` (the files of one record), `biostudies` (a study in the
    /// BioImage Archive), `huggingface` (a dataset repository), `synapse`
    /// (files on Synapse, from a slide table), `zip` (files inside archives)
    /// or `aspera` (packages of the Cancer Imaging Archive,
    /// from a slide table). `gcs`, `https-list`, `gdc` and
    /// the rest of the design are later steps.
    pub adapter: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub region: String,
    /// Key prefix of the dataset; rule patterns are relative to it.
    #[serde(default)]
    pub prefix: String,
    #[serde(default = "yes")]
    pub anonymous: bool,
    /// A checksum list the publisher keeps beside the files.
    #[serde(default)]
    pub checksums: Option<Checksums>,
    /// The dataset's files, relative to the prefix, when the bucket is too
    /// big to list (GDC's `tcga-2-open` holds every open TCGA file). Each
    /// key is looked up on its own instead of listing the prefix; a key the
    /// source no longer has is an error, not a silent drop.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    /// For `idc`: the IDC collection id, such as `cptac_ov`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub collection: String,
    /// For `zenodo`: the record's number, such as `7418555`. For
    /// `biostudies`: the study's accession, such as `S-BIAD1285`. For
    /// `synapse`: the file that is asked about to see whether a person has
    /// access, as `syn<number>.<version>/<name>`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub record: String,
    /// For `biostudies`: the study's list of the files wanted, a JSON file
    /// among its own (`wsi_file_paths_v02.json`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub list: String,
    /// For `huggingface`: the dataset repository, `owner/name`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// For `huggingface`: the commit the files are read at, so that a slide
    /// keeps its address when its publisher changes the repository.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub revision: String,
    /// For `zip`: the archives' addresses. Each file in them is had by
    /// itself, so the host must answer range requests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archives: Vec<String>,
    /// The entry's slide table in `catalog/tables/` (see [`table`]); an
    /// `idc` or `aspera` entry's lock is built from it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub table: String,
}

fn yes() -> bool {
    true
}

fn loadable() -> String {
    "loadable".into()
}

/// The words an entry's `contents` may use.
pub const CONTENTS: &[&str] = &[
    "slides",
    "scans",
    "region-annotations",
    "cell-labels",
    "cell-outlines",
    "slide-labels",
    "masks",
    "cell-tables",
    "gene-counts",
    "clinical",
    "embeddings",
];

/// The words an entry's `state` may use.
pub const STATES: &[&str] = &["loadable", "verified", "retired"];

/// A publisher's checksum list, in `md5sum` / `sha256sum` format.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Checksums {
    /// Path relative to the prefix.
    pub file: String,
    /// `md5` or `sha256`.
    pub kind: String,
}

/// How files whose path matches `match` become lock rows.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FileRule {
    /// A path pattern relative to the prefix. `{name}` matches one path
    /// part (no `/`); `{name:regex}` matches the regex. The names can be
    /// used in the fields below.
    #[serde(rename = "match")]
    pub pattern: String,
    /// `slide`, `annotation`, `mask`, `sidecar` or `other`.
    pub role: String,
    #[serde(default)]
    pub case: String,
    #[serde(default)]
    pub slide: String,
    #[serde(default)]
    pub dataset: String,
    #[serde(default)]
    pub stain: String,
    /// `stream` or `download`; the default streams slides in formats that
    /// stream and downloads everything else.
    #[serde(default)]
    pub action: String,
}

impl Entry {
    /// The layers that come when none are named: all but those on request.
    pub fn usual_layers(&self) -> Vec<Layer> {
        let usual = self.layers.iter().filter(|l| !l.on_request);
        usual.cloned().collect()
    }

    /// Parse and check an entry.
    pub fn parse(text: &str) -> Result<Self, String> {
        let e: Entry = toml::from_str(text).map_err(|e| e.to_string())?;
        e.check()?;
        Ok(e)
    }

    fn check(&self) -> Result<(), String> {
        if self.schema != SCHEMA {
            return Err(format!(
                "{}: catalog schema {} (this Patina reads schema {SCHEMA})",
                self.id, self.schema
            ));
        }
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(format!(
                "bad id {:?}: use lower case, digits and -",
                self.id
            ));
        }
        if !["none", "accept-on-source", "login", "request", "controlled"]
            .contains(&self.terms.as_str())
        {
            return Err(format!("{}: unknown terms {:?}", self.id, self.terms));
        }
        if !STATES.contains(&self.state.as_str()) {
            return Err(format!("{}: unknown state {:?}", self.id, self.state));
        }
        if self.state == "retired" && self.retired.is_empty() {
            return Err(format!(
                "{}: a retired entry says when and why in `retired`",
                self.id
            ));
        }
        for c in &self.contents {
            if !CONTENTS.contains(&c.as_str()) {
                return Err(format!(
                    "{}: unknown contents {c:?} (use {})",
                    self.id,
                    CONTENTS.join(", ")
                ));
            }
        }
        if self.organs.iter().any(|o| o.to_lowercase() != *o) {
            return Err(format!("{}: organs are lower case", self.id));
        }
        for r in &self.files {
            Pattern::compile(&r.pattern).map_err(|e| format!("{}: {e}", self.id))?;
            if !["slide", "annotation", "mask", "sidecar", "cells", "other"]
                .contains(&r.role.as_str())
            {
                return Err(format!("{}: unknown role {:?}", self.id, r.role));
            }
            if !["", "stream", "download"].contains(&r.action.as_str()) {
                return Err(format!("{}: unknown action {:?}", self.id, r.action));
            }
        }
        if ![
            "s3",
            "gcs",
            "idc",
            "zenodo",
            "biostudies",
            "huggingface",
            "zip",
            "aspera",
            "xenium",
            "visium-hd",
            "synapse",
            "general-commons",
        ]
        .contains(&self.source.adapter.as_str())
        {
            return Err(format!(
                "{}: unknown adapter {:?}",
                self.id, self.source.adapter
            ));
        }
        if self.source.adapter == "idc"
            && (self.source.collection.is_empty() || self.source.table.is_empty())
        {
            return Err(format!(
                "{}: an idc source needs collection and table",
                self.id
            ));
        }
        let record = &self.source.record;
        if self.source.adapter == "zenodo"
            && (record.is_empty() || !record.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(format!(
                "{}: a zenodo source needs the record's number",
                self.id
            ));
        }
        if self.source.adapter == "biostudies" {
            let ok = |c: u8| c.is_ascii_alphanumeric() || c == b'-';
            if record.is_empty() || !record.bytes().all(ok) || self.source.list.is_empty() {
                return Err(format!(
                    "{}: a biostudies source needs the study's accession (record) and a file list",
                    self.id
                ));
            }
        }
        let hf = self.source.adapter == "huggingface";
        if hf
            && !(patina_slide::hf::is_repo(&self.source.repo)
                && patina_slide::hf::is_commit(&self.source.revision))
        {
            return Err(format!(
                "{}: a huggingface source needs repo (owner/name) and revision (a full commit id)",
                self.id
            ));
        }
        if hf && self.source.anonymous != (self.terms == "none") {
            return Err(format!(
                "{}: a source with terms to accept has anonymous = false, and one without has not",
                self.id
            ));
        }
        let archives = &self.source.archives;
        if self.source.adapter == "zip"
            && (archives.is_empty()
                || !archives
                    .iter()
                    .all(|a| a.starts_with("https://") && a.ends_with(".zip")))
        {
            return Err(format!(
                "{}: a zip source needs its archives' https addresses",
                self.id
            ));
        }
        if self.source.adapter == "aspera"
            && (self.source.table.is_empty()
                || !self.homepage.starts_with("https://")
                || self.homepage.contains('#'))
        {
            return Err(format!(
                "{}: an aspera source needs a table, and the dataset's page at the archive as its homepage",
                self.id
            ));
        }
        if matches!(self.source.adapter.as_str(), "xenium" | "visium-hd")
            && self.source.table.is_empty()
        {
            return Err(format!(
                "{}: a {} source needs a table",
                self.id, self.source.adapter
            ));
        }
        if self.source.adapter == "general-commons"
            && (self.source.table.is_empty() || self.needs_account())
        {
            return Err(format!(
                "{}: a general-commons source needs a table, and is open to everyone",
                self.id
            ));
        }
        if self.source.adapter == "synapse"
            && (self.source.table.is_empty()
                || self.source.anonymous
                || !self.needs_account()
                || patina_slide::synapse::SynapseFile::parse(&format!("synapse://{record}"))
                    .is_err())
        {
            return Err(format!(
                "{}: a synapse source needs a table, terms = \"login\", anonymous = false, and one of its files as record",
                self.id
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for l in &self.layers {
            l.check(&self.id)?;
            if !seen.insert(&l.id) {
                return Err(format!("{}: layer {:?} listed twice", self.id, l.id));
            }
        }
        Ok(())
    }

    /// Whether each person needs access of their own: an account at the
    /// source, with the dataset's terms accepted.
    pub fn needs_account(&self) -> bool {
        self.terms != "none"
    }

    /// For a dataset that needs an account: where, and what to ask there to
    /// see whether a person has access ([`Site::check_access`]). `None` when
    /// Patina cannot sign in to its source.
    pub fn account(&self) -> Option<(Site, String)> {
        if !self.needs_account() {
            return None;
        }
        match self.source.adapter.as_str() {
            "huggingface" => Some((Site::HuggingFace, self.source.repo.clone())),
            "synapse" => Some((Site::Synapse, format!("synapse://{}", self.source.record))),
            _ => None,
        }
    }

    /// What a person needs to read a dataset that is not open to anyone.
    pub fn access_note(&self) -> &'static str {
        match self.source.adapter.as_str() {
            "synapse" => "your own Synapse account, which is free",
            _ => "your own account, once you accept the terms",
        }
    }

    /// The page where a person reads and accepts the dataset's terms. On
    /// Synapse, where terms belong to files, the page of one of them.
    pub fn terms_url(&self) -> String {
        match self.source.adapter.as_str() {
            "synapse" => patina_slide::synapse::SynapseFile::parse(&format!(
                "synapse://{}",
                self.source.record
            ))
            .map_or_else(|_| self.homepage.clone(), |f| f.web_url()),
            "huggingface" => patina_slide::hf::dataset_page(&self.source.repo),
            _ => self.homepage.clone(),
        }
    }

    /// Why this dataset cannot go on a server, if it cannot. `own_accounts`:
    /// whether the server lets each person connect their own Hugging Face
    /// account (`[slides] own_accounts`).
    pub fn server_refusal(&self, own_accounts: bool) -> Option<String> {
        if self.source.adapter == "synapse" {
            return Some(format!(
                "{}: servers do not read datasets from Synapse yet. Use it in the desktop app, in a project on your own computer",
                self.id
            ));
        }
        if own_accounts {
            return None;
        }
        let why = if self.needs_account() {
            "each person needs their own access to this dataset, and slides on this server are open to everyone in the project"
        } else if self.source.adapter == "huggingface" {
            "servers do not read datasets from Hugging Face yet"
        } else {
            return None;
        };
        Some(format!(
            "{}: {why}. Use it in the desktop app, in a project on your own computer, or on a server where each person connects their own account",
            self.id
        ))
    }

    /// Whether `uri` is a streamed slide address belonging to this public
    /// catalog dataset (no personal account required).
    pub fn owns_public_stream_url(&self, uri: &str) -> bool {
        if self.server_refusal(false).is_some()
            || !patina_slide::is_stream_url(uri)
            || patina_slide::is_account_url(uri)
            || uri.split('/').any(|seg| seg == "..")
        {
            return false;
        }
        match self.source.adapter.as_str() {
            "s3" | "gcs" => {
                if !self.source.anonymous || self.source.bucket.is_empty() {
                    return false;
                }
                let scheme = if self.source.adapter == "gcs" {
                    "gs"
                } else {
                    "s3"
                };
                let prefix = format!("{scheme}://{}/{}", self.source.bucket, self.source.prefix);
                let Some(rest) = uri.strip_prefix(&prefix) else {
                    return false;
                };
                if rest.is_empty() {
                    return false;
                }
                if self.source.keys.is_empty() {
                    true
                } else {
                    self.source.keys.iter().any(|k| k == rest)
                }
            }
            "idc" => {
                let bucket = if self.source.bucket.is_empty() {
                    "idc-open-data"
                } else {
                    self.source.bucket.as_str()
                };
                let prefix = format!("s3://{bucket}/");
                uri.strip_prefix(&prefix)
                    .is_some_and(|rest| !rest.is_empty())
            }
            "zenodo" => {
                if self.source.record.is_empty() {
                    return false;
                }
                let prefix = format!("https://zenodo.org/records/{}/files/", self.source.record);
                uri.strip_prefix(&prefix)
                    .is_some_and(|rest| !rest.is_empty())
            }
            "biostudies" => {
                if self.source.record.is_empty()
                    || !uri.starts_with("https://ftp.ebi.ac.uk/biostudies/")
                {
                    return false;
                }
                let marker = format!("/{}/Files/", self.source.record);
                uri.find(&marker)
                    .is_some_and(|i| i + marker.len() < uri.len())
            }
            "general-commons" => {
                let Some((series, file)) = uri
                    .strip_prefix("crdc://")
                    .and_then(|rest| rest.rsplit_once('/'))
                else {
                    return false;
                };
                table::layer_table(&self.source.table).is_ok_and(|t| {
                    t.find("series", series)
                        .is_some_and(|r| t.get(r, "file") == file)
                })
            }
            _ => false,
        }
    }

    /// What the dataset holds, for people: "782 slides, 787 scan series".
    pub fn count_text(&self) -> String {
        let n = |n: u64, one: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{} {one}s", thousands(n)),
        };
        // A scan here is one DICOM series; an examination usually has several.
        let series = |n: u64| format!("{} scan series", thousands(n));
        match (self.slides, self.scans) {
            (s, 0) => n(s, "slide"),
            (0, c) => series(c),
            (s, c) => format!("{}, {}", n(s, "slide"), series(c)),
        }
    }

    /// The source as a URL prefix, such as `s3://camelyon-dataset/CAMELYON16/`.
    pub fn source_url(&self) -> String {
        match self.source.adapter.as_str() {
            "s3" => format!("s3://{}/{}", self.source.bucket, self.source.prefix),
            "gcs" => format!("gs://{}/{}", self.source.bucket, self.source.prefix),
            "idc" => format!("idc:{}", self.source.collection),
            "zenodo" => format!("https://zenodo.org/records/{}", self.source.record),
            "biostudies" => format!(
                "https://www.ebi.ac.uk/biostudies/studies/{}",
                self.source.record
            ),
            "huggingface" => patina_slide::hf::dataset_page(&self.source.repo),
            "zip" => self
                .source
                .archives
                .first()
                .and_then(|a| a.rsplit_once('/'))
                .map_or_else(String::new, |(folder, _)| format!("{folder}/")),
            "aspera" | "xenium" | "visium-hd" | "synapse" | "general-commons" => {
                self.homepage.clone()
            }
            a => format!("{a}:{}", self.source.prefix),
        }
    }

    /// The lock file name: `<id>@<version>.lock.tsv`.
    pub fn lock_name(&self) -> String {
        format!("{}@{}.lock.tsv", self.id, self.version)
    }

    /// Summary for lists and agents.
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "version": self.version,
            "title": self.title,
            "licence": self.licence,
            "terms": self.terms,
            "access": search::access(self),
            "terms_url": self.needs_account().then(|| self.terms_url()),
            "modalities": self.modalities,
            "stains": self.stains,
            "slides": self.slides,
            "scans": self.scans,
            "size_bytes": self.size_bytes,
            "kept_bytes": (self.kept_bytes > 0).then_some(self.kept_bytes),
            "source": self.source_url(),
            "homepage": self.homepage,
            "organs": self.organs,
            "contents": self.contents,
            "state": self.state,
            "loads": search::loads(self),
            "licence_class": search::licence_class(&self.licence),
            "kb": self.kb,
        })
    }
}

/// `25503` as `25,503`.
pub fn thousands(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The knowledge base page for a dataset id (`Entry::kb`).
pub fn kb_url(kb: &str) -> String {
    format!("https://github.com/jim-bo/knowledge-claude/blob/main/core/wiki/datasets/{kb}.md")
}

/// The built-in catalog: this repository's `catalog/` folder.
pub fn builtin() -> Vec<Entry> {
    static ENTRIES: std::sync::OnceLock<Vec<Entry>> = std::sync::OnceLock::new();
    ENTRIES
        .get_or_init(|| {
            compiled::ENTRIES
                .iter()
                .map(|(name, text)| {
                    Entry::parse(text)
                        .unwrap_or_else(|e| panic!("catalog/{name} does not parse: {e}"))
                })
                .collect()
        })
        .clone()
}

/// The locks committed under `catalog/locks/`, compiled in, so a fresh
/// install can plan, list and open the built-in datasets' slides without
/// listing their buckets first (N35).
const BUILTIN_LOCKS: &[(&str, &str)] = &[
    (
        "camelyon16@2016.1.lock.tsv",
        include_str!("../../../catalog/locks/camelyon16@2016.1.lock.tsv"),
    ),
    (
        "orion-crc@2023.1.lock.tsv",
        include_str!("../../../catalog/locks/orion-crc@2023.1.lock.tsv"),
    ),
    (
        "tcga-chol@2026-12-13.lock.tsv",
        include_str!("../../../catalog/locks/tcga-chol@2026-12-13.lock.tsv"),
    ),
    (
        "tcga-dlbc@2026-12-13.lock.tsv",
        include_str!("../../../catalog/locks/tcga-dlbc@2026-12-13.lock.tsv"),
    ),
    (
        "tcga-uvm@2026-12-13.lock.tsv",
        include_str!("../../../catalog/locks/tcga-uvm@2026-12-13.lock.tsv"),
    ),
];

/// The lock that ships with Patina for `entry`'s id and version, or one
/// made from its slide table (IDC entries); `None` when it must be
/// resolved by listing its source.
pub fn builtin_lock(entry: &Entry) -> Option<Lock> {
    let name = entry.lock_name();
    if let Some((_, text)) = BUILTIN_LOCKS.iter().find(|(n, _)| *n == name) {
        return Lock::parse(text).ok();
    }
    table::table(entry).ok().flatten()?;
    resolve_table(entry).ok()
}

/// Entries in a folder of `*.toml` files (a group's own catalog). Files
/// that do not parse are reported, not skipped silently.
pub fn load_dir(dir: &Path) -> (Vec<Entry>, Vec<String>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (out, errors);
    };
    let mut paths: Vec<_> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    paths.sort();
    for p in paths {
        match std::fs::read_to_string(&p)
            .map_err(|e| e.to_string())
            .and_then(|t| Entry::parse(&t))
        {
            Ok(e) => out.push(e),
            Err(e) => errors.push(format!("{}: {e}", p.display())),
        }
    }
    (out, errors)
}

/// The built-in entries plus those in `extra` folders; a later entry with
/// the same id replaces an earlier one.
pub fn all(extra: &[&Path]) -> (Vec<Entry>, Vec<String>) {
    let mut by_id: BTreeMap<String, Entry> = BTreeMap::new();
    for e in builtin() {
        by_id.insert(e.id.clone(), e);
    }
    let mut errors = Vec::new();
    for d in extra {
        let (es, errs) = load_dir(d);
        errors.extend(errs);
        for e in es {
            by_id.insert(e.id.clone(), e);
        }
    }
    (by_id.into_values().collect(), errors)
}

/// Find an entry by id.
pub fn find<'a>(entries: &'a [Entry], id: &str) -> Result<&'a Entry, String> {
    entries.iter().find(|e| e.id == id).ok_or_else(|| {
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        format!("no catalog entry {id:?}; there are {}", ids.join(", "))
    })
}

/// A compiled `match` pattern.
pub(crate) struct Pattern {
    re: regex::Regex,
}

impl Pattern {
    pub(crate) fn compile(p: &str) -> Result<Self, String> {
        let mut re = String::from("^");
        let mut rest = p;
        while let Some(open) = rest.find('{') {
            re.push_str(&regex::escape(&rest[..open]));
            let close = rest[open..]
                .find('}')
                .map(|c| open + c)
                .ok_or_else(|| format!("pattern {p:?}: {{ without }}"))?;
            // A `}` inside the regex part ends at the last `}` before the
            // next literal; allow `{n:\d{3}}` by counting braces.
            let mut depth = 0;
            let mut end = None;
            for (i, ch) in rest[open..].char_indices() {
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(open + i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let close = end.unwrap_or(close);
            let inner = &rest[open + 1..close];
            let (name, body) = inner.split_once(':').unwrap_or((inner, "[^/]+"));
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(format!("pattern {p:?}: bad name {name:?}"));
            }
            re.push_str(&format!("(?P<{name}>{body})"));
            rest = &rest[close + 1..];
        }
        re.push_str(&regex::escape(rest));
        re.push('$');
        let re = regex::Regex::new(&re).map_err(|e| format!("pattern {p:?}: {e}"))?;
        Ok(Self { re })
    }

    /// The captures of a matching path, plus `path`, `file` and `stem`.
    pub(crate) fn captures(&self, path: &str) -> Option<BTreeMap<String, String>> {
        let caps = self.re.captures(path)?;
        let mut vars = BTreeMap::new();
        for name in self.re.capture_names().flatten() {
            if let Some(m) = caps.name(name) {
                vars.insert(name.to_owned(), m.as_str().to_owned());
            }
        }
        let file = path.rsplit('/').next().unwrap_or(path);
        vars.insert("path".into(), path.to_owned());
        vars.insert("file".into(), file.to_owned());
        vars.insert(
            "stem".into(),
            file.split('.').next().unwrap_or(file).to_owned(),
        );
        Some(vars)
    }
}

/// Fill `{name}` placeholders from `vars`; unknown names stay as they are.
pub(crate) fn fill(template: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        match rest[open..].find('}') {
            Some(c) => {
                let name = &rest[open + 1..open + c];
                match vars.get(name) {
                    Some(v) => out.push_str(v),
                    None => out.push_str(&rest[open..=open + c]),
                }
                rest = &rest[open + c + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// File extensions `patina_slide` can stream (TIFF-based formats).
pub fn streams(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [".tif", ".tiff", ".svs", ".btf", ".tf8", ".ndpi"]
        .iter()
        .any(|e| p.ends_with(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_entries_parse() {
        let es = builtin();
        assert!(es.iter().any(|e| e.id == "camelyon16"));
        assert!(es.iter().any(|e| e.id == "orion-crc"));
        for e in &es {
            assert_eq!(e.schema, SCHEMA);
            // These have their rows in a slide table instead.
            assert!(
                !e.files.is_empty()
                    || ["idc", "aspera", "xenium", "visium-hd"]
                        .contains(&e.source.adapter.as_str()),
                "{} has file rules",
                e.id
            );
        }
    }

    #[test]
    fn patterns() {
        let p = Pattern::compile("images/{label:normal|tumor|test}_{n:\\d{3}}.tif").unwrap();
        let v = p.captures("images/tumor_012.tif").unwrap();
        assert_eq!(v["label"], "tumor");
        assert_eq!(v["n"], "012");
        assert_eq!(v["stem"], "tumor_012");
        assert!(p.captures("images/tumor_12.tif").is_none());
        assert!(p.captures("images/x/tumor_012.tif").is_none());
        assert_eq!(fill("{label}_{n}/{nope}", &v), "tumor_012/{nope}");
        let p = Pattern::compile("{case}/{scan}-registered.ome.tif").unwrap();
        let v = p.captures("CRC01/18459_A-registered.ome.tif").unwrap();
        assert_eq!(v["case"], "CRC01");
        assert!(p.captures("CRC01/x/y-registered.ome.tif").is_none());
        assert!(Pattern::compile("{bad name}").is_err());
    }

    #[test]
    fn rejects_bad_entries() {
        let ok = include_str!("../../../catalog/camelyon16.toml");
        assert!(Entry::parse(&ok.replace("schema = 1", "schema = 2")).is_err());
        assert!(Entry::parse(&ok.replace("terms = \"none\"", "terms = \"maybe\"")).is_err());
        assert!(Entry::parse(&format!("{ok}\nsurprise = 1\n")).is_err());
    }
}

#[cfg(test)]
mod committed_locks {
    use super::*;

    /// The locks committed under `catalog/locks/` still parse and still
    /// follow their entries' rules (offline: the rows are re-derived from
    /// the lock's own keys, sizes and checksums).
    #[test]
    fn committed_locks_match_their_entries() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../catalog/locks");
        let entries = builtin();
        for (file, slides) in [
            ("camelyon16@2016.1.lock.tsv", 399),
            ("orion-crc@2023.1.lock.tsv", 82),
            ("tcga-chol@2026-12-13.lock.tsv", 110),
            ("tcga-dlbc@2026-12-13.lock.tsv", 103),
            ("tcga-uvm@2026-12-13.lock.tsv", 150),
        ] {
            let text = std::fs::read_to_string(dir.join(file)).unwrap();
            let lock = Lock::parse(&text).unwrap();
            let entry = find(&entries, &lock.catalog).unwrap();
            assert_eq!(file, entry.lock_name());
            assert_eq!(
                builtin_lock(entry).as_ref(),
                Some(&lock),
                "{file} is compiled in"
            );
            assert_eq!(lock.slide_totals().0, slides, "{file}");
            // Rebuild the lock from its own listing: same rows.
            let listing = Listing {
                objects: lock
                    .rows
                    .iter()
                    .map(|r| Object {
                        key: format!("{}{}", entry.source.prefix, r.key),
                        size: r.size,
                        etag: r
                            .checksum
                            .trim_start_matches("etag:")
                            .trim_start_matches("md5:")
                            .to_owned(),
                    })
                    .collect(),
                checksums: None,
                listed_at: lock.resolved.clone(),
            };
            let again = resolve_listing(entry, &listing);
            let strip = |l: &Lock| -> Vec<LockRow> {
                l.rows
                    .iter()
                    .map(|r| LockRow {
                        checksum: String::new(),
                        ..r.clone()
                    })
                    .collect()
            };
            assert_eq!(
                strip(&again),
                strip(&lock),
                "{file}: rules and lock disagree"
            );
            // An entry that names its keys names exactly the lock's files,
            // and every one of them is a slide with a case.
            if !entry.source.keys.is_empty() {
                let mut keys = entry.source.keys.clone();
                keys.sort();
                let got: Vec<String> = lock.rows.iter().map(|r| r.key.clone()).collect();
                assert_eq!(keys, got, "{file}: keys and lock disagree");
                assert!(
                    lock.rows
                        .iter()
                        .all(|r| r.role == "slide" && !r.case.is_empty() && !r.dataset.is_empty()),
                    "{file}: every listed key is a slide with a case and a dataset"
                );
            }
        }
    }

    #[test]
    fn tcga_names_cases_and_datasets() {
        let entries = builtin();
        let e = find(&entries, "tcga-chol").unwrap();
        let listing = Listing {
            objects: vec![
                Object {
                    key: "016a6839-f18f-4dac-8943-78d5e04c24ae/TCGA-ZH-A8Y3-01Z-00-DX1.D4110867-EC54-4455-A335-3CB51AF67908.svs".into(),
                    size: 10,
                    etag: String::new(),
                },
                Object {
                    key: "092acc0c-c901-47b6-81a4-fc733fa63aa9/TCGA-4G-AAZT-11A-01-TS1.D2B6EE2B-B0BF-4262-9E08-62B67ABD9C42.svs".into(),
                    size: 10,
                    etag: String::new(),
                },
            ],
            checksums: None,
            listed_at: String::new(),
        };
        let lock = resolve_listing(e, &listing);
        let r: Vec<(&str, &str, &str)> = lock
            .rows
            .iter()
            .map(|r| (r.case.as_str(), r.slide.as_str(), r.dataset.as_str()))
            .collect();
        assert_eq!(
            r,
            vec![
                ("TCGA-ZH-A8Y3", "TCGA-ZH-A8Y3-01Z-00-DX1", "Diagnostic"),
                ("TCGA-4G-AAZT", "TCGA-4G-AAZT-11A-01-TS1", "Frozen"),
            ]
        );
        assert!(lock.rows.iter().all(|r| r.action == "stream"));
    }

    #[test]
    fn owns_public_stream_url_matches_public_entries_only() {
        let entries = builtin();
        let camelyon = find(&entries, "camelyon16").unwrap();
        assert!(
            camelyon
                .owns_public_stream_url("s3://camelyon-dataset/CAMELYON16/images/normal_001.tif")
        );
        assert!(!camelyon.owns_public_stream_url("s3://camelyon-dataset/CAMELYON16/"));
        assert!(!camelyon.owns_public_stream_url("s3://camelyon-dataset/OTHER/a.tif"));
        assert!(
            !camelyon.owns_public_stream_url("s3://camelyon-dataset/CAMELYON16/../OTHER/a.tif")
        );
        assert!(!camelyon.owns_public_stream_url("s3://someone-else/a.tif"));

        // Entries with an explicit key list only allow their listed keys.
        let chol = find(&entries, "tcga-chol").unwrap();
        let listed = format!("s3://tcga-2-open/{}", chol.source.keys[0]);
        assert!(chol.owns_public_stream_url(&listed));
        assert!(!chol.owns_public_stream_url("s3://tcga-2-open/unlisted/slide.svs"));

        // Zenodo and IDC entries match their published prefixes.
        let scc = find(&entries, "multi-scanner-scc").unwrap();
        assert!(
            scc.owns_public_stream_url("https://zenodo.org/records/7418555/files/scc_34_nz20.tif")
        );
        assert!(!scc.owns_public_stream_url("https://zenodo.org/records/9999999/files/a.tif"));

        // Account-gated datasets never match as public catalog URLs.
        for e in entries.iter().filter(|e| e.needs_account()) {
            assert!(!e.owns_public_stream_url("hf://datasets/org/repo/a.svs"));
            assert!(!e.owns_public_stream_url("synapse://syn123/a.svs"));
        }
    }
}
