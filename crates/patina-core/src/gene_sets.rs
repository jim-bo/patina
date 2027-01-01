//! Sets of genes worth looking at together on a spatial run, each taken from
//! a published study: what a channel group is to a multiplex image.
//!
//! A study's file (`catalog/gene-sets/<dataset>.toml`) has the sets that the
//! paper of a dataset highlights, and `paper-<name>.toml` those of a paper
//! without data in the catalog. A run is offered the sets of its own paper
//! first, then those of other studies of the same cancer, then the few that
//! make sense in any tissue. Which genes a run has depends on its panel, so a
//! set says which of its genes are missing, and one that lacks most of them, or
//! all genes of something in its name, is not offered.
//!
//! The format is described in `docs/reference/gene-sets.md`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::genes::Genes;

/// The format version this crate reads.
pub const SCHEMA: u32 = 1;

/// Every file in `catalog/gene-sets/` (a test checks none is missing).
const FILES: &[(&str, &str)] = &[
    (
        "paper-bone-marrow-niches.toml",
        include_str!("../../../catalog/gene-sets/paper-bone-marrow-niches.toml"),
    ),
    (
        "paper-hepatocellular-regions.toml",
        include_str!("../../../catalog/gene-sets/paper-hepatocellular-regions.toml"),
    ),
    (
        "paper-kidney-clear-cell.toml",
        include_str!("../../../catalog/gene-sets/paper-kidney-clear-cell.toml"),
    ),
    (
        "paper-kidney-rare.toml",
        include_str!("../../../catalog/gene-sets/paper-kidney-rare.toml"),
    ),
    (
        "paper-liver-kupffer.toml",
        include_str!("../../../catalog/gene-sets/paper-liver-kupffer.toml"),
    ),
    (
        "paper-melanoma-regions.toml",
        include_str!("../../../catalog/gene-sets/paper-melanoma-regions.toml"),
    ),
    (
        "paper-neuroblastoma-cells.toml",
        include_str!("../../../catalog/gene-sets/paper-neuroblastoma-cells.toml"),
    ),
    (
        "paper-prostate-epithelium.toml",
        include_str!("../../../catalog/gene-sets/paper-prostate-epithelium.toml"),
    ),
    (
        "paper-prostate-tcga.toml",
        include_str!("../../../catalog/gene-sets/paper-prostate-tcga.toml"),
    ),
    (
        "paper-sclc-subtypes.toml",
        include_str!("../../../catalog/gene-sets/paper-sclc-subtypes.toml"),
    ),
    (
        "xenium-10x.toml",
        include_str!("../../../catalog/gene-sets/xenium-10x.toml"),
    ),
    (
        "xenium-bladder-dutreneo.toml",
        include_str!("../../../catalog/gene-sets/xenium-bladder-dutreneo.toml"),
    ),
    (
        "xenium-bladder-mibc-atlas.toml",
        include_str!("../../../catalog/gene-sets/xenium-bladder-mibc-atlas.toml"),
    ),
    (
        "xenium-brain-csf.toml",
        include_str!("../../../catalog/gene-sets/xenium-brain-csf.toml"),
    ),
    (
        "xenium-breast-xen-spat.toml",
        include_str!("../../../catalog/gene-sets/xenium-breast-xen-spat.toml"),
    ),
    (
        "xenium-crc-liver-mets-imc.toml",
        include_str!("../../../catalog/gene-sets/xenium-crc-liver-mets-imc.toml"),
    ),
    (
        "xenium-crc-peritoneal-mets.toml",
        include_str!("../../../catalog/gene-sets/xenium-crc-peritoneal-mets.toml"),
    ),
    (
        "xenium-ependymoma-supratentorial.toml",
        include_str!("../../../catalog/gene-sets/xenium-ependymoma-supratentorial.toml"),
    ),
    (
        "xenium-esophageal-brain-mets.toml",
        include_str!("../../../catalog/gene-sets/xenium-esophageal-brain-mets.toml"),
    ),
    (
        "xenium-gbm-cxcl12.toml",
        include_str!("../../../catalog/gene-sets/xenium-gbm-cxcl12.toml"),
    ),
    (
        "xenium-gbm-engineered-organoids.toml",
        include_str!("../../../catalog/gene-sets/xenium-gbm-engineered-organoids.toml"),
    ),
    (
        "xenium-gbm-niches.toml",
        include_str!("../../../catalog/gene-sets/xenium-gbm-niches.toml"),
    ),
    (
        "xenium-gbm-space.toml",
        include_str!("../../../catalog/gene-sets/xenium-gbm-space.toml"),
    ),
    (
        "xenium-glioma-matrisome.toml",
        include_str!("../../../catalog/gene-sets/xenium-glioma-matrisome.toml"),
    ),
    (
        "xenium-hnscc-bintrafusp.toml",
        include_str!("../../../catalog/gene-sets/xenium-hnscc-bintrafusp.toml"),
    ),
    (
        "xenium-hnscc-tcr.toml",
        include_str!("../../../catalog/gene-sets/xenium-hnscc-tcr.toml"),
    ),
    (
        "xenium-lung-breast-chuv.toml",
        include_str!("../../../catalog/gene-sets/xenium-lung-breast-chuv.toml"),
    ),
    (
        "xenium-medulloblastoma-nodular.toml",
        include_str!("../../../catalog/gene-sets/xenium-medulloblastoma-nodular.toml"),
    ),
    (
        "xenium-melanoma-nf1.toml",
        include_str!("../../../catalog/gene-sets/xenium-melanoma-nf1.toml"),
    ),
    (
        "xenium-merkel-tcr-t.toml",
        include_str!("../../../catalog/gene-sets/xenium-merkel-tcr-t.toml"),
    ),
    (
        "xenium-myeloma-evolution.toml",
        include_str!("../../../catalog/gene-sets/xenium-myeloma-evolution.toml"),
    ),
    (
        "xenium-myeloma-trephines.toml",
        include_str!("../../../catalog/gene-sets/xenium-myeloma-trephines.toml"),
    ),
    (
        "xenium-nkg2a-lung-ovary.toml",
        include_str!("../../../catalog/gene-sets/xenium-nkg2a-lung-ovary.toml"),
    ),
    (
        "xenium-oropharynx-hpv.toml",
        include_str!("../../../catalog/gene-sets/xenium-oropharynx-hpv.toml"),
    ),
    (
        "xenium-pdac-folfirinox-nivolumab.toml",
        include_str!("../../../catalog/gene-sets/xenium-pdac-folfirinox-nivolumab.toml"),
    ),
    (
        "xenium-pdac-upar.toml",
        include_str!("../../../catalog/gene-sets/xenium-pdac-upar.toml"),
    ),
    (
        "xenium-pleural-mesothelioma.toml",
        include_str!("../../../catalog/gene-sets/xenium-pleural-mesothelioma.toml"),
    ),
    (
        "xenium-skin-bcc-scc.toml",
        include_str!("../../../catalog/gene-sets/xenium-skin-bcc-scc.toml"),
    ),
    (
        "xenium-tnbc-stroma.toml",
        include_str!("../../../catalog/gene-sets/xenium-tnbc-stroma.toml"),
    ),
];

