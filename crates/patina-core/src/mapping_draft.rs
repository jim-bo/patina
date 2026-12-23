//! Drafting a [`Mapping`] for a dataset nobody has mapped yet, and checking
//! it against what the files say.
//!
//! The steps are the same for an agent and a person, in the app, on the web
//! and from the command line: **look** at the channel names the slides have
//! ([`Seen::report`]), start from a **draft** that fills in what the shared
//! marker list and the files settle ([`draft`]), add the rest with a source
//! for every fact, and **check** it ([`review`]). What nobody can support
//! stays a question on its row, and the channel keeps its published name.
//!
//! A draft in a project is kept with the slides it is for ([`Draft`]) and
//! changes nothing on screen until a person approves it. For a public
//! dataset the finished file goes to `catalog/mappings/` in a pull request,
//! and merging that is the approval.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::channels::StainRecord;
use crate::mapping::{Mapping, Panel, marker, marker_id};
use crate::project::{ProjectId, ProjectStore, SlideId};
use crate::{ChannelInfo, Slide};

/// Source of the pair a project's draft is kept under.
pub const SOURCE_DRAFT: &str = "mapping-draft";
/// A project's draft on a slide, as JSON ([`Draft`]).
pub const KEY_DRAFT: &str = "Channel mapping draft";
/// The source every mapping may cite for what the image files record.
pub const FILES: &str = "files";

/// One slide's channels, as its file names them.
#[derive(Debug, Clone, Default)]
pub struct SeenSlide {
    pub slide: String,
    pub channels: Vec<ChannelInfo>,
}

/// The channels of a dataset's slides.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    pub slides: Vec<SeenSlide>,
}

/// A set of channels some slides share.
#[derive(Debug, Clone, PartialEq)]
pub struct SeenPanel {
    pub channels: Vec<String>,
    pub slides: Vec<String>,
}

/// Whether a file gave the channel no name of its own.
pub(crate) fn unnamed(name: &str) -> bool {
    let n = name.trim();
    n.is_empty()
        || n.strip_prefix("Channel ")
            .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()))
}

/// `DAPI3`, `DNA_3`: the nuclear stain of one staining round.
fn nuclear_round(name: &str) -> Option<(&'static str, u32)> {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let n: u32 = name[stem.len()..].parse().ok().filter(|n| *n < 100)?;
    let id = marker_id(stem.trim_end_matches([' ', '_', '-']))?;
    ["dapi", "hoechst", "dna"].contains(&id).then_some((id, n))
}

/// The marker a channel most likely is, and whether its own name says so
/// (otherwise only the file's record of the target does).
pub fn suggest(name: &str, stain: Option<&StainRecord>) -> Option<(&'static str, bool)> {
    marker_id(name)
        .or_else(|| nuclear_round(name).map(|r| r.0))
        .map(|id| (id, true))
        .or_else(|| Some((marker_id(&stain?.target)?, false)))
}

/// Reasons to look twice at a channel before naming it.
fn doubts(name: &str, stain: Option<&StainRecord>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(s) = stain else {
        if suggest(name, None).is_none() {
            out.push("Not in the marker list".into());
        }
        return out;
    };
    if s.catalog.contains('/') || s.maker.contains('/') {
        out.push(format!(
            "The file records several antibodies in this channel: {}",
            antibody(s)
        ));
    }
    match (suggest(name, stain), marker_id(&s.target)) {
        (Some((id, true)), Some(t)) if id != t => out.push(format!(
            "The name reads as {id}, but the file records the target {}",
            s.target
        )),
        (Some((id, false)), _) => out.push(format!(
            "The name does not say {id}; the file's record of the target does"
        )),
        (None, _) if s.target.is_empty() => out.push("Not in the marker list".into()),
        (None, _) => out.push(format!(
            "Not in the marker list; the file records the target {}",
            s.target
        )),
        _ => {}
    }
    out
}

/// `SP35, Abcam ab227709`.
fn antibody(s: &StainRecord) -> String {
    let bought = format!("{} {}", s.maker, s.catalog);
    [s.clone.as_str(), bought.trim()]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// One published name's stain record, and the panels that have it.
type Records<'a> = Vec<(Option<&'a StainRecord>, BTreeSet<usize>)>;

