//! `docs/datasets.md` lists every dataset in the built-in catalog. It is
//! generated from the entries, and this test fails when the two disagree.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use patina_catalog::search::{licence_class, modality_group};
use patina_catalog::{Entry, builtin, thousands};
use patina_core::terms::{Kind, terms};

/// Past this many body sites a row says how many instead of naming them.
const MAX_ORGANS: usize = 5;

/// Text for a table cell or a link's label.
fn text(s: &str) -> String {
    s.replace('|', "\\|")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1000.0 {
        format!("{:.1} TB", gb / 1000.0)
    } else if gb >= 1.0 {
        format!("{gb:.0} GB")
    } else {
        format!("{:.0} MB", gb * 1000.0)
    }
}

fn count(n: u64) -> String {
    if n == 0 { String::new() } else { thousands(n) }
}

fn licence(e: &Entry) -> &str {
    match e.licence.as_str() {
        "NOASSERTION" => "Not stated",
        l => l,
    }
}

fn joined(mut v: Vec<String>) -> String {
    let mut seen = Vec::new();
    v.retain(|s| {
        let new = !seen.contains(s);
        seen.push(s.clone());
        new
    });
    v.join(", ")
}

fn organs(e: &Entry) -> String {
    if e.organs.len() > MAX_ORGANS {
        format!("{} body sites", e.organs.len())
    } else {
        e.organs.join(", ")
    }
}

fn stains(e: &Entry) -> String {
    let mut all: Vec<String> = Vec::new();
    for t in e.stains.iter().flat_map(|s| terms(Kind::Stain, s)) {
        // The method; the slides say which antibody.
        if !t.contains(": ") && !all.contains(&t) {
            all.push(t);
        }
    }
    joined(all)
}

fn scan_types(e: &Entry) -> String {
    joined(
        e.modalities
            .iter()
            .map(|m| modality_group(m).to_uppercase())
            .filter(|m| ["CT", "MR", "PET"].contains(&m.as_str()))
            .map(|m| if m == "MR" { "MRI".to_owned() } else { m })
            .collect(),
    )
}

type Column = (&'static str, &'static str, fn(&Entry) -> String);

const ORGAN: Column = ("Body site", "---", organs);
const STAIN: Column = ("Stain", "---", stains);
const SLIDES: Column = ("Slides", "---:", |e| count(e.slides));
const RUNS: Column = ("Runs", "---:", |e| count(e.slides));
const SCANS: Column = ("Scan series", "---:", |e| count(e.scans));
const TYPES: Column = ("Scan types", "---", scan_types);
const SIZE: Column = ("Size", "---:", |e| size(e.size_bytes));
const LICENCE: Column = ("Licence", "---", |e| licence(e).to_owned());

fn table(out: &mut String, entries: &[&Entry], columns: &[Column]) {
    out.push_str("| Dataset | Id |");
    for (name, ..) in columns {
        write!(out, " {name} |").unwrap();
    }
    out.push_str("\n| --- | --- |");
    for (_, rule, _) in columns {
        write!(out, " {rule} |").unwrap();
    }
    out.push('\n');
    for e in entries {
        write!(out, "| [{}]({}) | `{}` |", text(&e.title), e.homepage, e.id).unwrap();
        for (.., cell) in columns {
            write!(out, " {} |", text(&cell(e))).unwrap();
        }
        out.push('\n');
    }
    out.push('\n');
}

/// Whether its slides are spatial runs (Xenium or Visium HD).
fn runs(e: &Entry) -> bool {
    matches!(e.source.adapter.as_str(), "xenium" | "visium-hd")
}