/// The gene sets of one dataset's paper.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Study {
    pub schema: u32,
    /// The catalog entry the paper is about. Empty when its data is not in the
    /// catalog, and its sets are for the runs in `also`.
    #[serde(default)]
    pub dataset: String,
    /// "Janesick et al. 2023", and where to read it.
    pub paper: String,
    pub url: String,
    /// What it is a study of: "breast cancer".
    pub tissue: String,
    /// The runs that are the paper's own, by their names in the catalog, when
    /// not all of the dataset's are.
    #[serde(default)]
    pub slides: Vec<String>,
    /// Other runs of the same cancer.
    #[serde(default)]
    pub also: Vec<Also>,
    pub sets: Vec<Set>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Also {
    pub dataset: String,
    /// All of the dataset's runs when empty.
    #[serde(default)]
    pub slides: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Set {
    pub name: String,
    /// Symbols, in the order of their colours.
    pub genes: Vec<String>,
    /// What the name promises: of each of these lists, the panel has to have a
    /// gene. "Vessels and immune cells" with no gene of vessels left would
    /// have someone take the immune cells for vessels.
    #[serde(default)]
    pub needs: Vec<Vec<String>>,
    /// What each gene stands for, and what the paper found.
    pub about: String,
    /// It makes sense in any tissue, not only the paper's.
    #[serde(default)]
    pub anywhere: bool,
}

/// Why a set is offered for a run, the closest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum From {
    /// The run is one of the paper's own.
    Paper,
    /// A study of the same cancer.
    SameCancer,
    /// A set for any tissue.
    Anywhere,
    /// It was searched for.
    Search,
}

