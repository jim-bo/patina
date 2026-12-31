//! Lock files: one row per file of a resolved dataset, as TSV.
//!
//! ```text
//! # patina-lock 1
//! # catalog camelyon16 2016.1
//! # source s3://camelyon-dataset/CAMELYON16/
//! # resolved 2026-12-13T03:10:00Z
//! # checksums md5 from checksums.md5; S3 ETags otherwise
//! key  url  size  checksum  case  slide  role  dataset  stain  licence  action
//! ```
//!
//! The columns are those of a bulk import plan plus `url`, `size`,
//! `checksum` and `licence`, so a lock is the import plan of a public study.
//! `checksum` is `md5:<hex>` or `sha256:<hex>` when the source gives one,
//! or `etag:<value>` for an S3 ETag that is not an MD5 (multipart uploads):
//! such a file is checked by size only until it has been read once.

use std::collections::BTreeMap;

use serde::Serialize;

/// The lock format version.
pub const LOCK_VERSION: u32 = 1;

pub const COLUMNS: [&str; 11] = [
    "key", "url", "size", "checksum", "case", "slide", "role", "dataset", "stain", "licence",
    "action",
];

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// One file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LockRow {
    /// The file's path relative to the dataset's prefix; unique in a lock.
    pub key: String,
    pub url: String,
    pub size: u64,
    /// Bytes kept on disk when only selected files are extracted from a larger
    /// downloaded archive; `0` means the whole download is kept (`size`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub kept: u64,
    pub checksum: String,
    pub case: String,
    pub slide: String,
    pub role: String,
    pub dataset: String,
    pub stain: String,
    pub licence: String,
    pub action: String,
}

impl LockRow {
    /// Bytes this row takes on disk once fetched.
    pub fn disk_size(&self) -> u64 {
        if self.kept > 0 { self.kept } else { self.size }
    }
}

/// A resolved dataset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Lock {
    pub catalog: String,
    pub version: String,
    pub source: String,
    /// When the source was listed, UTC, RFC 3339.
    pub resolved: String,
    /// Where the checksums came from, in words.
    pub checksums: String,
    pub rows: Vec<LockRow>,
}

/// What changed between two locks of the same dataset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Drift {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Same key, different size or checksum.
    pub changed: Vec<String>,
}

impl Drift {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

impl Lock {
    /// The lock as TSV text.
    pub fn to_tsv(&self) -> String {
        let with_kept = self.rows.iter().any(|r| r.kept > 0);
        let mut out = format!(
            "# patina-lock {LOCK_VERSION}\n# catalog {} {}\n# source {}\n# resolved {}\n# checksums {}\n",
            clean(&self.catalog),
            clean(&self.version),
            clean(&self.source),
            clean(&self.resolved),
            clean(&self.checksums)
        );
        out.push_str(&COLUMNS.join("\t"));
        if with_kept {
            out.push_str("\tkept");
        }
        out.push('\n');
        for r in &self.rows {
            let cells = [
                clean(&r.key),
                clean(&r.url),
                r.size.to_string(),
                clean(&r.checksum),
                clean(&r.case),
                clean(&r.slide),
                clean(&r.role),
                clean(&r.dataset),
                clean(&r.stain),
                clean(&r.licence),
                clean(&r.action),
            ];
            out.push_str(&cells.join("\t"));
            if with_kept {
                out.push('\t');
                if r.kept > 0 {
                    out.push_str(&r.kept.to_string());
                }
            }
            out.push('\n');
        }
        out
    }