fn page() -> String {
    let mut all = builtin();
    all.retain(|e| e.state != "retired");
    all.sort_by_key(|e| e.title.to_lowercase());
    let of = |f: fn(&Entry) -> bool| all.iter().filter(|e| f(e)).collect::<Vec<_>>();
    let both = of(|e| e.slides > 0 && e.scans > 0);
    let slides = of(|e| e.slides > 0 && e.scans == 0 && !runs(e));
    let xenium = of(|e| e.source.adapter == "xenium");
    let visium_hd = of(|e| e.source.adapter == "visium-hd");
    let scans = of(|e| e.slides == 0);
    let sum = |f: fn(&Entry) -> u64| all.iter().map(f).sum::<u64>();

    let mut out = String::from(
        "<!-- Generated from catalog/*.toml by crates/patina-catalog/tests/datasets_page.rs. Do not edit by hand: run\n     \
         PATINA_UPDATE_DOCS=1 cargo test -p patina-catalog --test datasets_page -->\n\n\
         # Datasets in the catalog\n\n",
    );
    writeln!(
        out,
        "Patina's Data catalog lists {} public datasets: {} pathology slides and {} \
         CT, MRI and PET series, {} in all. By default, slides stream from the \
         bucket their publisher keeps, and a scan is fetched when you open it. You \
         can also [keep a local copy](reference/catalog.md#keep-a-local-copy) of \
         a whole study on your own disk or server.\n",
        all.len(),
        thousands(sum(|e| e.slides)),
        thousands(sum(|e| e.scans)),
        size(sum(|e| e.size_bytes)),
    )
    .unwrap();
    out.push_str(
        "To use one, open **File > Data catalog…** in the desktop app and search by \
         name, body site, stain or image type, or use its id on the command line:\n\n\
         ```sh\n\
         patina catalog search breast has:region-annotations\n\
         patina catalog show camelyon16      # description, citation, licence and file rules\n\
         ```\n\n\
         [Public dataset catalog](reference/catalog.md) explains searching, adding \
         slides to a project, downloading, and how to add a dataset.\n\n\
         A scan is one DICOM series. Sizes are the whole dataset's. A few slides are in \
         more than one dataset.\n\n\
         - [Slides and scans](#slides-and-scans)\n\
         - [Slides](#slides)\n\
         - [Xenium runs](#xenium-runs)\n\
         - [Visium HD runs](#visium-hd-runs)\n\
         - [Scans](#scans)\n\
         - [Annotations that come with the slides](#annotations-that-come-with-the-slides)\n\
         - [Licences](#licences)\n\
         - [By body site](#by-body-site)\n\n",
    );

    writeln!(
        out,
        "## Slides and scans\n\n{} datasets hold both pathology slides and radiology scans. \
         Not every patient has both; `patina catalog show` says how many do.\n",
        both.len()
    )
    .unwrap();
    table(
        &mut out,
        &both,
        &[ORGAN, STAIN, SLIDES, SCANS, TYPES, SIZE, LICENCE],
    );
    writeln!(out, "## Slides\n\n{} datasets.\n", slides.len()).unwrap();
    table(&mut out, &slides, &[ORGAN, STAIN, SLIDES, SIZE, LICENCE]);
    writeln!(
        out,
        "## Xenium runs\n\n{} datasets with {} [Xenium runs](xenium.md): an image of the \
         section with its cells and the transcripts of each gene in them. A run is \
         downloaded when you open it. The size is what Patina fetches, which is less \
         than the publisher's.\n",
        xenium.len(),
        thousands(xenium.iter().map(|e| e.slides).sum()),
    )
    .unwrap();
    table(&mut out, &xenium, &[ORGAN, RUNS, SIZE, LICENCE]);
    writeln!(
        out,
        "## Visium HD runs\n\n{} {} with {} [Visium HD runs](visium-hd.md) (Space Ranger 4+): \
         the full-size H&E image with Space Ranger's segmented cells and whole-transcriptome \
         gene counts. A run is downloaded when you open it; Patina keeps only the H&E image, \
         cell outlines, gene counts and scale factors on disk (skipping the Loupe file and \
         secondary analyses).\n",
        visium_hd.len(),
        if visium_hd.len() == 1 {
            "dataset"
        } else {
            "datasets"
        },
        thousands(visium_hd.iter().map(|e| e.slides).sum()),
    )
    .unwrap();
    table(&mut out, &visium_hd, &[ORGAN, RUNS, SIZE, LICENCE]);
    writeln!(out, "## Scans\n\n{} datasets.\n", scans.len()).unwrap();
    table(&mut out, &scans, &[ORGAN, SCANS, TYPES, SIZE, LICENCE]);

    out.push_str(
        "## Annotations that come with the slides\n\n\
         Patina can add these to a project along with the slides.\n\n\
         | Dataset | Annotations | Made by |\n| --- | --- | --- |\n",
    );
    for e in &all {
        for l in &e.layers {
            writeln!(
                out,
                "| `{}` | {} | {} |",
                e.id,
                text(&l.title),
                text(&l.maker)
            )
            .unwrap();
        }
    }

    out.push_str(
        "\n## Licences\n\n\
         The licence is the publisher's, and most ask you to cite the dataset; \
         `patina catalog show` gives the citation. ",
    );
    let open = all
        .iter()
        .filter(|e| licence_class(&e.licence) == "open")
        .count();
    writeln!(
        out,
        "{open} datasets have an open licence (CC0 or CC BY). The others have conditions, \
         or no stated licence:\n"
    )
    .unwrap();
    // Datasets with the same licence and note share a line.
    let mut notes: BTreeMap<(&str, &str), Vec<String>> = BTreeMap::new();
    for e in &all {
        if licence_class(&e.licence) != "open" {
            notes
                .entry((licence(e), e.licence_note.as_str()))
                .or_default()
                .push(format!("`{}`", e.id));
        }
    }
    out.push_str("| Licence | Datasets | Note |\n| --- | --- | --- |\n");
    for ((licence, note), ids) in &notes {
        writeln!(
            out,
            "| {licence} | {} | {} |",
            ids.join(", "),
            text(&note.replace("the source above", "the dataset"))
        )
        .unwrap();
    }

    out.push_str(
        "\n## By body site\n\n| Body site | With slides | With scans |\n| --- | --- | --- |\n",
    );
    let mut sites: BTreeMap<&str, [Vec<String>; 2]> = BTreeMap::new();
    for e in &all {
        for o in &e.organs {
            let [with_slides, with_scans] = sites.entry(o).or_default();
            if e.slides > 0 {
                with_slides.push(format!("`{}`", e.id));
            }
            if e.scans > 0 {
                with_scans.push(format!("`{}`", e.id));
            }
        }
    }
    for (site, [with_slides, with_scans]) in &sites {
        writeln!(
            out,
            "| {site} | {} | {} |",
            with_slides.join(", "),
            with_scans.join(", ")
        )
        .unwrap();
    }
    out
}

#[test]
fn datasets_page_is_up_to_date() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/datasets.md");
    let want = page();
    if std::env::var_os("PATINA_UPDATE_DOCS").is_some() {
        std::fs::write(&path, &want).expect("write docs/datasets.md");
        return;
    }
    let have = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        have == want,
        "docs/datasets.md is out of date with catalog/. Regenerate it with\n  \
         PATINA_UPDATE_DOCS=1 cargo test -p patina-catalog --test datasets_page"
    );
}