/// A set as a run can show it.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub study: &'static Study,
    pub set: &'static Set,
    pub from: From,
    /// The genes that the panel has: the measurement column of each, and its
    /// colour. The colours go from the first on, as those are the furthest
    /// apart.
    pub genes: Vec<(String, usize)>,
    /// The genes that it lacks.
    pub missing: Vec<&'static str>,
}

impl Offer {
    /// "From the paper of this run", "From studies of breast cancer". It names
    /// what was studied, as a run can be of a close relative of that cancer.
    pub fn heading(&self) -> String {
        match self.from {
            From::Paper => "From the paper of this run".into(),
            From::Anywhere => "Immune cells, from studies of other tissues".into(),
            From::SameCancer | From::Search => format!("From studies of {}", self.study.tissue),
        }
    }

    /// How many of the cells have any of each gene: "Cells with at least one
    /// transcript: EPCAM 6%, CD8A 2%". A gene that is seldom found leaves the
    /// slide dark, which is not to be taken for cells that are not there.
    pub fn found(&self, genes: &Genes) -> String {
        let cells = genes.len().max(1) as f64;
        let wanted = |f: &usize| {
            let name = &genes.features()[*f].name;
            let mut mine = self.genes.iter().map(|g| &g.0);
            mine.any(|c| c.contains(name.as_str()) && genes.column(*f) == *c)
        };
        let mut found: Vec<usize> = (0..genes.features().len()).filter(wanted).collect();
        let place = |f: usize| self.genes.iter().position(|g| g.0 == genes.column(f));
        found.sort_by_key(|&f| place(f));
        let percent = |f: usize| 100.0 * f64::from(genes.features()[f].cells) / cells;
        let say = |&f: &usize| match (&genes.features()[f].name, percent(f)) {
            (name, p) if p > 0.0 && p < 1.0 => format!("{name} under 1%"),
            (name, p) => format!("{name} {p:.0}%"),
        };
        let all: Vec<String> = found.iter().map(say).collect();
        let few = found.iter().any(|&f| percent(f) < 5.0);
        let note = if few {
            ". A gene found in few cells can miss many of the cells it stands for"
        } else {
            ""
        };
        format!(
            "Cells with at least one transcript: {}{note}",
            all.join(", ")
        )
    }

    /// Whose finding it is, so that what one paper saw is not taken for what
    /// this run shows: "From another study: McCord et al. 2026, head and neck
    /// cancer".
    pub fn source(&self) -> String {
        let paper = &self.study.paper;
        match self.from {
            From::Paper => format!("From this run's paper: {paper}"),
            _ => format!("From another study: {paper}, {}", self.study.tissue),
        }
    }

    /// "VWF is not on this panel", when a gene is missing.
    pub fn lacks(&self) -> Option<String> {
        match self.missing.as_slice() {
            [] => None,
            [one] => Some(format!("{one} is not on this panel")),
            [most @ .., last] => Some(format!(
                "{} and {last} are not on this panel",
                most.join(", ")
            )),
        }
    }
}

/// Every study, by dataset.
pub fn builtin() -> &'static [Study] {
    static ALL: OnceLock<Vec<Study>> = OnceLock::new();
    ALL.get_or_init(|| {
        let parse = |(name, text): &(&str, &str)| {
            toml::from_str(text)
                .unwrap_or_else(|e| panic!("catalog/gene-sets/{name} does not parse: {e}"))
        };
        FILES.iter().map(parse).collect()
    })
}

fn from(study: &Study, set: &Set, run: Option<(&str, &str)>) -> Option<From> {
    if let Some((dataset, slide)) = run {
        let has = |slides: &[String]| slides.is_empty() || slides.iter().any(|s| s == slide);
        if study.dataset == dataset && has(&study.slides) {
            return Some(From::Paper);
        }
        let also = |a: &Also| a.dataset == dataset && has(&a.slides);
        if study.also.iter().any(also) {
            return Some(From::SameCancer);
        }
    }
    set.anywhere.then_some(From::Anywhere)
}

