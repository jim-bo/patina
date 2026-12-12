//! Import slide metadata from a CSV file, as OMERO's `metadata populate`
//! does for a dataset.
//!
//! One column names the slide (by slide name or by file name); every other
//! column becomes a key-value pair under the source `import:<file name>`.
//! [`plan`] shows which rows match before anything is written, and
//! [`import`] writes them, replacing what an earlier import of a file with
//! the same name wrote.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::project::{ProjectId, ProjectStore, Slide, SlideId, SlideQuery};
use crate::{PatinaError, Result};

/// A parsed CSV file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Csv {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// Parse CSV text: RFC 4180 quoting, a header row, comma, semicolon or tab
/// separators (whichever the header uses most), and a leading BOM.
pub fn parse(text: &str) -> std::result::Result<Csv, String> {
    let text = text.trim_start_matches('\u{feff}');
    let first = text.lines().next().unwrap_or("");
    let sep = [',', '\t', ';']
        .into_iter()
        .max_by_key(|c| first.matches(*c).count())
        .unwrap_or(',');
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        any = true;
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() {
            quoted = true;
        } else if c == sep {
            record.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            record.push(std::mem::take(&mut field));
            records.push(std::mem::take(&mut record));
            any = false;
        } else {
            field.push(c);
        }
    }
    if quoted {
        return Err("a quoted field is never closed".into());
    }
    if any {
        record.push(field);
        records.push(record);
    }
    records.retain(|r| !(r.len() == 1 && r[0].trim().is_empty()));
    let mut it = records.into_iter();
    let headers: Vec<String> = it
        .next()
        .ok_or("the file is empty")?
        .into_iter()
        .map(|h| h.trim().to_owned())
        .collect();
    if headers.len() < 2 {
        return Err("expected a header row with at least two columns".into());
    }
    let rows = it
        .map(|mut r| {
            r.resize(headers.len(), String::new());
            r.into_iter().map(|v| v.trim().to_owned()).collect()
        })
        .collect();
    Ok(Csv { headers, rows })
}

/// How rows are matched to slides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchBy {
    /// The slide's name in the project.
    Name,
    /// The slide file's name, or its full path.
    Path,
}

/// What an import would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// Where the pairs go: `import:<file name>`.
    pub source: String,
    /// The column that names slides.
    pub match_column: String,
    pub match_by: MatchBy,
    /// The keys written: every other column.
    pub keys: Vec<String>,
    /// Matched rows: slide id, slide name and the row's index (from 0,
    /// after the header).
    pub matched: Vec<(SlideId, String, usize)>,
    /// Rows that named no slide in the project, by the value they gave.
    pub unmatched_rows: Vec<String>,
    /// Slides in the project no row named.
    pub unmatched_slides: Vec<String>,
}

fn stem(s: &str) -> &str {
    let base = s
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(s);
    // Strip one extension, and a second for `.ome.tif` and `.ome.zarr`.
    let one = base.rsplit_once('.').map_or(base, |(a, _)| a);
    one.strip_suffix(".ome").unwrap_or(one)
}

fn norm(s: &str) -> String {
    s.trim().to_lowercase()
}

/// Every way a cell can name a slide, normalised, mapped to the slide's
/// index: by name (with and without the extension) or by path (full path,
/// file name, file name without the extension). The first slide wins a
/// clash.
struct Index {
    by_name: HashMap<String, usize>,
    by_path: HashMap<String, usize>,
}

impl Index {
    fn new(slides: &[Slide]) -> Self {
        let mut by_name = HashMap::new();
        let mut by_path = HashMap::new();
        for (i, s) in slides.iter().enumerate() {
            for k in [norm(&s.name), norm(stem(&s.name))] {
                by_name.entry(k).or_insert(i);
            }
            for k in [norm(&s.uri), norm(s.file_name()), norm(stem(s.file_name()))] {
                by_path.entry(k).or_insert(i);
            }
        }
        Self { by_name, by_path }
    }

    /// The slide a cell names, compared without case and with or without
    /// the extension.
    fn find(&self, cell: &str, by: MatchBy) -> Option<usize> {
        let c = norm(cell);
        if c.is_empty() {
            return None;
        }
        let map = match by {
            MatchBy::Name => &self.by_name,
            MatchBy::Path => &self.by_path,
        };
        map.get(&c).or_else(|| map.get(&norm(stem(cell)))).copied()
    }
}

