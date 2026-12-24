//! Choosing slides inside a dataset: each slide's fields (the lock's case,
//! slide, label, stain and size, plus every column of the entry's slide
//! table) and a small query language over them, shared by the dataset
//! page, the `catalog.*` commands and the command line.
//!
//! ```text
//! 01OV007                 a word: in the case, slide, label or stain
//! organ:ovary             a field equals a value (any case)
//! organ:ovary organ:colon one field, several values: either
//! fixative:formalin label:tumor   different fields: both
//! -fixative:formalin      not
//! objective:>=40 mpp:<0.3 numbers compare (> >= < <=)
//! outlines:>0             scans that come with published outlines
//! "organ:lymph node"      quotes keep spaces together
//! ```

use std::collections::BTreeMap;

use crate::{Entry, Lock, LockRow};

/// Table columns that are not shown as fields: the lock already has them,
/// or they identify rather than describe.
const HIDDEN: &[&str] = &[
    "series",
    "case",
    "slide",
    "size",
    "dataset",
    "stain",
    "series_uid",
    "bucket",
];

/// One slide and its fields.
#[derive(Debug, Clone)]
pub struct SlideRow<'a> {
    pub lock: &'a LockRow,
    /// Field name and value, lock fields first.
    pub fields: Vec<(String, String)>,
}

impl SlideRow<'_> {
    pub fn get(&self, field: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == field)
            .map(|(_, v)| v.as_str())
    }
}