    /// Read a lock file's text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut meta: BTreeMap<String, String> = BTreeMap::new();
        let mut header: Option<Vec<String>> = None;
        let mut rows = Vec::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(c) = line.strip_prefix('#') {
                let c = c.trim();
                let (k, v) = c.split_once(' ').unwrap_or((c, ""));
                meta.insert(k.to_owned(), v.to_owned());
                continue;
            }
            let cells: Vec<&str> = line.split('\t').collect();
            let Some(h) = &header else {
                header = Some(cells.iter().map(|s| s.to_string()).collect());
                continue;
            };
            let get = |name: &str| -> String {
                h.iter()
                    .position(|c| c == name)
                    .and_then(|i| cells.get(i))
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            };
            let size = get("size")
                .parse()
                .map_err(|_| format!("line {}: size is not a number", n + 1))?;
            let kept = match get("kept").as_str() {
                "" => 0,
                k => k
                    .parse()
                    .map_err(|_| format!("line {}: kept is not a number", n + 1))?,
            };
            rows.push(LockRow {
                key: get("key"),
                url: get("url"),
                size,
                kept,
                checksum: get("checksum"),
                case: get("case"),
                slide: get("slide"),
                role: get("role"),
                dataset: get("dataset"),
                stain: get("stain"),
                licence: get("licence"),
                action: get("action"),
            });
        }
        match meta.get("patina-lock").map(String::as_str) {
            Some(v) if v.trim() == LOCK_VERSION.to_string() => {}
            Some(v) => {
                return Err(format!(
                    "lock file version {v}; this Patina reads {LOCK_VERSION}"
                ));
            }
            None => return Err("not a Patina lock file (no '# patina-lock' line)".into()),
        }
        let h = header.ok_or("lock file has no header row")?;
        for c in ["key", "url", "size"] {
            if !h.iter().any(|x| x == c) {
                return Err(format!("lock file has no {c} column"));
            }
        }
        let (catalog, version) = meta
            .get("catalog")
            .and_then(|v| v.split_once(' '))
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
            .unwrap_or_default();
        Ok(Self {
            catalog,
            version,
            source: meta.get("source").cloned().unwrap_or_default(),
            resolved: meta.get("resolved").cloned().unwrap_or_default(),
            checksums: meta.get("checksums").cloned().unwrap_or_default(),
            rows,
        })
    }

    /// What changed from `older` to this lock.
    pub fn diff(&self, older: &Lock) -> Drift {
        let old: BTreeMap<&str, &LockRow> =
            older.rows.iter().map(|r| (r.key.as_str(), r)).collect();
        let new: BTreeMap<&str, &LockRow> = self.rows.iter().map(|r| (r.key.as_str(), r)).collect();
        let mut d = Drift::default();
        for (k, r) in &new {
            match old.get(k) {
                None => d.added.push(k.to_string()),
                Some(o) if o.size != r.size || o.checksum != r.checksum => {
                    d.changed.push(k.to_string())
                }
                _ => {}
            }
        }
        for k in old.keys() {
            if !new.contains_key(k) {
                d.removed.push(k.to_string());
            }
        }
        d
    }

    /// Find a row by key, or by slide name for slides.
    /// Scans are found by key only: many share a series description.
    pub fn row(&self, key: &str) -> Option<&LockRow> {
        self.rows.iter().find(|r| r.key == key).or_else(|| {
            self.rows
                .iter()
                .find(|r| r.role == "slide" && r.slide == key)
        })
    }

    /// Slide count and total bytes of the slide rows.
    pub fn slide_totals(&self) -> (usize, u64) {
        let s = self.rows.iter().filter(|r| r.role == "slide");
        s.fold((0, 0), |(n, b), r| (n + 1, b + r.size))
    }

    /// Scan (CT, MR or PET series) count and total bytes.
    pub fn scan_totals(&self) -> (usize, u64) {
        let s = self.rows.iter().filter(|r| r.role == "series");
        s.fold((0, 0), |(n, b), r| (n + 1, b + r.size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: &str, size: u64, sum: &str) -> LockRow {
        LockRow {
            key: key.into(),
            url: format!("s3://b/p/{key}"),
            size,
            kept: 0,
            checksum: sum.into(),
            case: "c".into(),
            slide: key.into(),
            role: "slide".into(),
            dataset: String::new(),
            stain: "H&E".into(),
            licence: "CC0-1.0".into(),
            action: "stream".into(),
        }
    }

    fn lock(rows: Vec<LockRow>) -> Lock {
        Lock {
            catalog: "t".into(),
            version: "1".into(),
            source: "s3://b/p/".into(),
            resolved: "2026-12-13T00:00:00Z".into(),
            checksums: "md5 from checksums.md5".into(),
            rows,
        }
    }

    #[test]
    fn round_trips_and_diffs() {
        let a = lock(vec![row("a.tif", 1, "md5:aa"), row("b.tif", 2, "md5:bb")]);
        let text = a.to_tsv();
        assert!(text.starts_with("# patina-lock 1\n"));
        assert!(!text.contains("\tkept\n"));
        let back = Lock::parse(&text).unwrap();
        assert_eq!(back, a);
        assert!(a.diff(&back).is_empty());
        let b = lock(vec![row("b.tif", 3, "md5:bb"), row("c.tif", 1, "md5:cc")]);
        let d = b.diff(&a);
        assert_eq!(d.added, vec!["c.tif"]);
        assert_eq!(d.removed, vec!["a.tif"]);
        assert_eq!(d.changed, vec!["b.tif"]);
        assert_eq!(b.slide_totals(), (2, 4));
        assert!(Lock::parse("key\turl\tsize\n").is_err());
    }

    #[test]
    fn kept_size_round_trips_and_defaults_to_size() {
        let mut r = row("run/", 28_000_000_000, "");
        assert_eq!(r.disk_size(), 28_000_000_000);
        r.kept = 11_250_000_000;
        assert_eq!(r.disk_size(), 11_250_000_000);
        let l = lock(vec![r, row("plain.tif", 500, "")]);
        let text = l.to_tsv();
        assert!(text.contains("\tkept\n"));
        let back = Lock::parse(&text).unwrap();
        assert_eq!(back, l);
        assert_eq!(back.rows[0].disk_size(), 11_250_000_000);
        assert_eq!(back.rows[1].disk_size(), 500);
    }
}