impl Seen {
    /// Slides whose files name none of their channels.
    pub fn unnamed(&self) -> Vec<&str> {
        self.slides
            .iter()
            .filter(|s| s.channels.iter().all(|c| unnamed(&c.name)))
            .map(|s| s.slide.as_str())
            .collect()
    }

    fn named(&self) -> impl Iterator<Item = &SeenSlide> {
        self.slides
            .iter()
            .filter(|s| !s.channels.iter().all(|c| unnamed(&c.name)))
    }

    /// The different sets of channels, most slides first. The order of the
    /// channels does not make another panel.
    pub fn panels(&self) -> Vec<SeenPanel> {
        let mut out: BTreeMap<Vec<&str>, SeenPanel> = BTreeMap::new();
        for s in self.named() {
            let names: Vec<&str> = s.channels.iter().map(|c| c.name.as_str()).collect();
            let mut k = names.clone();
            k.sort_unstable();
            out.entry(k)
                .or_insert_with(|| SeenPanel {
                    channels: names.iter().map(|n| (*n).to_owned()).collect(),
                    slides: Vec::new(),
                })
                .slides
                .push(s.slide.clone());
        }
        let mut out: Vec<SeenPanel> = out.into_values().collect();
        out.sort_by_key(|p| std::cmp::Reverse(p.slides.len()));
        out
    }

    /// The distinct names, in the order the panels have them.
    fn names(panels: &[SeenPanel]) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        panels
            .iter()
            .flat_map(|p| &p.channels)
            .map(String::as_str)
            .filter(|n| seen.insert(*n))
            .collect()
    }

    /// The stain records files give a name. Two spellings of a maker with
    /// the same clone and catalog number are one record.
    fn records<'a>(&'a self, name: &str, panels: &[SeenPanel]) -> Records<'a> {
        let same = |a: Option<&StainRecord>, b: Option<&StainRecord>| match (a, b) {
            (Some(a), Some(b)) => a.clone == b.clone && a.catalog == b.catalog,
            (None, None) => true,
            _ => false,
        };
        let mut out: Records<'a> = Vec::new();
        for s in self.named() {
            let Some(c) = s.channels.iter().find(|c| c.name == name) else {
                continue;
            };
            let Some(p) = panels.iter().position(|p| p.slides.contains(&s.slide)) else {
                continue;
            };
            let r = c.stain.as_deref();
            match out.iter_mut().find(|(o, _)| same(*o, r)) {
                Some((_, on)) => {
                    on.insert(p);
                }
                None => out.push((r, BTreeSet::from([p]))),
            }
        }
        out
    }

    /// Every channel name with how many slides have it, the marker it most
    /// likely is, what the files record about it and what to look at twice.
    pub fn report(&self) -> Value {
        let panels = self.panels();
        let label = |i: usize| format!("Panel {}", i + 1);
        let channels: Vec<Value> = Self::names(&panels)
            .into_iter()
            .map(|n| {
                let on: Vec<usize> = (0..panels.len())
                    .filter(|i| panels[*i].channels.iter().any(|c| c == n))
                    .collect();
                let records = self.records(n, &panels);
                let first = records.iter().find_map(|r| r.0);
                let mut look: Vec<String> = doubts(n, first);
                if on.iter().any(|i| {
                    let same = panels[*i].channels.iter().filter(|c| *c == n);
                    same.count() > 1
                }) {
                    look.push("Two channels of one slide have this name".into());
                }
                let marker = suggest(n, first).map(|(id, by_name)| {
                    json!({"id": id, "from": if by_name { "name" } else { "recorded target" }})
                });
                json!({
                    "name": n,
                    "slides": on.iter().map(|i| panels[*i].slides.len()).sum::<usize>(),
                    "panels": on.iter().map(|i| label(*i)).collect::<Vec<_>>(),
                    "marker": marker,
                    "recorded": records.iter().filter_map(|r| r.0).collect::<Vec<_>>(),
                    "look_at": look,
                })
            })
            .collect();
        json!({
            "slides": self.slides.len(),
            "unnamed_slides": self.unnamed(),
            "panels": panels.iter().enumerate().map(|(i, p)| json!({
                "name": label(i), "channels": p.channels, "slides": p.slides,
            })).collect::<Vec<_>>(),
            "channels": channels,
        })
    }
}

fn quoted(s: &str) -> String {
    toml::Value::String(s.to_owned()).to_string()
}