/// The column of every gene of the panel that a set names.
fn panel(genes: &Genes) -> HashMap<&'static str, String> {
    static NAMED: OnceLock<HashSet<&'static str>> = OnceLock::new();
    let named = NAMED.get_or_init(|| {
        let sets = builtin().iter().flat_map(|s| &s.sets);
        sets.flat_map(|s| &s.genes).map(String::as_str).collect()
    });
    let features = genes.features().iter().enumerate();
    let mut has = HashMap::new();
    for (f, one) in features.filter(|(_, f)| f.is_gene()) {
        if let Some(name) = named.get(one.name.as_str()) {
            has.entry(*name).or_insert_with(|| genes.column(f));
        }
    }
    has
}

fn offer(
    study: &'static Study,
    set: &'static Set,
    from: From,
    panel: &HashMap<&str, String>,
) -> Option<Offer> {
    let (mut genes, mut missing) = (Vec::new(), Vec::new());
    for name in &set.genes {
        match panel.get(name.as_str()) {
            Some(column) => genes.push((column.clone(), genes.len())),
            None => missing.push(name.as_str()),
        }
    }
    let has = |list: &Vec<String>| list.iter().any(|g| panel.contains_key(g.as_str()));
    let enough = genes.len() > 1 && genes.len() * 2 >= set.genes.len();
    (enough && set.needs.iter().all(has)).then_some(Offer {
        study,
        set,
        from,
        genes,
        missing,
    })
}

fn columns(o: &Offer) -> HashSet<&str> {
    o.genes.iter().map(|g| g.0.as_str()).collect()
}

/// What decides between two sets of the same genes.
fn closest(o: &Offer) -> (From, usize) {
    (o.from, o.missing.len())
}

/// The sets to offer on a run with these genes: `run` is its dataset and its
/// name in the catalog, when it came from there. With a `search`, the sets of
/// all studies whose name, tissue, paper or one of whose genes fits.
pub fn offers(genes: &Genes, run: Option<(&str, &str)>, search: &str) -> Vec<Offer> {
    let part = search.trim().to_lowercase();
    let panel = panel(genes);
    let mut out: Vec<Offer> = Vec::new();
    for study in builtin() {
        for set in &study.sets {
            let why = from(study, set, run);
            let why = if part.is_empty() {
                why
            } else {
                let has = |s: &str| s.to_lowercase().contains(&part);
                let gene = set.genes.iter().any(|g| g.eq_ignore_ascii_case(&part));
                let fits = gene || has(&set.name) || has(&study.tissue) || has(&study.paper);
                fits.then(|| why.unwrap_or(From::Search))
            };
            out.extend(why.and_then(|why| offer(study, set, why, &panel)));
        }
    }
    out.sort_by_key(|o| o.from);
    // On a small panel two sets can come down to the same genes. The one that
    // is listed is the one that `shown` names.
    let all = out.clone();
    out.retain(|o| {
        let same = all.iter().filter(|a| columns(a) == columns(o));
        same.min_by_key(|a| closest(a))
            .is_some_and(|a| std::ptr::eq(a.set, o.set))
    });
    if part.is_empty() {
        // The paper's own "Exhausted T cells" stands for the one for any tissue.
        let mut names = HashSet::new();
        out.retain(|o| names.insert(o.set.name.as_str()) || o.from != From::Anywhere);
    }
    out
}

