//! Slide tables: one row per slide, with what the source's own index says
//! about it (organ, fixative, objective, pixel size, …), committed beside
//! an entry as `catalog/tables/<name>.tsv`.
//!
//! An `idc` entry's lock comes from its table: the Imaging Data Commons
//! bucket holds a million series folders, so listing it would not do; its
//! index (idc-index-data) maps collections, patients and slides to folders,
//! and `scripts/make-idc-entries.py` turns its collections into entries and
//! tables with each folder's exact size.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};

use crate::{Entry, Lock, LockRow};

/// The text of a table of `catalog/tables/`, unpacked.
pub(crate) fn builtin_text(name: &str) -> Option<Result<String, String>> {
    let (_, gz) = crate::compiled::TABLES.iter().find(|(n, _)| *n == name)?;
    let mut text = String::new();
    let read = flate2::read::GzDecoder::new(*gz).read_to_string(&mut text);
    Some(read.map(|_| text).map_err(|e| e.to_string()))
}

/// A table of `catalog/tables/`, parsed.
fn builtin_table(name: &str) -> Option<Result<SlideTable, String>> {
    Some(builtin_text(name)?.and_then(|text| SlideTable::parse(&text)))
}

/// A built-in table that no entry's source names, parsed.
pub fn read_table(name: &str) -> Result<SlideTable, String> {
    builtin_table(name)
        .ok_or_else(|| format!("no built-in layer table {name}"))?
        .map_err(|e| format!("{name}: {e}"))
}

