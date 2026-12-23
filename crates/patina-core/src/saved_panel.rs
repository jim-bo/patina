//! Private datasets: the clean names a person approved in one project are a
//! saved panel, and the next slides with the same channels start from it.
//!
//! A panel is nothing new on disk. It is an approved [`Draft`], kept with
//! the slides it was approved for, and stays with that project. [`fit`]
//! finds the one that knows a slide's channels best, and [`carry`] writes a
//! draft from it in which only channels it does not know, or that were
//! stained with another antibody, are left to settle.
//!
//! [`Veil`] is what stands between private names and an agent: a channel
//! name that looks like it holds a patient detail reaches it as
//! `withheld-1`, and a draft the agent writes with that word is saved under
//! the real name.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::mapping::Mapping;
use crate::mapping_draft::{self, Draft, Seen};
use crate::{Slide, personal};

/// An approved mapping someone can start from.
#[derive(Debug, Clone)]
pub struct Saved {
    pub draft: Draft,
    pub mapping: Mapping,
    table: toml::Table,
}

impl Saved {
    fn new(draft: Draft) -> Option<Self> {
        Some(Self {
            mapping: Mapping::read(&draft.text).ok()?,
            table: draft.text.parse().ok()?,
            draft,
        })
    }

    pub fn name(&self) -> &str {
        match self.draft.name.as_str() {
            "" => &self.mapping.dataset,
            n => n,
        }
    }

    /// Its row for a channel, on a slide with these channels. A row that
    /// still waits for a person is the panel's too.
    fn row(&self, name: &str, on: &[&str]) -> Option<usize> {
        let m = &self.mapping;
        let rows = &m.channels;
        match m.row(name, m.panel_of(on)) {
            Some(r) => rows.iter().position(|c| std::ptr::eq(c, r)),
            // Another set of channels: only when there is no choice.
            None => {
                let mut all = (0..rows.len()).filter(|i| rows[*i].source == name);
                all.next().filter(|_| all.next().is_none())
            }
        }
    }
}

/// The panels approved on these slides, the latest first.
pub fn saved(slides: &[Slide]) -> Vec<Saved> {
    let mut texts = BTreeSet::new();
    let mut out: Vec<Saved> = slides
        .iter()
        .filter_map(Draft::of)
        .filter_map(Draft::in_force)
        .filter(|d| texts.insert(d.text.clone()))
        .filter_map(Saved::new)
        .collect();
    out.sort_by(|a, b| b.draft.approved_at.cmp(&a.draft.approved_at));
    out
}

/// The saved panel that knows most of a slide's channels, if any knows at
/// least half of them, and three where there are that many. Names a file
/// left out (`Channel 1`) say nothing about the panel.
pub fn fit<'a>(saved: &'a [Saved], channels: &[&str]) -> Option<&'a Saved> {
    let named: Vec<&str> = channels
        .iter()
        .copied()
        .filter(|n| !mapping_draft::unnamed(n))
        .collect();
    let known = |s: &Saved| {
        named
            .iter()
            .filter(|n| s.row(n, channels).is_some())
            .count()
    };
    let mut best = None;
    for s in saved {
        let n = known(s);
        if n > best.map_or(0, |b: (usize, &Saved)| b.0) {
            best = Some((n, s));
        }
    }
    best.filter(|(n, _)| n * 2 >= named.len() && *n >= named.len().min(3))
        .map(|b| b.1)
}