/// The dataset's slides with their fields, in lock order.
pub fn slide_rows<'a>(entry: &Entry, lock: &'a Lock) -> Vec<SlideRow<'a>> {
    let table = crate::table::table(entry).ok().flatten();
    let by_key: BTreeMap<String, &Vec<String>> = table
        .as_ref()
        .map(|t| {
            t.rows
                .iter()
                .map(|r| (format!("{}/", t.get(r, "series")), r))
                .collect()
        })
        .unwrap_or_default();
    let outlined = crate::outlines::counts();
    lock.rows
        .iter()
        .filter(|r| matches!(r.role.as_str(), "slide" | "series"))
        .map(|r| {
            let mut fields = vec![
                ("case".to_owned(), r.case.clone()),
                ("slide".to_owned(), r.slide.clone()),
                ("label".to_owned(), r.dataset.clone()),
                ("stain".to_owned(), r.stain.clone()),
                ("size".to_owned(), r.size.to_string()),
            ];
            if let (Some(t), Some(row)) = (&table, by_key.get(&r.key)) {
                for c in &t.columns {
                    if !HIDDEN.contains(&c.as_str()) {
                        fields.push((c.clone(), t.get(row, c).to_owned()));
                    }
                }
            }
            if r.role == "series" {
                let n = outlined.get(r.key.trim_end_matches('/')).unwrap_or(&0);
                fields.push(("outlines".to_owned(), n.to_string()));
            }
            SlideRow { lock: r, fields }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
enum Test {
    Word(String),
    Is(String, String),
    Cmp(String, &'static str, f64),
}

/// A parsed slide query.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SlideQuery {
    /// (negated, test)
    terms: Vec<(bool, Test)>,
}

impl SlideQuery {
    pub fn parse(text: &str) -> Self {
        let mut terms = Vec::new();
        for tok in split_quoted(text) {
            let (neg, t) = match tok.strip_prefix('-') {
                Some(rest) if rest.contains(':') => (true, rest),
                _ => (false, tok.as_str()),
            };
            let test = match t.split_once(':') {
                Some((f, v)) if !f.is_empty() && !v.is_empty() => {
                    let f = f.to_lowercase();
                    let num = ["<=", ">=", "<", ">"]
                        .into_iter()
                        .find_map(|op| v.strip_prefix(op).map(|n| (op, n)))
                        .and_then(|(op, n)| n.trim().parse::<f64>().ok().map(|n| (op, n)));
                    match num {
                        Some((op, n)) => Test::Cmp(f, op, n),
                        None => Test::Is(f, v.to_lowercase()),
                    }
                }
                _ => Test::Word(t.to_lowercase()),
            };
            terms.push((neg, test));
        }
        Self { terms }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    /// Words must all match; `field:value` terms of one field are
    /// alternatives; different fields must all hold; `-` terms must not.
    pub fn matches(&self, row: &SlideRow<'_>) -> bool {
        let mut groups: BTreeMap<&str, bool> = BTreeMap::new();
        for (neg, t) in &self.terms {
            let hit = match t {
                Test::Word(w) => ["case", "slide", "label", "stain"]
                    .iter()
                    .any(|f| row.get(f).is_some_and(|v| v.to_lowercase().contains(w))),
                Test::Is(f, v) => row.get(f).is_some_and(|x| x.to_lowercase() == *v),
                Test::Cmp(f, op, n) => {
                    row.get(f)
                        .and_then(|x| x.parse::<f64>().ok())
                        .is_some_and(|x| match *op {
                            "<" => x < *n,
                            "<=" => x <= *n,
                            ">" => x > *n,
                            _ => x >= *n,
                        })
                }
            };
            match (neg, t) {
                (true, _) if hit => return false,
                (true, _) => {}
                (false, Test::Is(f, _)) => *groups.entry(f.as_str()).or_insert(false) |= hit,
                (false, _) if !hit => return false,
                (false, _) => {}
            }
        }
        groups.values().all(|v| *v)
    }

    /// The same query with `field:value` added, or taken out if it is there.
    pub fn toggle(text: &str, field: &str, value: &str) -> String {
        let term = if value.contains(' ') {
            format!("\"{field}:{value}\"")
        } else {
            format!("{field}:{value}")
        };
        let want = format!("{field}:{value}").to_lowercase();
        let toks = split_quoted(text);
        if toks.iter().any(|t| t.to_lowercase() == want) {
            toks.into_iter()
                .filter(|t| t.to_lowercase() != want)
                .map(|t| {
                    if t.contains(' ') {
                        format!("\"{t}\"")
                    } else {
                        t
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        } else if text.trim().is_empty() {
            term
        } else {
            format!("{} {term}", text.trim())
        }
    }

    /// Whether `field:value` is one of the terms.
    pub fn has(&self, field: &str, value: &str) -> bool {
        let (f, v) = (field.to_lowercase(), value.to_lowercase());
        self.terms
            .iter()
            .any(|(neg, t)| !neg && *t == Test::Is(f.clone(), v.clone()))
    }
}

fn split_quoted(text: &str) -> Vec<String> {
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

/// Fields worth offering as choices: those with 2 to 60 different values
/// among `rows` (or one value left blank on some; 12 for numbers), with counts, most
/// common first. Names, sizes and dimensions are left out.
pub fn slide_facets(rows: &[SlideRow<'_>]) -> Vec<(String, Vec<(String, usize)>)> {
    let mut by: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    let mut order: Vec<&str> = Vec::new();
    for r in rows {
        for (k, v) in &r.fields {
            if ["case", "slide", "size", "width", "height", "images"].contains(&k.as_str()) {
                continue;
            }
            if !by.contains_key(k.as_str()) {
                order.push(k);
            }
            *by.entry(k).or_default().entry(v).or_default() += 1;
        }
    }
    order
        .into_iter()
        .filter_map(|k| {
            let vals = &by[k];
            let named = vals.keys().filter(|v| !v.is_empty()).count();
            let numbers = vals
                .keys()
                .all(|v| v.is_empty() || v.parse::<f64>().is_ok());
            let most = if numbers { 12 } else { 60 };
            let useful = (2..=most).contains(&vals.len()) && named > 0;
            useful.then(|| {
                let mut v: Vec<(String, usize)> = vals
                    .iter()
                    .filter(|(v, _)| !v.is_empty())
                    .map(|(v, n)| ((*v).to_owned(), *n))
                    .collect();
                v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                (k.to_owned(), v)
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(case: &str, label: &str, size: u64) -> LockRow {
        LockRow {
            key: format!("{case}.tif"),
            url: String::new(),
            size,
            checksum: String::new(),
            case: case.into(),
            slide: case.into(),
            role: "slide".into(),
            dataset: label.into(),
            stain: "H&E".into(),
            licence: String::new(),
            action: "stream".into(),
        }
    }

    #[test]
    fn queries_words_fields_numbers_and_not() {
        let lock_rows = [
            row("normal_001", "normal", 10),
            row("tumor_001", "tumor", 30),
        ];
        let rows: Vec<SlideRow> = lock_rows
            .iter()
            .map(|r| SlideRow {
                lock: r,
                fields: vec![
                    ("case".into(), r.case.clone()),
                    ("slide".into(), r.slide.clone()),
                    ("label".into(), r.dataset.clone()),
                    ("stain".into(), r.stain.clone()),
                    ("size".into(), r.size.to_string()),
                    ("organ".into(), "lymph node".into()),
                ],
            })
            .collect();
        let hits = |q: &str| -> Vec<&str> {
            let q = SlideQuery::parse(q);
            rows.iter()
                .filter(|r| q.matches(r))
                .map(|r| r.lock.case.as_str())
                .collect()
        };
        assert_eq!(hits(""), ["normal_001", "tumor_001"]);
        assert_eq!(hits("tumor"), ["tumor_001"]);
        assert_eq!(hits("label:Tumor"), ["tumor_001"]);
        assert_eq!(hits("label:tumor label:normal").len(), 2);
        assert_eq!(hits("-label:tumor"), ["normal_001"]);
        assert_eq!(hits("size:>20"), ["tumor_001"]);
        assert_eq!(hits("size:<=10 label:tumor"), Vec::<&str>::new());
        assert_eq!(hits("\"organ:lymph node\"").len(), 2);
        assert_eq!(hits("organ:breast"), Vec::<&str>::new());
        let f = slide_facets(&rows);
        assert_eq!(f[0].0, "label");
        assert!(
            !f.iter().any(|(k, _)| k == "organ"),
            "one value: not a choice"
        );
        assert_eq!(
            SlideQuery::toggle("x", "organ", "lymph node"),
            "x \"organ:lymph node\""
        );
        assert_eq!(
            SlideQuery::toggle("x \"organ:lymph node\"", "organ", "lymph node"),
            "x"
        );
        assert!(SlideQuery::parse("label:tumor").has("label", "Tumor"));
    }

    #[test]
    fn idc_rows_carry_their_table() {
        let e = crate::builtin()
            .into_iter()
            .find(|e| e.id == "cptac-ov")
            .unwrap();
        let lock = crate::table::resolve_table(&e).unwrap();
        let rows = slide_rows(&e, &lock);
        assert_eq!(rows.len(), 222);
        assert_eq!(rows[0].get("organ"), Some("ovary"));
        assert!(rows[0].get("objective").is_some());
        let q = SlideQuery::parse("case:01OV007");
        assert!(rows.iter().filter(|r| q.matches(r)).count() >= 1);
    }
}