/// A built-in layer table, parsed. Kept once read: a layer looks up each
/// slide of a dataset in it, and a dataset has thousands.
pub fn layer_table(name: &str) -> Result<Arc<SlideTable>, String> {
    static READ: Mutex<BTreeMap<String, Arc<SlideTable>>> = Mutex::new(BTreeMap::new());
    let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(t) = read.get(name) {
        return Ok(t.clone());
    }
    let t = Arc::new(read_table(name)?);
    read.insert(name.to_owned(), t.clone());
    Ok(t)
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

    /// The first row whose `column` is `value`.
    pub fn find(&self, column: &str, value: &str) -> Option<&[String]> {
        let i = self.columns.iter().position(|c| c == column)?;
        self.rows
            .iter()
            .find(|r| r.get(i).is_some_and(|v| v == value))
            .map(Vec::as_slice)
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
    builtin_table(name)
        .ok_or_else(|| format!("{}: no built-in slide table {name}", entry.id))?
        .map(Some)
        .map_err(|e| format!("{}: {name}: {e}", entry.id))
}

/// The key a table's row has in the lock ([`LockRow::key`]).
pub(crate) fn row_key(entry: &Entry, t: &SlideTable, r: &[String]) -> String {
    let series = t.get(r, "series");
    match entry.source.adapter.as_str() {
        "aspera" => series.to_owned(),
        "synapse" | "general-commons" => format!("{series}/{}", t.get(r, "file")),
        _ => format!("{series}/"),
    }
}

/// An `idc`, `aspera`, `xenium` or `synapse` entry's lock, from its table.
///
/// For `idc` there is one folder row per series. Slides stream; scans (rows
/// whose `modality` is not `Slide`) are fetched whole when opened, as the
/// slice viewer reads files. For `aspera` there is one row per file, which is
/// always fetched whole. For `xenium` there is one row per run, whose `url`
/// says which files it is made of. For `synapse` there is one row per file:
/// `series` is its number and version, `file` its name; the entry's
/// `[[files]]` rule says whether they stream.
pub fn resolve_table(entry: &Entry) -> Result<Lock, String> {
    let t = table(entry)?.ok_or_else(|| format!("{}: this entry needs a table", entry.id))?;
    let aspera = entry.source.adapter == "aspera";
    let xenium = entry.source.adapter == "xenium";
    let synapse = entry.source.adapter == "synapse";
    let commons = entry.source.adapter == "general-commons";
    // Files on Synapse differ: an entry's rule says whether they stream.
    let whole = synapse && entry.files.iter().any(|r| r.action == "download");
    let page = entry.homepage.trim_start_matches("https://");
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
        let scan = !matches!(t.get(r, "modality"), "" | "Slide");
        let stain = match t.get(r, "stain") {
            _ if scan => String::new(),
            "" => stain_default.clone(),
            s => s.to_owned(),
        };
        rows.push(LockRow {
            key: row_key(entry, &t, r),
            url: match t.get(r, "bucket") {
                _ if xenium => t.get(r, "url").to_owned(),
                _ if synapse => format!("synapse://{series}/{}", t.get(r, "file")),
                _ if commons => format!("crdc://{series}/{}", t.get(r, "file")),
                _ if aspera => format!("aspera://{page}#{}/{series}", t.get(r, "package")),
                "" => format!("s3://{bucket}/{series}/"),
                other => format!("s3://{other}/{series}/"),
            },
            size,
            checksum: match t.get(r, "md5") {
                "" => String::new(),
                m => format!("md5:{m}"),
            },
            case: t.get(r, "case").to_owned(),
            slide: t.get(r, "slide").to_owned(),
            role: if scan { "series" } else { "slide" }.into(),
            dataset: t.get(r, "dataset").to_owned(),
            stain,
            licence: entry.licence.clone(),
            // A few files have to be read whole for even a small part.
            action: if scan
                || aspera
                || xenium
                || whole
                || commons && t.get(r, "action") == "download"
            {
                "download"
            } else {
                "stream"
            }
            .into(),
        });
    }
    Ok(Lock {
        catalog: entry.id.clone(),
        version: entry.version.clone(),
        source: entry.source_url(),
        resolved: crate::resolve::now_rfc3339(),
        checksums: if synapse {
            "md5 from Synapse for every file".into()
        } else if commons {
            "md5 from the General Commons for every file".into()
        } else if aspera {
            let n = rows.iter().filter(|r| !r.checksum.is_empty()).count();
            format!("md5 from the archive for {n} of {} files", rows.len())
        } else if xenium {
            format!(
                "none: each file's size as published when {} was made; archives check their own files",
                entry.source.table
            )
        } else {
            format!(
                "none: IDC series folders, sizes from listing each folder when {} was made",
                entry.source.table
            )
        },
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
    fn every_entry_with_a_table_agrees_with_it() {
        for e in crate::builtin().iter().filter(|e| {
            ["idc", "aspera", "xenium", "synapse", "general-commons"]
                .contains(&e.source.adapter.as_str())
        }) {
            let lock = resolve_table(e).unwrap();
            assert_eq!(lock.slide_totals().0 as u64, e.slides, "{}", e.id);
            assert_eq!(lock.scan_totals().0 as u64, e.scans, "{}", e.id);
            let bytes: u64 = lock.rows.iter().map(|r| r.size).sum();
            assert_eq!(bytes, e.size_bytes, "{}", e.id);
        }
    }

    /// Issue 656: the published files give these six slides another stain,
    /// and the images show H&E.
    #[test]
    fn stains_are_what_the_slides_show() {
        let seen = [
            ("cmb-lca", "MSB-04347-03-03"),
            ("cmb-gec", "MSB-09006-01-03"),
            ("cmb-pca", "MSB-00030-01-02"),
            ("cmb-mml", "MSB-00440-01-02"),
            ("cmb-mml", "MSB-07859-01-02"),
            ("cmb-aml", "MSB-04591-13-02"),
        ];
        let entries = crate::builtin();
        for (id, slide) in seen {
            let e = entries.iter().find(|e| e.id == id).unwrap();
            let t = table(e).unwrap().unwrap();
            let row = t.find("slide", slide).unwrap();
            assert_eq!(t.get(row, "stain"), "H&E", "{id} {slide}");
        }
        for e in entries.iter().filter(|e| e.source.adapter == "idc") {
            let t = table(e).unwrap().unwrap();
            let held: Vec<&str> = t.rows.iter().map(|r| t.get(r, "stain")).collect();
            // "IHC: Immunohistochemical stain" names no marker.
            assert!(
                !held.iter().any(|s| s.contains("histochemical stain")),
                "{}",
                e.id
            );
            // A study is listed under IHC or Unstained only if it has such a slide.
            for stain in e.stains.iter().filter(|s| *s == "IHC" || *s == "Unstained") {
                assert!(
                    held.iter().any(|s| s.split(':').next() == Some(stain)),
                    "{} has no {stain} slide",
                    e.id
                );
            }
        }
    }

    #[test]
    fn synapse_files_need_an_account_and_say_how_they_load() {
        let entries = crate::builtin();
        let mine: Vec<_> = entries
            .iter()
            .filter(|e| e.source.adapter == "synapse")
            .collect();
        assert_eq!(mine.len(), 6);
        for e in mine {
            // No server takes them, not even one where people have accounts.
            assert!(e.server_refusal(false).is_some() && e.server_refusal(true).is_some());
            let lock = resolve_table(e).unwrap();
            let loads = crate::search::loads(e);
            let action = if loads == "streams" {
                "stream"
            } else {
                "download"
            };
            // What says whether a person has access is one of the files.
            let (_, asked) = e.account().unwrap();
            assert!(lock.rows.iter().any(|r| r.url == asked), "{}", e.id);
            for r in &lock.rows {
                let f = patina_slide::synapse::SynapseFile::parse(&r.url).unwrap();
                assert_eq!(f.url(), r.url);
                assert_eq!((r.role.as_str(), r.action.as_str()), ("slide", action));
                assert_eq!(r.checksum.len(), "md5:".len() + 32, "{}", r.key);
            }
        }
    }

    #[test]
    fn general_commons_files_are_open_and_a_server_takes_only_listed_ones() {
        let entries = crate::builtin();
        let mine: Vec<_> = entries
            .iter()
            .filter(|e| e.source.adapter == "general-commons")
            .collect();
        assert!(!mine.is_empty());
        for e in mine {
            assert!(!e.needs_account() && e.server_refusal(false).is_none());
            let lock = resolve_table(e).unwrap();
            // Each of these cores is one long strip.
            let whole = e.id == "htan-duke-cores";
            let loads = if whole { "download" } else { "streams" };
            assert_eq!(crate::search::loads(e), loads, "{}", e.id);
            let streams = lock.rows.iter().any(|r| r.action == "stream");
            assert_ne!(streams, whole, "{}", e.id);
            for r in &lock.rows {
                let f = patina_slide::crdc::CrdcFile::parse(&r.url).unwrap();
                assert_eq!(f.url(), r.url);
                assert_eq!(r.checksum.len(), "md5:".len() + 32, "{}", r.key);
                assert!(!r.case.is_empty(), "{}", r.key);
            }
            assert!(e.owns_public_stream_url(&lock.rows[0].url));
            let other = "crdc://dg.4DFC/00000000-0000-0000-0000-000000000000/a.svs";
            assert!(!e.owns_public_stream_url(other));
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