/// The set that these columns are, when the cells are coloured by all its
/// genes that the panel has.
pub fn shown<'a>(
    genes: &Genes,
    run: Option<(&str, &str)>,
    columns: impl Iterator<Item = &'a str>,
) -> Option<Offer> {
    let columns: HashSet<&str> = columns.collect();
    if columns.len() < 2 {
        return None;
    }
    let bare = |c: &str| c.strip_prefix("Gene: ").unwrap_or(c).to_owned();
    let names: HashSet<String> = columns.iter().map(|c| bare(c)).collect();
    let mut panel_of = None;
    let all = builtin()
        .iter()
        .flat_map(|s| s.sets.iter().map(move |g| (s, g)));
    // Cheap first: reading the panel takes a moment, and this runs as the
    // layer list is drawn.
    let could = |g: &Set| g.genes.iter().filter(|n| names.contains(*n)).count() == names.len();
    let found = all.filter(|(_, g)| could(g)).filter_map(|(study, set)| {
        let panel = panel_of.get_or_insert_with(|| panel(genes));
        let why = from(study, set, run).unwrap_or(From::Search);
        let o = offer(study, set, why, panel)?;
        (o.genes.len() == columns.len()).then_some(o)
    });
    found.min_by_key(closest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::genes::{GENE, MOST_TOGETHER};

    #[test]
    fn every_file_is_built_in_and_sound() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../catalog/gene-sets");
        let mut there: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        there.sort();
        let named: Vec<&str> = FILES.iter().map(|f| f.0).collect();
        assert_eq!(there, named, "list every file in FILES, in order");
        let catalog = concat!(env!("CARGO_MANIFEST_DIR"), "/../../catalog");
        let runs = |dataset: &str| {
            std::fs::read_to_string(format!("{catalog}/tables/{dataset}.tsv"))
                .unwrap_or_else(|e| panic!("no catalog table for {dataset}: {e}"))
        };
        for (study, (file, _)) in builtin().iter().zip(FILES) {
            assert_eq!(study.schema, SCHEMA, "{file}");
            if study.dataset.is_empty() {
                assert!(file.starts_with("paper-"), "{file}");
                let listed = !study.also.is_empty() && study.slides.is_empty();
                assert!(listed, "{file} is for no run");
            } else {
                assert_eq!(format!("{}.toml", study.dataset), *file);
            }
            assert!(study.url.starts_with("https://doi.org/10."), "{file}");
            assert!(
                !study.paper.is_empty() && !study.tissue.is_empty(),
                "{file}"
            );
            assert!(!study.sets.is_empty(), "{file} has no sets");
            let own = (!study.dataset.is_empty()).then_some((&study.dataset, &study.slides));
            let also = study.also.iter().map(|a| (&a.dataset, &a.slides));
            let mut datasets = HashSet::new();
            for (dataset, slides) in own.into_iter().chain(also) {
                assert!(
                    datasets.insert((dataset, slides)),
                    "{file}: {dataset} twice"
                );
                let table = runs(dataset);
                for s in slides {
                    let has = table.contains(&format!("\t{s}\t"));
                    assert!(has, "{file}: {dataset} has no run called {s:?}");
                }
            }
            let mut names = HashSet::new();
            for set in &study.sets {
                let known = set
                    .needs
                    .iter()
                    .all(|n| !n.is_empty() && n.iter().all(|g| set.genes.contains(g)));
                assert!(known, "{file}: {} needs a gene it lacks", set.name);
                let what = format!("{file}: {}", set.name);
                assert!(names.insert(&set.name), "{what} is there twice");
                assert!((2..=MOST_TOGETHER).contains(&set.genes.len()), "{what}");
                let one: HashSet<_> = set.genes.iter().collect();
                assert_eq!(one.len(), set.genes.len(), "{what} has a gene twice");
                assert!(set.about.len() > 20 && !set.about.ends_with('.'), "{what}");
                assert!(set.name.chars().count() <= 50, "{what}: too long a name");
            }
        }
    }

    fn panel_of(names: &[&str]) -> Genes {
        let f = |n: &&str| [format!("ENSG-{n}"), (*n).to_owned(), GENE.to_owned()];
        let features = names.iter().map(f).collect();
        Genes::new(features, vec![1], vec!["a-1".into()], |_| vec![(0, 1)])
    }

    const SEEN: [&str; 8] = [
        "CEACAM6", "FASN", "ACTA2", "CD3D", "CD8A", "FOXP3", "IL2RA", "SOX2",
    ];

    #[test]
    fn a_run_is_offered_its_own_papers_sets_first() {
        let g = panel_of(&SEEN);
        let own = offers(&g, Some(("xenium-10x", "Breast cancer 1, section 1")), "");
        assert_eq!(own[0].set.name, "DCIS and invasive tumour");
        assert_eq!(own[0].from, From::Paper);
        assert_eq!(own[0].missing, ["KRT15"]);
        assert_eq!(own[0].lacks().unwrap(), "KRT15 is not on this panel");
        assert_eq!(own[0].genes[2], ("Gene: ACTA2".into(), 2));
        // Then the ones for any tissue, and none with fewer than two genes.
        assert!(own[1..].iter().all(|o| o.from == From::Anywhere));
        assert!(own.iter().all(|o| o.genes.len() > 1));
        // Another breast cancer run has them as another study's.
        let other = offers(&g, Some(("xenium-10x", "Breast ILC")), "");
        assert_eq!(other[0].from, From::SameCancer);
        assert_eq!(other[0].heading(), "From studies of breast cancer");
        // A run from nowhere, and one of other tissue, have only the last.
        for run in [None, Some(("xenium-10x", "Kidney cancer"))] {
            let any = offers(&g, run, "");
            assert!(!any.is_empty() && any.iter().all(|o| o.from == From::Anywhere));
        }
    }

    #[test]
    fn every_run_on_the_public_site_has_sets() {
        // The skin panel has few genes of immune cells, and this run had none.
        let skin = panel_of(&[
            "CD3E", "CD8A", "CD79A", "MZB1", "PDGFRA", "THY1", "CXCL12", "CCL19", "PMEL", "MLANA",
            "TYR", "MITF",
        ]);
        let melanoma = offers(&skin, Some(("xenium-10x", "Skin melanoma")), "");
        let names: Vec<&str> = melanoma.iter().map(|o| o.set.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Melanoma cells",
                "Inflammatory fibroblasts",
                "Lymphoid and plasma cells"
            ]
        );
        assert_eq!(
            melanoma[1].heading(),
            "From studies of basal and squamous cell skin cancer"
        );
        // A Visium HD run counts every gene.
        let all: Vec<&str> = (builtin().iter().flat_map(|s| &s.sets))
            .flat_map(|s| s.genes.iter().map(String::as_str))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let whole = panel_of(&all);
        for (run, tissue) in [
            (
                "Brain cancer (anaplastic oligodendroglioma), 6.5 mm",
                "glioblastoma",
            ),
            ("Prostate cancer (FFPE), 6.5 mm", "the normal prostate"),
            (
                "Breast cancer (DCIS, fresh frozen, Ultima), 6.5 mm",
                "breast cancer",
            ),
        ] {
            let sets = offers(&whole, Some(("visium-hd-10x", run)), "");
            assert_eq!(sets[0].from, From::SameCancer, "{run}");
            assert_eq!(sets[0].study.tissue, tissue, "{run}");
        }
    }

    #[test]
    fn sets_of_other_studies_are_found_by_search() {
        let g = panel_of(&SEEN);
        for search in ["invasive", "breast", "janesick", "fasn"] {
            let found = offers(&g, None, search);
            let has = found
                .iter()
                .any(|o| o.set.name == "DCIS and invasive tumour");
            assert!(has, "{search}");
        }
        assert!(offers(&g, None, "no such set").is_empty());
    }

    #[test]
    fn a_set_keeps_what_its_name_promises() {
        let gbm = Some(("xenium-10x", "Glioblastoma"));
        let names = |genes: &[&str]| -> Vec<&str> {
            let all = offers(&panel_of(genes), gbm, "");
            all.iter().map(|o| o.set.name.as_str()).collect()
        };
        // Three of five genes, and none of vessels.
        let without = ["SOX2", "OLIG1", "CD163"];
        assert!(names(&without).is_empty());
        let with = ["SOX2", "PECAM1", "CD163"];
        assert_eq!(names(&with), ["Glioma cells, vessels and macrophages"]);
        // Two studies' sets that come down to the same genes are one.
        let same = ["CD14", "CD163", "P2RY12", "CX3CR1"];
        assert_eq!(names(&same), ["Macrophages and microglia"]);
        let g = panel_of(&same);
        let columns = same.map(|n| format!("Gene: {n}"));
        let on = shown(&g, gbm, columns.iter().map(String::as_str)).unwrap();
        assert_eq!(on.set.name, "Macrophages and microglia");
    }

    #[test]
    fn the_set_shown_is_known_by_its_genes() {
        let g = panel_of(&SEEN);
        let name = |columns: &[&str]| {
            shown(&g, None, columns.iter().copied()).map(|o| o.set.name.as_str())
        };
        let all = ["Gene: FASN", "Gene: CEACAM6", "Gene: ACTA2"];
        assert_eq!(name(&all), Some("DCIS and invasive tumour"));
        assert_eq!(name(&all[..2]), None, "one of its genes was taken away");
        assert_eq!(name(&[&all[..], &["Gene: SOX2"]].concat()), None);
    }
}
