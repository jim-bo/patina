//! The shared terms that filters offer, whichever dataset a value is from.
//!
//! Publishers name one organ, stain or group in many ways. The list
//! (`catalog/lists/filters.toml`) says which term each published value is
//! found under. Only filters use the terms: the published value stays on the
//! slide or patient, is what they show, and can itself be filtered by.
//!
//! `scripts/filter_terms.py` follows the same rules for the public site;
//! both are tested on `catalog/lists/filters-examples.json`.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

const TERMS: &str = include_str!("../../../catalog/lists/filters.toml");

/// What a value says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An organ or part of the body.
    Organ,
    Stain,
    /// The group a study puts a slide in.
    Label,
    /// A histologic diagnosis.
    Diagnosis,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    term: String,
    #[serde(default)]
    also: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema: u32,
    organs: Vec<Row>,
    stains: Vec<Row>,
    labels: Vec<Row>,
    diagnoses: Vec<Row>,
}

/// Terms by the key of each value they cover, in the list's order.
type Found = HashMap<String, Vec<&'static str>>;

fn list(kind: Kind) -> &'static Found {
    static ALL: OnceLock<[Found; 4]> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let f: File = toml::from_str(TERMS).expect("the filter list, which a test reads");
        assert_eq!(f.schema, 1, "the filter list's version");
        [f.organs, f.stains, f.labels, f.diagnoses].map(|rows| {
            let mut found = Found::new();
            for r in rows {
                // Read once and kept for good.
                let term: &'static str = r.term.leak();
                for v in std::iter::once(term).chain(r.also.iter().map(String::as_str)) {
                    let terms = found.entry(key(v)).or_default();
                    if !terms.contains(&term) {
                        terms.push(term);
                    }
                }
            }
            found
        })
    });
    &all[kind as usize]
}

/// Small letters and digits, with a plus sign kept (ER+ is not ER-), without
/// a closing "NOS" (not otherwise specified).
fn key(value: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut open = false;
    for c in value.chars() {
        if c.is_alphanumeric() {
            if !open {
                words.push(String::new());
            }
            open = true;
            if let Some(w) = words.last_mut() {
                w.extend(c.to_lowercase());
            }
        } else {
            open = false;
            if c == '+' {
                words.push("+".into());
            }
        }
    }
    if words.len() > 1 && words.last().is_some_and(|w| w == "nos") {
        words.pop();
    }
    words.join(" ")
}

/// The terms the list has for a published value; none for a new word.
pub fn known(kind: Kind, value: &str) -> Vec<String> {
    let mut found: Vec<String> = list(kind)
        .get(&key(value))
        .into_iter()
        .flatten()
        .map(|t| (*t).to_owned())
        .collect();
    if kind != Kind::Stain {
        return found;
    }
    let (method, target) = value.split_once(':').unwrap_or((value, ""));
    let (method, target) = (method.trim(), target.trim());
    if found.is_empty() {
        let counted = target
            .strip_suffix(" markers")
            .or_else(|| target.strip_suffix(" marker"))
            .is_some_and(|n| n.parse::<u32>().is_ok());
        if method.starts_with("Multiplex") && counted {
            found.push(method.to_owned());
        } else if matches!(method, "IHC" | "ISH") && !target.is_empty() {
            found.push(value.to_owned());
        }
    }
    // The method before what it was for.
    let mut out: Vec<String> = Vec::new();
    let methods = found.iter().filter_map(|t| t.split_once(": "));
    for t in methods.map(|(m, _)| m).chain(found.iter().map(|t| &**t)) {
        if !out.iter().any(|x| x == t) {
            out.push(t.to_owned());
        }
    }
    out
}

/// What a filter offers for a published value: its shared terms, or the value
/// itself where the list has none. Nothing for an empty value.
pub fn terms(kind: Kind, value: &str) -> Vec<String> {
    let found = known(kind, value);
    if found.is_empty() && !value.is_empty() {
        return vec![value.to_owned()];
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripts_and_the_app_agree() {
        let examples: Vec<(String, String, Vec<String>)> =
            serde_json::from_str(include_str!("../../../catalog/lists/filters-examples.json"))
                .unwrap();
        for (kind, value, want) in examples {
            let kind = match &*kind {
                "organs" => Kind::Organ,
                "stains" => Kind::Stain,
                "labels" => Kind::Label,
                "diagnoses" => Kind::Diagnosis,
                k => panic!("{k}"),
            };
            assert_eq!(terms(kind, &value), want, "{value}");
        }
    }

    /// A value whose spelling the key already evens out needs no line, and a
    /// term that is another's value would hide it.
    #[test]
    fn the_list_says_each_thing_once() {
        let f: File = toml::from_str(TERMS).unwrap();
        for rows in [f.organs, f.stains, f.labels, f.diagnoses] {
            let mut terms: Vec<String> = Vec::new();
            for r in &rows {
                let k = key(&r.term);
                assert!(!terms.contains(&k), "{} is there twice", r.term);
                terms.push(k.clone());
                let mut seen = vec![k];
                for v in &r.also {
                    let k = key(v);
                    assert!(!seen.contains(&k), "{v} of {} is there twice", r.term);
                    seen.push(k);
                }
            }
            for r in &rows {
                for v in &r.also {
                    assert!(!terms.contains(&key(v)), "{v} is a term of its own");
                }
            }
        }
    }
}