/// A draft for slides like `seen`, started from saved panels.
pub fn carry(dataset: &str, seen: &Seen, saved: &[Saved]) -> Draft {
    let mut out = Draft {
        text: mapping_draft::draft(dataset, seen),
        ..Default::default()
    };
    let Ok(mut t) = out.text.parse::<toml::Table>() else {
        return out;
    };
    let panels = seen.panels();
    let mut evidence = table(t.remove("evidence"));
    let mut used = BTreeSet::new();
    let mut rows = array(t.remove("channels"));
    for row in rows.iter_mut().filter_map(toml::Value::as_table_mut) {
        let name = text(row.get("source"));
        let on = row.get("panels").and_then(|p| p.get(0)).map(|p| {
            // `Panel 2` is the second one seen.
            let n = text(Some(p));
            let k = n.rsplit(' ').next().and_then(|k| k.parse::<usize>().ok());
            k.map_or(0, |k| k - 1)
        });
        let on = on.or_else(|| panels.iter().position(|p| p.channels.contains(&name)));
        let on: Vec<&str> = on
            .and_then(|i| panels.get(i))
            .map(|p| p.channels.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let found = saved
            .iter()
            .enumerate()
            .find_map(|(k, s)| Some((k, s, s.row(&name, &on)?)));
        let Some((k, s, i)) = found else {
            out.new.push(name);
            continue;
        };
        let old = &s.mapping.channels[i];
        let mut kept = table(s.table.get("channels").and_then(|c| c.get(i)).cloned());
        match row.get("panels") {
            Some(p) => kept.insert("panels".into(), p.clone()),
            None => kept.remove("panels"),
        };
        cite(&mut kept, "evidence", s, &mut evidence);
        let clone = text(row.get("clone"));
        if !clone.is_empty() && !old.clone.is_empty() && clone != old.clone && old.note.is_empty() {
            kept.insert(
                "question".into(),
                format!(
                    "The panel {} has clone {}, and this file records {clone}",
                    s.name(),
                    old.clone
                )
                .into(),
            );
            out.new.push(name);
        }
        used.insert(k);
        *row = kept;
    }
    // Groups whose markers are all here, and why the markers were chosen.
    let here: BTreeSet<String> = rows.iter().map(|r| text(r.get("marker"))).collect();
    let mut names = BTreeSet::new();
    let mut groups = Vec::new();
    for s in used.iter().map(|k| &saved[*k]) {
        for g in array(s.table.get("groups").cloned()) {
            let mut g = table(Some(g));
            let all = array(g.get("markers").cloned());
            if all.iter().all(|m| here.contains(&text(Some(m))))
                && names.insert(text(g.get("name")))
            {
                cite(&mut g, "evidence", s, &mut evidence);
                groups.push(toml::Value::Table(g));
            }
        }
    }
    if let (Some(k), [p], true) = (used.first(), panels.as_slice(), out.new.is_empty()) {
        let s = &saved[*k];
        let m = s.mapping.for_names(&p.channels);
        if !m.panel.is_empty() {
            t.insert("panel".into(), m.panel.into());
            let from: Vec<toml::Value> = m.panel_evidence.into_iter().map(Into::into).collect();
            t.insert("panel_evidence".into(), from.into());
            cite(&mut t, "panel_evidence", s, &mut evidence);
        }
    }
    t.insert("channels".into(), rows.into());
    if !groups.is_empty() {
        t.insert("groups".into(), groups.into());
    }
    t.insert("evidence".into(), evidence.into());
    if used.is_empty() {
        // Nothing was carried over, so nothing is new to it.
        out.new.clear();
    }
    if let Some(k) = used.first() {
        out.from = saved[*k].name().to_owned();
        out.name.clone_from(&out.from);
        if let Ok(s) = toml::to_string(&t) {
            out.text = s;
        }
    }
    out
}

fn text(v: Option<&toml::Value>) -> String {
    v.and_then(toml::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn array(v: Option<toml::Value>) -> Vec<toml::Value> {
    match v {
        Some(toml::Value::Array(a)) => a,
        _ => Vec::new(),
    }
}

fn table(v: Option<toml::Value>) -> toml::Table {
    match v {
        Some(toml::Value::Table(t)) => t,
        _ => toml::Table::new(),
    }
}

/// Bring the sources a row cites along. Two panels may use one key for
/// different sources; the second gets another.
fn cite(row: &mut toml::Table, field: &str, s: &Saved, all: &mut toml::Table) {
    let Some(keys) = row.get_mut(field).and_then(toml::Value::as_array_mut) else {
        return;
    };
    for k in keys {
        let was = text(Some(k));
        let Some(e) = s.table.get("evidence").and_then(|e| e.get(&was)) else {
            continue;
        };
        let mut key = was.clone();
        let mut n = 2;
        while was != mapping_draft::FILES && all.get(&key).is_some_and(|o| o != e) {
            key = format!("{was}-{n}");
            n += 1;
        }
        all.entry(key.clone()).or_insert_with(|| e.clone());
        *k = key.into();
    }
}

/// Where a mapping's own words may hold a patient detail. Published names
/// are the file's, so they are left to [`Veil`].
pub fn personal_words(m: &Mapping) -> Vec<String> {
    let mut out = Vec::new();
    let mut found = |at: &str, what: &str, kind: Option<&str>| {
        if let Some(kind) = kind {
            out.push(format!(
                "{at}: {what} looks like it holds {kind}; take it out"
            ));
        }
    };
    found("the mapping", "panel", personal::looks_like(&m.panel));
    for p in &m.panels {
        found("a panel", "name", personal::looks_like(&p.name));
        found("a panel", "about", personal::looks_like(&p.about));
    }
    for g in &m.groups {
        found("a group", "name", personal::looks_like(&g.name));
        found("a group", "about", personal::looks_like(&g.about));
    }
    for c in &m.channels {
        for (what, v) in [
            ("label", &c.label),
            ("dye", &c.dye),
            ("target", &c.target),
            ("purpose", &c.purpose),
            ("shows", &c.shows),
        ] {
            found(&c.source, what, personal::looks_like(v));
        }
        // Notes and questions quote names and catalog numbers.
        for (what, v) in [("note", &c.note), ("question", &c.question)] {
            found(&c.source, what, personal::in_antibody(v));
        }
    }
    out
}

/// Names an agent does not get to read, each with the word it gets instead.
#[derive(Debug, Clone, Default)]
pub struct Veil {
    names: Vec<(String, String)>,
}

impl Veil {
    /// Over the channel names that look like they hold a patient detail.
    pub fn over(seen: &Seen) -> Self {
        let mut names: Vec<(String, String)> = Vec::new();
        for c in seen.slides.iter().flat_map(|s| &s.channels) {
            if personal::in_channel_name(&c.name).is_some()
                && !names.iter().any(|(n, _)| n == &c.name)
            {
                names.push((c.name.clone(), format!("withheld-{}", names.len() + 1)));
            }
        }
        // One name can be part of another.
        names.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        Self { names }
    }

    /// How many names it covers.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// The slides as an agent may see them: names covered, and what the
    /// files record about a stain left out where it looks personal.
    pub fn seen(&self, seen: &Seen) -> Seen {
        let mut out = seen.clone();
        for c in out.slides.iter_mut().flat_map(|s| &mut s.channels) {
            if let Some((_, word)) = self.names.iter().find(|(n, _)| n == &c.name) {
                c.name.clone_from(word);
            }
            if let Some(r) = &mut c.stain {
                for v in [
                    &mut r.target,
                    &mut r.clone,
                    &mut r.maker,
                    &mut r.catalog,
                    &mut r.cycle,
                ] {
                    if personal::in_antibody(v).is_some() {
                        v.clear();
                    }
                }
            }
        }
        out
    }

    /// Any text on its way to an agent.
    pub fn hide(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (name, word) in &self.names {
            let inside = quoted(name);
            out = out.replace(&inside[1..inside.len() - 1], word);
            out = out.replace(name, word);
        }
        out
    }

    /// Every text in an answer on its way to an agent.
    pub fn hide_all(&self, v: &mut Value) {
        match v {
            Value::String(s) => *s = self.hide(s),
            Value::Array(a) => a.iter_mut().for_each(|v| self.hide_all(v)),
            Value::Object(o) => o.values_mut().for_each(|v| self.hide_all(v)),
            _ => {}
        }
    }

    /// A draft an agent wrote, with the real names back.
    pub fn show(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (name, word) in &self.names {
            for q in ['"', '\''] {
                out = out.replace(&format!("{q}{word}{q}"), &quoted(name));
            }
        }
        out
    }
}

/// A TOML string in double quotes, whatever it holds.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out += &format!("\\u{:04X}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Annotation classes with how many shapes have each, for an agent that
/// inspects a slide. A class that looks like it holds a patient detail is
/// only counted; shape names and descriptions are never listed.
pub fn labels<'a>(classes: impl Iterator<Item = Option<&'a str>>) -> Value {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut none, mut withheld) = (0, 0);
    for c in classes {
        match c {
            None => none += 1,
            Some(c) if personal::looks_like(c).is_some() => withheld += 1,
            Some(c) => *count.entry(c).or_default() += 1,
        }
    }
    serde_json::json!({
        "classes": count.iter().map(|(k, n)| serde_json::json!({"name": k, "shapes": n})).collect::<Vec<_>>(),
        "shapes_without_a_class": none,
        "shapes_withheld": withheld,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channels::StainRecord;
    use crate::mapping_draft::SeenSlide;
    use crate::{ChannelInfo, KeyValue};

    fn seen(names: &[&str], clone: &str) -> Seen {
        let channels = names
            .iter()
            .map(|n| ChannelInfo {
                name: (*n).into(),
                stain: (*n == "CD4").then(|| {
                    Box::new(StainRecord {
                        clone: clone.into(),
                        ..Default::default()
                    })
                }),
                ..Default::default()
            })
            .collect();
        Seen {
            slides: vec![SeenSlide {
                slide: "1".into(),
                channels,
            }],
        }
    }

    const PANEL: &str = r#"
schema = 1
dataset = "lung@1"
panel = "The lab's T cell panel"
panel_evidence = ["sheet"]

[evidence.sheet]
text = "Panel sheet, version 3"

[[channels]]
source = "DNA"
marker = "dapi"
role = "nuclear"
evidence = ["sheet"]

[[channels]]
source = "CD4"
marker = "cd4"
clone = "SP35"
shows = "Helper T cells"
evidence = ["sheet"]

[[channels]]
source = "Tum"
marker = "panck"
evidence = ["sheet"]

[[channels]]
source = "XQ7"
question = "Nobody knows"
evidence = ["sheet"]

[[groups]]
name = "T cells"
markers = ["dapi", "cd4"]
colors = ["0000ff", "ffffff"]
evidence = ["sheet"]

[[groups]]
name = "Tumor"
markers = ["dapi", "panck"]
colors = ["0000ff", "ffffff"]
evidence = ["sheet"]
"#;

    fn approved() -> Vec<Saved> {
        let d = Draft {
            text: PANEL.into(),
            name: "Lung T cells".into(),
            approved_by: "someone".into(),
            ..Default::default()
        };
        let slide = Slide {
            metadata: vec![KeyValue {
                source: mapping_draft::SOURCE_DRAFT.into(),
                key: mapping_draft::KEY_DRAFT.into(),
                value: serde_json::to_string(&d).unwrap(),
            }],
            ..Default::default()
        };
        let waiting = Slide::default();
        saved(&[slide.clone(), waiting, slide])
    }

    #[test]
    fn the_next_batch_starts_from_the_saved_panel() {
        let all = approved();
        assert_eq!(all.len(), 1);
        let names = ["DNA", "CD4", "Tum"];
        assert_eq!(fit(&all, &names).unwrap().name(), "Lung T cells");
        assert!(fit(&all, &["CD8", "CD4", "CD3"]).is_none(), "one of three");
        assert!(fit(&all, &["Channel 1", "Channel 2"]).is_none());

        // The same channels: nothing to settle.
        let d = carry("next@1", &seen(&names, "SP35"), &all);
        assert_eq!(d.new, Vec::<String>::new());
        assert_eq!(d.from, "Lung T cells");
        let m = Mapping::read(&d.text).unwrap();
        assert_eq!(m.panel, "The lab's T cell panel");
        assert_eq!(m.channels[1].shows, "Helper T cells");
        assert_eq!(m.groups.len(), 2);
        assert_eq!(mapping_draft::review_own(&d.text, None).problems, [""; 0]);

        // One gone, one new, and one with another antibody.
        let next = seen(&["DNA", "CD4", "CD8", "XQ7"], "4B12");
        let d = carry("next@1", &next, &all);
        assert_eq!(d.new, ["CD4", "CD8"]);
        let m = Mapping::read(&d.text).unwrap();
        assert!(m.channels[1].question.contains("clone SP35"), "{}", d.text);
        assert_eq!(m.channels[2].marker, "cd8");
        assert_eq!(m.channels[3].question, "Nobody knows", "still open");
        let r = mapping_draft::review_own(&d.text, Some(&next));
        assert_eq!(r.problems, [""; 0]);
        assert_eq!(m.groups.len(), 1, "no tumour marker here");
    }

    #[test]
    fn an_agent_never_reads_a_name_with_a_patient_detail() {
        let real = "CD8 \"S24-01234\"";
        let all = seen(&["DNA", real, "CD4"], "lot 2024-03-05");
        let veil = Veil::over(&all);
        assert_eq!(veil.len(), 1);
        let start = mapping_draft::draft("x@1", &veil.seen(&all));
        assert!(start.contains("source = \"withheld-1\""), "{start}");
        assert!(!start.contains("01234") && !start.contains("2024"));

        // Its draft is saved under the real name, and never read back.
        let back = veil.show(&start);
        let m = Mapping::read(&back).unwrap();
        assert_eq!(m.channels[1].source, real);
        assert!(!veil.hide(&back).contains("01234"));
        let mut v = serde_json::json!({"a": [real], "b": format!("no row for {real}")});
        veil.hide_all(&mut v);
        assert_eq!(v["a"][0], "withheld-1");
        assert_eq!(v["b"], "no row for withheld-1");
    }

    #[test]
    fn a_draft_may_not_carry_a_patient_detail_along() {
        let t = PANEL.replace("Helper T cells", "Helper T cells, patient S24-01234");
        let p = mapping_draft::review_own(&t, None).problems;
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains("CD4: shows looks like it holds an accession number"));
        let v = labels([Some("Tumor"), Some("Doe 03/05/2024"), None, Some("Tumor")].into_iter());
        assert_eq!(
            v["classes"][0],
            serde_json::json!({"name": "Tumor", "shapes": 2})
        );
        assert_eq!(v["shapes_withheld"], 1);
    }
}
