//! Compiles the repository's `catalog/` folder in: every entry as text, and
//! every slide table gzipped (the tables are 29 MB of TSV, 9 MB packed), with
//! the lists of sections of its stacks and the copies of patient tables, so a new dataset is only new files
//! there.

use std::io::Write;
use std::path::{Path, PathBuf};

fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == ext))
        .collect();
    v.sort();
    for p in &v {
        println!("cargo:rerun-if-changed={}", p.display());
    }
    v
}

fn name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"))
        .join("../../catalog")
        .canonicalize()
        .expect("the repository's catalog/ folder");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("set by cargo"));
    let mut code = String::from("pub(crate) const ENTRIES: &[(&str, &str)] = &[\n");
    for p in files(&root, "toml") {
        code.push_str(&format!(
            "    ({:?}, include_str!({:?})),\n",
            name(&p),
            p.display().to_string()
        ));
    }
    for (list, folder) in [
        ("TABLES", "tables"),
        ("STACKS", "stacks"),
        ("COPIES", "clinical/copies"),
    ] {
        code.push_str(&format!(
            "];\n\npub(crate) const {list}: &[(&str, &[u8])] = &[\n"
        ));
        for p in files(&root.join(folder), "tsv") {
            let gz = out.join(format!("{}-{}.gz", folder.replace('/', "-"), name(&p)));
            let raw = std::fs::read(&p).expect("a table");
            let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(7));
            w.write_all(&raw).expect("gzip");
            std::fs::write(&gz, w.finish().expect("gzip")).expect("write");
            code.push_str(&format!(
                "    ({:?}, include_bytes!({:?})),\n",
                name(&p),
                gz.display().to_string()
            ));
        }
    }
    code.push_str("];\n");
    std::fs::write(out.join("builtin.rs"), code).expect("write");
}