fn list<S: AsRef<str>>(v: &[S]) -> String {
    let all: Vec<String> = v.iter().map(|s| quoted(s.as_ref())).collect();
    format!("[{}]", all.join(", "))
}

/// A mapping file to start from: a row for every published name, filled in
/// from the shared marker list and from what the files record. Anything
/// else is a question on its row, for the drafter to answer with a source
/// or leave for a person.
pub fn draft(dataset: &str, seen: &Seen) -> String {
    use std::fmt::Write;
    let panels = seen.panels();
    let one = panels.len() < 2;
    let mut s = String::from(
        "# A draft. Fill in what a source supports, cite it on the row, and leave\n\
         # the rest as a question. The format is in docs/reference/mappings.md.\n",
    );
    let mut put = |t: String| {
        s.push_str(&t);
        s.push('\n');
    };
    put(format!("schema = 1\ndataset = {}\n", quoted(dataset)));
    put(format!(
        "[evidence.{FILES}]\ntext = \"The image files' own record of each channel\"\n"
    ));
    let name = |i: usize| format!("Panel {}", i + 1);
    if !one {
        for (i, p) in panels.iter().enumerate() {
            put(format!(
                "[[panels]]\nname = {}\nchannels = {}\nslides = {}\n",
                quoted(&name(i)),
                list(&p.channels),
                list(&p.slides)
            ));
        }
    }
    for n in Seen::names(&panels) {
        let records = seen.records(n, &panels);
        for (r, on) in &records {
            let mut row = format!("[[channels]]\nsource = {}\n", quoted(n));
            if records.len() > 1 {
                let on: Vec<String> = on.iter().map(|i| name(*i)).collect();
                let _ = writeln!(row, "panels = {}", list(&on));
            }
            let found = suggest(n, *r);
            if let Some((id, _)) = found {
                let _ = writeln!(row, "marker = {}", quoted(id));
                if crate::markers::is_nuclear(id) {
                    row.push_str("role = \"nuclear\"\n");
                }
                if let Some((_, k)) = nuclear_round(n).filter(|_| marker_id(n).is_none()) {
                    let l = marker(id).map(|m| m.label.as_str()).unwrap_or(id);
                    let _ = writeln!(row, "label = {}\nnumber = {k}", quoted(&format!("{l} {k}")));
                }
            }
            if let Some(r) = r {
                if !r.clone.is_empty() {
                    let _ = writeln!(row, "clone = {}", quoted(&r.clone));
                }
                let bought = format!("{} {}", r.maker, r.catalog);
                if !bought.trim().is_empty() {
                    let _ = writeln!(row, "antibody = {}", quoted(bought.trim()));
                }
            }
            let ask = doubts(n, *r);
            if !ask.is_empty() {
                let _ = writeln!(row, "question = {}", quoted(&ask.join(". ")));
            }
            let _ = writeln!(row, "evidence = {}", list(&[FILES]));
            put(row);
        }
    }
    s
}

/// A row that waits for a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Waiting {
    pub channel: String,
    pub panels: Vec<String>,
    pub question: String,
}

/// What a check of a draft found.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    /// Mistakes: the draft cannot be approved with one.
    pub problems: Vec<String>,
    /// Rows that wait for a person. Those channels keep their published
    /// names.
    pub waiting: Vec<Waiting>,
    /// Notes the drafter left on rows, for the reviewer to read.
    pub notes: Vec<Waiting>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Check a draft against its own rules and, with `seen`, against the
/// slides: every name covered, panels as the files have them, antibodies as
/// recorded, and no claim that cites only the files for something files do
/// not say.
pub fn review(text: &str, seen: Option<&Seen>) -> Report {
    check(text, seen, false)
}

/// The same for a project's own draft. A panel sheet in a drawer is a
/// source too, so a link is not asked for, panels need not list their
/// slides, and no words of the drafter's may hold a patient detail.
pub fn review_own(text: &str, seen: Option<&Seen>) -> Report {
    check(text, seen, true)
}

