//! Every `docs/<name>.md` the code points people at exists (N2: `patina
//! --help` sent readers to docs/automation.md, which never existed).

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target") {
                rust_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `docs/....md` paths in `text`.
fn doc_paths(text: &str) -> Vec<&str> {
    let ok = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.');
    let mut out = Vec::new();
    for (i, _) in text.match_indices("docs/") {
        let rest = &text[i..];
        let end = rest.find(|c: char| !ok(c)).unwrap_or(rest.len());
        let p = rest[..end].trim_end_matches('.');
        if p.ends_with(".md")
            && (i == 0 || !text[..i].ends_with(|c: char| c.is_ascii_alphanumeric()))
        {
            out.push(p);
        }
    }
    out
}

#[test]
fn docs_the_code_names_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    let mut missing = Vec::new();
    for f in files
        .into_iter()
        .filter(|f| !f.ends_with("tests/doc_links.rs"))
    {
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        for p in doc_paths(&text) {
            if !root.join(p).exists() {
                missing.push(format!("{} names {p}", f.display()));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}
