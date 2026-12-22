//! Slide tables: one row per slide, with what the source's own index says
//! about it (organ, fixative, objective, pixel size, …), committed beside
//! an entry as `catalog/tables/<name>.tsv`.
//!
//! An `idc` entry's lock comes from its table: the Imaging Data Commons
//! bucket holds a million series folders, so listing it would not do; its
//! index (idc-index-data) maps collections, patients and slides to folders,
//! and `scripts/make-idc-table.py` turns one collection into a table with
//! each folder's exact size.

use crate::{Entry, Lock, LockRow};

/// The tables of the built-in entries, compiled in.
const BUILTIN_TABLES: &[(&str, &str)] = &[
    (
        "cmb-pca.tsv",
        include_str!("../../../catalog/tables/cmb-pca.tsv"),
    ),
    (
        "cptac-coad.tsv",
        include_str!("../../../catalog/tables/cptac-coad.tsv"),
    ),
    (
        "cptac-ov.tsv",
        include_str!("../../../catalog/tables/cptac-ov.tsv"),
    ),
    (
        "tcga-rad-path.tsv",
        include_str!("../../../catalog/tables/tcga-rad-path.tsv"),
    ),
];

/// Layer tables (see [`crate::layers`]): one row per slide that a layer
/// covers, naming the folder that holds its file.
const LAYER_TABLES: &[(&str, &str)] = &[(
    "tcga-uvm-nuclei.tsv",
    include_str!("../../../catalog/tables/tcga-uvm-nuclei.tsv"),
)];

/// A built-in layer table, parsed.
pub fn layer_table(name: &str) -> Result<SlideTable, String> {
    let text = LAYER_TABLES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, t)| *t)
        .ok_or_else(|| format!("no built-in layer table {name}"))?;
    SlideTable::parse(text).map_err(|e| format!("{name}: {e}"))
}

/// Columns every table has.
pub const REQUIRED: &[&str] = &["series", "case", "slide", "size"];

/// A parsed slide table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlideTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl SlideTable {
    /// Parse a TSV with a header row; `#` lines are comments.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty());
        let columns: Vec<String> = lines
            .next()
            .ok_or("empty slide table")?
            .split('\t')
            .map(str::to_owned)
            .collect();
        for c in REQUIRED {
            if !columns.iter().any(|x| x == c) {
                return Err(format!("slide table has no {c} column"));
            }
        }
        let mut rows = Vec::new();
        for (n, l) in lines.enumerate() {
            let row: Vec<String> = l.split('\t').map(str::to_owned).collect();
            if row.len() != columns.len() {
                return Err(format!(
                    "slide table row {}: {} fields, the header has {}",
                    n + 1,
                    row.len(),
                    columns.len()
                ));
            }
            rows.push(row);
        }
        Ok(Self { columns, rows })
    }

    /// The value of `column` in `row`, or "" when there is no such column.
    pub fn get<'a>(&self, row: &'a [String], column: &str) -> &'a str {
        self.columns
            .iter()
            .position(|c| c == column)
            .and_then(|i| row.get(i))
            .map_or("", String::as_str)
    }
}

/// The entry's slide table, if it names one.
pub fn table(entry: &Entry) -> Result<Option<SlideTable>, String> {
    let name = &entry.source.table;
    if name.is_empty() {
        return Ok(None);
    }
    let text = BUILTIN_TABLES
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, t)| *t)
        .ok_or_else(|| format!("{}: no built-in slide table {name}", entry.id))?;
    SlideTable::parse(text)
        .map(Some)
        .map_err(|e| format!("{}: {name}: {e}", entry.id))
}

/// An `idc` entry's lock, from its table: one folder row per series, streamed.
pub fn resolve_table(entry: &Entry) -> Result<Lock, String> {
    let t = table(entry)?.ok_or_else(|| format!("{}: an idc entry needs a table", entry.id))?;
    let bucket = if entry.source.bucket.is_empty() {
        "idc-open-data"
    } else {
        entry.source.bucket.as_str()
    };
    let stain_default = entry.stains.first().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    for r in &t.rows {
        let series = t.get(r, "series");
        let size: u64 = t
            .get(r, "size")
            .parse()
            .map_err(|_| format!("{}: bad size for {series}", entry.id))?;
        let stain = match t.get(r, "stain") {
            "" => stain_default.clone(),
            s => s.to_owned(),
        };
        rows.push(LockRow {
            key: format!("{series}/"),
            url: format!("s3://{bucket}/{series}/"),
            size,
            checksum: String::new(),
            case: t.get(r, "case").to_owned(),
            slide: t.get(r, "slide").to_owned(),
            role: "slide".into(),
            dataset: t.get(r, "dataset").to_owned(),
            stain,
            licence: entry.licence.clone(),
            action: "stream".into(),
        });
    }
    Ok(Lock {
        catalog: entry.id.clone(),
        version: entry.version.clone(),
        source: entry.source_url(),
        resolved: crate::resolve::now_rfc3339(),
        checksums: format!(
            "none: IDC series folders, sizes from listing each folder when {} was made",
            entry.source.table
        ),
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cptac_ov_table_becomes_a_lock() {
        let e = crate::builtin()
            .into_iter()
            .find(|e| e.id == "cptac-ov")
            .unwrap();
        let t = table(&e).unwrap().unwrap();
        assert_eq!(t.rows.len(), 222);
        let lock = resolve_table(&e).unwrap();
        assert_eq!(lock.rows.len(), 222);
        let r = &lock.rows[0];
        assert!(r.key.ends_with('/') && r.url.starts_with("s3://idc-open-data/"));
        assert_eq!((r.role.as_str(), r.action.as_str()), ("slide", "stream"));
        assert_eq!(r.stain, "H&E");
        assert_eq!(r.licence, "CC-BY-4.0");
        let cases: std::collections::BTreeSet<&str> =
            lock.rows.iter().map(|r| r.case.as_str()).collect();
        assert_eq!(cases.len(), 73);
    }

    #[test]
    fn every_idc_entry_has_its_table() {
        for e in crate::builtin()
            .iter()
            .filter(|e| e.source.adapter == "idc")
        {
            let lock = resolve_table(e).unwrap();
            assert_eq!(lock.rows.len() as u64, e.slides, "{}", e.id);
            let bytes: u64 = lock.rows.iter().map(|r| r.size).sum();
            assert_eq!(bytes, e.size_bytes, "{}", e.id);
        }
    }

    #[test]
    fn tables_are_checked() {
        assert!(SlideTable::parse("").is_err());
        assert!(SlideTable::parse("series\tcase\tslide\n").is_err());
        let t = SlideTable::parse("# c\nseries\tcase\tslide\tsize\na\tb\tc\t1\n").unwrap();
        assert_eq!(t.get(&t.rows[0], "case"), "b");
        assert_eq!(t.get(&t.rows[0], "organ"), "");
        assert!(SlideTable::parse("series\tcase\tslide\tsize\na\tb\n").is_err());
    }
}