fn check(text: &str, seen: Option<&Seen>, own: bool) -> Report {
    let mut out = Report::default();
    let m = match Mapping::read(text) {
        Ok(m) => m,
        Err(e) => {
            out.problems.push(e);
            return out;
        }
    };
    out.problems = m.check();
    if own {
        out.problems.extend(crate::saved_panel::personal_words(&m));
    }
    for (k, e) in &m.evidence {
        if !own && k != FILES && e.url.is_empty() {
            out.problems.push(format!(
                "evidence {k}: a source needs a link people can open"
            ));
        }
    }
    for c in &m.channels {
        let at = |q: &str| Waiting {
            channel: c.source.clone(),
            panels: c.panels.clone(),
            question: q.to_owned(),
        };
        if !c.question.is_empty() {
            out.waiting.push(at(&c.question));
        }
        if !c.note.is_empty() {
            out.notes.push(at(&c.note));
        }
        // A blank channel's name says all there is to say about it.
        let only_files = c.role != "blank" && c.evidence.iter().all(|e| e == FILES);
        for (what, v) in [("purpose", &c.purpose), ("shows", &c.shows)] {
            if !v.is_empty() && only_files {
                out.problems.push(format!(
                    "{}: {what} needs a source; image files do not say it",
                    c.source
                ));
            }
        }
    }
    if let Some(seen) = seen {
        against(&m, seen, own, &mut out);
    }
    out
}

fn against(m: &Mapping, seen: &Seen, own: bool, out: &mut Report) {
    let panels = seen.panels();
    for p in &panels {
        if !m.panels.is_empty() && m.panel_of(&p.channels).is_none() {
            out.problems.push(format!(
                "no panel has the channels of {} ({})",
                p.slides.first().map_or("", String::as_str),
                p.channels.join(", ")
            ));
        }
        let missing = m.uncovered(&p.channels);
        if !missing.is_empty() {
            out.problems
                .push(format!("no row for {}", missing.join(", ")));
        }
        // A panel's slides are the ones that have its channels.
        if let Some(at) = m.panel_of(&p.channels).filter(|_| !own) {
            for s in p.slides.iter().filter(|s| !at.slides.contains(s)) {
                out.problems
                    .push(format!("panel {}: slide {s} is not listed", at.name));
            }
        }
    }
    for s in seen.named() {
        let names: Vec<&str> = s.channels.iter().map(|c| c.name.as_str()).collect();
        if let Some(p) = m.panel_for_slide(&s.slide)
            && m.panel_of(&names) != Some(p)
        {
            out.problems.push(format!(
                "panel {}: slide {} has other channels",
                p.name, s.slide
            ));
        }
        let here = m.panel_of(&names);
        for c in &s.channels {
            let (Some(r), Some(row)) = (&c.stain, m.row(&c.name, here)) else {
                continue;
            };
            if !r.clone.is_empty()
                && row.clone != r.clone
                && row.note.is_empty()
                && row.question.is_empty()
            {
                out.problems.push(format!(
                    "{}: the file records clone {}; copy it, or say in a note why not",
                    c.name, r.clone
                ));
            }
        }
    }
    let mut once = BTreeSet::new();
    out.problems.retain(|p| once.insert(p.clone()));
}

/// Published names beside the proposed ones, for one panel.
fn before_after(m: &Mapping, panel: Option<&Panel>) -> Vec<Value> {
    let names: Vec<&str> = match panel {
        Some(p) => p.channels.iter().map(String::as_str).collect(),
        None => m.channels.iter().map(|c| c.source.as_str()).collect(),
    };
    let shown = m.for_panel(panel).applied();
    names
        .into_iter()
        .map(|n| match (shown.card(n), m.row(n, panel)) {
            (Some(k), _) => {
                let mut v = json!(k);
                v["lines"] = json!(k.lines());
                v
            }
            (None, row) => json!({
                "published": n,
                "label": n,
                "question": row.map_or("No row yet", |r| r.question.as_str()),
            }),
        })
        .collect()
}

/// What a draft would show on slides with these channel names, for the
/// review sheet: every channel, its groups, the sources and what a check
/// found.
pub fn sheet<S: AsRef<str>>(m: &Mapping, names: &[S], report: &Report) -> Value {
    let panel = m.panel_of(names);
    let here = m.for_panel(panel);
    json!({
        "dataset": m.dataset,
        "panel_name": panel.map(|p| p.name.as_str()),
        "panel": here.panel,
        "channels": before_after(m, panel),
        "groups": groups(&here),
        "sources": m.evidence.values().collect::<Vec<_>>(),
        "problems": report.problems,
    })
}