/// Work out what importing `csv` into a project with `slides` would do.
/// `column` picks the column that names slides; without it, the column
/// that matches the most slides is used.
pub fn plan(
    csv: &Csv,
    slides: &[Slide],
    file_name: &str,
    column: Option<&str>,
) -> std::result::Result<Plan, String> {
    let candidates: Vec<usize> = match column {
        Some(c) => vec![
            csv.headers
                .iter()
                .position(|h| h.eq_ignore_ascii_case(c))
                .ok_or_else(|| format!("no column named {c}"))?,
        ],
        None => (0..csv.headers.len()).collect(),
    };
    let index = Index::new(slides);
    let mut best: Option<(usize, MatchBy, usize)> = None;
    for &col in &candidates {
        for by in [MatchBy::Name, MatchBy::Path] {
            let n = csv
                .rows
                .iter()
                .filter(|r| index.find(&r[col], by).is_some())
                .count();
            if best.is_none_or(|(_, _, m)| n > m) {
                best = Some((col, by, n));
            }
        }
    }
    let (col, by, _) = best.ok_or("the file has no columns")?;
    let mut matched = Vec::new();
    let mut unmatched_rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, r) in csv.rows.iter().enumerate() {
        match index.find(&r[col], by).map(|i| &slides[i]) {
            Some(s) => {
                // A later row for the same slide wins.
                if !seen.insert(s.id.clone()) {
                    matched.retain(|(id, _, _): &(SlideId, String, usize)| id != &s.id);
                }
                matched.push((s.id.clone(), s.name.clone(), i));
            }
            None => unmatched_rows.push(r[col].clone()),
        }
    }
    let unmatched_slides = slides
        .iter()
        .filter(|s| !seen.contains(&s.id))
        .map(|s| s.name.clone())
        .collect();
    Ok(Plan {
        source: format!("import:{}", stem_keep_ext(file_name)),
        match_column: csv.headers[col].clone(),
        match_by: by,
        keys: csv
            .headers
            .iter()
            .enumerate()
            .filter(|(i, h)| *i != col && !h.is_empty())
            .map(|(_, h)| h.clone())
            .collect(),
        matched,
        unmatched_rows,
        unmatched_slides,
    })
}

/// The file name without its folders.
fn stem_keep_ext(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The pairs each matched slide gets. Empty cells are left out.
pub fn rows(csv: &Csv, plan: &Plan) -> Vec<(SlideId, Vec<(String, String)>)> {
    let col = csv
        .headers
        .iter()
        .position(|h| *h == plan.match_column)
        .unwrap_or(0);
    plan.matched
        .iter()
        .map(|(id, _, i)| {
            let r = &csv.rows[*i];
            let pairs = csv
                .headers
                .iter()
                .zip(r)
                .enumerate()
                .filter(|(j, (h, v))| *j != col && !h.is_empty() && !v.is_empty())
                .map(|(_, (h, v))| (h.clone(), v.clone()))
                .collect();
            (id.clone(), pairs)
        })
        .collect()
}

/// Plan an import of `text` and, unless `dry_run`, write it to the store,
/// replacing the pairs an earlier import of the same file name wrote.
pub async fn import(
    store: &dyn ProjectStore,
    project: &ProjectId,
    file_name: &str,
    text: &str,
    column: Option<&str>,
    dry_run: bool,
) -> Result<Plan> {
    let csv = parse(text).map_err(PatinaError::Backend)?;
    let slides = store.query_slides(project, &SlideQuery::default()).await?;
    let plan = plan(&csv, &slides, file_name, column).map_err(PatinaError::Backend)?;
    if !dry_run {
        store
            .replace_metadata_source(project, &plan.source, &rows(&csv, &plan))
            .await?;
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slide(id: &str, name: &str, uri: &str) -> Slide {
        Slide {
            id: id.into(),
            name: name.into(),
            uri: uri.into(),
            ..Default::default()
        }
    }

    #[test]
    fn parses_quotes_separators_and_bom() {
        let c = parse("\u{feff}slide;note;age\r\nA;\"x; \"\"y\"\"\";61\nB;;\n").unwrap();
        assert_eq!(c.headers, ["slide", "note", "age"]);
        assert_eq!(c.rows[0], ["A", "x; \"y\"", "61"]);
        assert_eq!(c.rows[1], ["B", "", ""]);
        assert!(parse("a,b\n\"open,1").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn matches_by_the_best_column_with_or_without_extensions() {
        let slides = vec![
            slide("1", "CMU-1", "/data/CMU-1.svs"),
            slide("2", "case 2", "/data/scan_0002.ome.tiff"),
            slide("3", "other", "/data/other.ndpi"),
        ];
        let csv = parse("id,file,grade\n7,CMU-1.svs,2\n8,scan_0002.ome.tiff,3\n9,missing.svs,1\n")
            .unwrap();
        let p = plan(&csv, &slides, "/tmp/clinical.csv", None).unwrap();
        assert_eq!(p.match_column, "file");
        assert_eq!(p.match_by, MatchBy::Path);
        assert_eq!(p.source, "import:clinical.csv");
        assert_eq!(p.keys, ["id", "grade"]);
        assert_eq!(p.matched.len(), 2);
        assert_eq!(p.unmatched_rows, ["missing.svs"]);
        assert_eq!(p.unmatched_slides, ["other"]);
        let r = rows(&csv, &p);
        assert_eq!(
            r[0].1,
            [("id".into(), "7".into()), ("grade".into(), "2".into())]
        );
        assert!(plan(&csv, &slides, "x.csv", Some("nope")).is_err());
    }
}