/// A mapping's groups, for a sheet.
pub fn groups(m: &Mapping) -> Value {
    m.views()
        .iter()
        .map(|g| {
            json!({
                "name": g.name,
                "published": g.published,
                "about": g.about,
                "markers": g.channels.iter().map(|c| &c.marker).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// A project's own mapping: a draft until someone approves it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Draft {
    /// The mapping file's text.
    pub text: String,
    /// What people call the panel, once it is approved and saved.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The saved panel it started from, and the channels that panel does not
    /// have, or has with another antibody.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new: Vec<String>,
    /// Who wrote it, and when.
    pub by: String,
    pub at: String,
    /// The person who approved it, and when; empty while it waits.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub approved_by: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub approved_at: String,
    /// The approved mapping it would replace on this slide. It stays in
    /// force, and a saved panel, until this one is approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Box<Draft>>,
}

impl Draft {
    /// The draft kept with a slide, if any.
    pub fn of(slide: &Slide) -> Option<Self> {
        let kv = slide
            .metadata
            .iter()
            .find(|kv| kv.source == SOURCE_DRAFT && kv.key == KEY_DRAFT)?;
        serde_json::from_str(&kv.value).ok()
    }

    /// The mapping approved for the slide: this one, or the one it waits to
    /// replace.
    pub fn in_force(self) -> Option<Self> {
        if self.approved() {
            Some(self)
        } else {
            self.before.and_then(|b| b.in_force())
        }
    }

    pub fn approved(&self) -> bool {
        !self.approved_by.is_empty()
    }

    /// Keep it with the slides it is for. Nothing on screen changes.
    pub async fn save(
        &self,
        store: &dyn ProjectStore,
        p: &ProjectId,
        slides: &[SlideId],
    ) -> crate::Result<()> {
        let json =
            serde_json::to_string(self).map_err(|e| crate::PatinaError::Backend(e.to_string()))?;
        store
            .set_metadata(p, slides, SOURCE_DRAFT, &[(KEY_DRAFT.to_owned(), json)])
            .await
    }

    /// Take a draft off slides.
    pub async fn discard(
        store: &dyn ProjectStore,
        p: &ProjectId,
        slides: &[SlideId],
    ) -> crate::Result<()> {
        store
            .remove_metadata(p, slides, Some(SOURCE_DRAFT), &[KEY_DRAFT.to_owned()])
            .await
            .map(|_| ())
    }
}

/// Whether pairs under this source are written only by Patina's own mapping
/// commands. The approval of clean names is one of them, so an agent that
/// sets key-value pairs may not.
pub fn reserved(source: &str) -> bool {
    [crate::mapping::SOURCE_MAPPING, SOURCE_DRAFT].contains(&source)
}

/// The same for a pair's key.
pub fn reserved_key(key: &str) -> bool {
    [crate::mapping::KEY_MAPPING, KEY_DRAFT]
        .iter()
        .any(|k| k.eq_ignore_ascii_case(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(name: &str, target: &str, clone: &str, maker: &str, catalog: &str) -> ChannelInfo {
        let stain = (!target.is_empty() || !clone.is_empty()).then(|| {
            Box::new(StainRecord {
                target: target.into(),
                clone: clone.into(),
                maker: maker.into(),
                catalog: catalog.into(),
                ..Default::default()
            })
        });
        ChannelInfo {
            name: name.into(),
            stain,
            ..Default::default()
        }
    }

    /// Two panels in the manner of HTAN-OHSU, and a slide without names.
    fn seen() -> Seen {
        let ihc = |maker: &str| {
            vec![
                channel("DAPI1", "", "", "", ""),
                channel("CD4", "CD4", "SP35", maker, "ab227709"),
                channel("CD8-002", "CD8", "C8/144B", "Invitrogen", "MA513473"),
                channel("CD320NKP46", "", "SP7/SP32", "Thermo/Abcam", "MA1/ab6"),
            ]
        };
        let cycif = vec![
            channel("DAPI1", "", "", "", ""),
            channel("DAPI2", "", "", "", ""),
            channel("CD4", "CD4", "", "", ""),
            channel("CK5P", "", "", "", ""),
        ];
        let slide = |slide: &str, channels| SeenSlide {
            slide: slide.into(),
            channels,
        };
        Seen {
            slides: vec![
                slide("a", ihc("Abcam")),
                slide("b", ihc("abcam")),
                slide("c", cycif),
                slide("d", vec![channel("Channel 1", "", "", "", ""); 3]),
            ],
        }
    }

    #[test]
    fn the_report_groups_slides_and_says_what_to_look_at() {
        let r = seen().report();
        assert_eq!(r["slides"], 4);
        assert_eq!(r["unnamed_slides"], json!(["d"]));
        assert_eq!(r["panels"][0]["slides"], json!(["a", "b"]));
        assert_eq!(r["panels"][1]["slides"], json!(["c"]));
        let of = |n: &str| {
            let all = r["channels"].as_array().unwrap();
            all.iter().find(|c| c["name"] == n).unwrap().clone()
        };
        assert_eq!(of("CD4")["marker"], json!({"id": "cd4", "from": "name"}));
        assert_eq!(of("CD4")["slides"], 3);
        assert_eq!(of("CD8-002")["marker"]["from"], "recorded target");
        assert_eq!(of("CD320NKP46")["marker"], Value::Null);
        let look = of("CD320NKP46")["look_at"].to_string();
        assert!(look.contains("several antibodies"), "{look}");
        assert_eq!(of("CK5P")["look_at"], json!(["Not in the marker list"]));
    }

    #[test]
    fn a_draft_fills_in_what_is_known_and_asks_about_the_rest() {
        let seen = seen();
        let text = draft("htan-ohsu@idc-v26", &seen);
        let r = review(&text, Some(&seen));
        assert_eq!(r.problems, Vec::<String>::new(), "{text}");
        let waiting: Vec<&str> = r.waiting.iter().map(|w| w.channel.as_str()).collect();
        assert_eq!(waiting, ["CD8-002", "CD320NKP46", "CK5P"]);
        assert!(Mapping::parse(&text).unwrap_err().contains("still open"));

        // One name, two panels, two antibodies.
        let m = Mapping::read(&text).unwrap();
        let ihc = ["DAPI1", "CD4", "CD8-002", "CD320NKP46"];
        let on_ihc = m.for_names(&ihc).applied();
        assert_eq!(on_ihc.card("CD4").unwrap().clone, "SP35");
        assert!(on_ihc.card("CK5P").is_none());
        assert!(on_ihc.card("CD8-002").is_none(), "an open row waits");
        let cycif = ["DAPI1", "DAPI2", "CK5P", "CD4"];
        let on_cycif = m.for_names(&cycif).applied();
        assert_eq!(on_cycif.card("CD4").unwrap().clone, "");
        assert_eq!(on_cycif.card("DAPI2").unwrap().label, "DAPI 2");
        assert!(!m.knows(&["DAPI1", "CD4"]), "part of a panel is no panel");

        let s = sheet(&m, &ihc, &r);
        assert_eq!(s["channels"][1]["label"], "CD4");
        assert_eq!(s["channels"][3]["label"], "CD320NKP46");
        assert!(
            s["channels"][3]["question"]
                .as_str()
                .unwrap()
                .contains("several")
        );
    }

    #[test]
    fn a_check_refuses_claims_without_a_source() {
        let seen = seen();
        let text = draft("htan-ohsu@idc-v26", &seen);
        let with = |a: &str, b: &str| {
            assert!(text.contains(a), "{a}");
            review(&text.replacen(a, b, 1), Some(&seen))
                .problems
                .join("; ")
        };
        let p = with("clone = \"SP35\"", "clone = \"SP35\"\nshows = \"T cells\"");
        assert!(p.contains("CD4: shows needs a source"), "{p}");
        let p = with("clone = \"SP35\"", "clone = \"SP99\"");
        assert!(p.contains("the file records clone SP35"), "{p}");
        let p = with("clone = \"SP35\"", "clone = \"SP99\"\nnote = \"A slip\"");
        assert_eq!(p, "");
        let p = with("slides = [\"a\", \"b\"]", "slides = [\"a\", \"c\"]");
        assert!(p.contains("slide b is not listed"), "{p}");
        assert!(p.contains("slide c"), "{p}");
        let p = with("source = \"CK5P\"", "source = \"CK5Q\"");
        assert!(p.contains("no row for CK5P"), "{p}");
        let p = with(
            "[evidence.files]",
            "[evidence.x]\ntext = \"A blog\"\n\n[evidence.files]",
        );
        assert!(p.contains("needs a link"), "{p}");
        assert!(!review("schema = ", None).ok());
    }
}
