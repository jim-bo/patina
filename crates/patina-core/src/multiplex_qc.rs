//! Quality checks for whole multiplex slides: the faults they look for, what
//! a lab can set, what they report, and how a lab checks them on its own
//! slides.
//!
//! The pixels are read in `patina-phi`'s `multiplex_qc`; this part has none,
//! so the browser and the server share it. How well the rules do on a public
//! set is in `e2e/mxif-qc-benchmark`. They are a starting point: each lab sets
//! its own version, has its people judge a sample of areas ([`tally`]) and
//! locks what it checked ([`Lock`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::workflow::digest;

/// The version of the rules. A lock made with another one no longer holds.
pub const RULES: &str = "multiplex 2026-12-29b: eight rules on areas of 333 µm, each compared with the rest of its slide";
/// Side of an area, µm.
pub const AREA_UM: f64 = 333.0;
/// Areas a slide offers for judging, half of them flagged where there are
/// enough.
pub const SAMPLE: usize = 40;

/// One fault the rules look for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fault {
    pub key: &'static str,
    /// Its name, which is also the class of its outlines.
    pub name: &'static str,
    /// What the rule measures.
    pub looks_for: &'static str,
    /// It spoils one marker, not the whole area.
    pub one_marker: bool,
    /// It can't be looked for without an autofluorescence channel.
    pub needs_autofluorescence: bool,
    /// How far above the middle of its slide an area must be, for each
    /// [`Strictness`]. Set so that all eight together flag 2, 5 or 10% of the
    /// ordinary areas on the benchmark's `tune` slides.
    pub cuts: [f64; 3],
    pub color: [u8; 3],
}

/// The limits, by strictness, for an area that is dull as a whole against the
/// middle of its slide. In `e2e/mxif-qc-benchmark/wide.py` ordinary areas stay
/// under 0.27, and nearly all with blur drawn over them are above 0.7.
pub const WIDE_BLUR: [f64; 3] = [0.6, 0.45, 0.3];
/// The same for an area far out of focus, by its coarser detail. In
/// `e2e/mxif-qc-benchmark/far.py` ordinary areas stay under 0.4, and nearly all
/// blurred by 4 to 10 µm are above 0.8.
pub const FAR_BLUR: [f64; 3] = [0.7, 0.55, 0.4];

pub const FAULTS: [Fault; 8] = [
    Fault {
        key: "blur",
        name: "Out of focus",
        looks_for: "less fine detail than elsewhere in the area or on the slide",
        one_marker: false,
        needs_autofluorescence: false,
        cuts: [0.394, 0.3035, 0.2692],
        color: [163, 113, 247],
    },
    Fault {
        key: "fold",
        name: "Fold",
        looks_for: "nuclear stain and autofluorescence both brighter than around them",
        one_marker: false,
        needs_autofluorescence: true,
        cuts: [0.7873, 0.6064, 0.5379],
        color: [248, 81, 73],
    },
    Fault {
        key: "debris",
        name: "Debris",
        looks_for: "a place bright in every channel at once",
        one_marker: false,
        needs_autofluorescence: false,
        cuts: [0.1554, 0.1197, 0.1062],
        color: [219, 97, 162],
    },
    Fault {
        key: "glow",
        name: "Glow",
        looks_for: "nuclear stain very bright over tens of µm, wider than a nucleus",
        one_marker: false,
        needs_autofluorescence: false,
        cuts: [0.9736, 0.7499, 0.6652],
        color: [242, 204, 96],
    },
    Fault {
        key: "specks",
        name: "Antibody specks",
        looks_for: "many small bright spots in one marker and no other",
        one_marker: true,
        needs_autofluorescence: false,
        cuts: [2.4404, 1.8796, 1.6674],
        color: [121, 192, 255],
    },
    Fault {
        key: "dim",
        name: "Dim patch",
        looks_for: "all channels but one darker than around it",
        one_marker: false,
        needs_autofluorescence: false,
        cuts: [1.5411, 1.1869, 1.0529],
        color: [110, 118, 129],
    },
    Fault {
        key: "lost",
        name: "Lost tissue",
        looks_for: "autofluorescence down to the level of empty glass",
        one_marker: false,
        needs_autofluorescence: true,
        cuts: [1.91, 1.471, 1.3049],
        color: [240, 136, 62],
    },
    Fault {
        key: "weak-stain",
        name: "Weak stain",
        looks_for: "one marker's background gone while autofluorescence stays",
        one_marker: true,
        needs_autofluorescence: true,
        cuts: [2.4943, 1.9211, 1.7042],
        color: [86, 211, 100],
    },
];

pub fn fault(key: &str) -> Option<&'static Fault> {
    FAULTS.iter().find(|f| f.key == key)
}

/// How easily a fault is called.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Strictness {
    Lenient,
    #[default]
    Standard,
    Strict,
}

impl Strictness {
    pub const ALL: [Strictness; 3] = [Self::Lenient, Self::Standard, Self::Strict];

    pub fn id(self) -> &'static str {
        match self {
            Self::Lenient => "lenient",
            Self::Standard => "standard",
            Self::Strict => "strict",
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|s| s.id() == text.trim())
            .ok_or_else(|| format!("strictness is lenient, standard or strict, not {text:?}"))
    }
}

/// What a lab sets. [`Settings::fingerprint`] covers all of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// The faults that matter, and how strict each is.
    pub faults: BTreeMap<String, Strictness>,
    /// The markers that matter; empty for all of the slide's.
    pub markers: Vec<String>,
    /// Channel names, when Patina can't tell from the slide's.
    pub nuclear: String,
    pub autofluorescence: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            faults: FAULTS
                .iter()
                .map(|f| (f.key.to_owned(), Strictness::Standard))
                .collect(),
            markers: Vec::new(),
            nuclear: String::new(),
            autofluorescence: String::new(),
        }
    }
}

/// The names of the settings in a template, which are also the arguments of
/// the commands.
pub const SETTINGS: [&str; 5] = [
    "faults",
    "strictness",
    "markers",
    "nuclear",
    "autofluorescence",
];

/// A list given as an array or as text with commas.
fn list(v: &Value) -> Result<Vec<String>, String> {
    let raw: Vec<String> = match v {
        Value::Null => Vec::new(),
        Value::String(s) => s.split(',').map(str::to_owned).collect(),
        Value::Array(a) => a
            .iter()
            .map(|x| x.as_str().map(str::to_owned).ok_or("a list of names"))
            .collect::<Result<_, _>>()?,
        _ => return Err(format!("{v} is not a list of names")),
    };
    let mut out: Vec<String> = Vec::new();
    for x in raw {
        let x = x.trim();
        if !x.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(x)) {
            out.push(x.to_owned());
        }
    }
    Ok(out)
}

impl Settings {
    /// From a run's settings or a command's arguments; `get` gives one by its
    /// name in [`SETTINGS`]. `faults` is a list in which `fold: strict` sets
    /// one fault apart from the rest; blank means all of them.
    pub fn read(get: &dyn Fn(&str) -> Value) -> Result<Self, String> {
        let text = |k: &str| match get(k) {
            Value::Null => Ok(String::new()),
            Value::String(s) => Ok(s.trim().to_owned()),
            v => Err(format!("{k} is text, not {v}")),
        };
        let all = match text("strictness")? {
            s if s.is_empty() => Strictness::Standard,
            s => Strictness::parse(&s)?,
        };
        let mut faults = BTreeMap::new();
        for entry in list(&get("faults"))? {
            let (name, how) = match entry.split_once(':') {
                Some((n, s)) => (n.trim().to_owned(), Strictness::parse(s)?),
                None => (entry.clone(), all),
            };
            let f = FAULTS
                .iter()
                .find(|f| f.key.eq_ignore_ascii_case(&name) || f.name.eq_ignore_ascii_case(&name))
                .ok_or_else(|| {
                    let keys: Vec<&str> = FAULTS.iter().map(|f| f.key).collect();
                    format!("no fault {name:?}; use {}", keys.join(", "))
                })?;
            faults.insert(f.key.to_owned(), how);
        }
        if faults.is_empty() {
            faults = FAULTS.iter().map(|f| (f.key.to_owned(), all)).collect();
        }
        Ok(Self {
            faults,
            markers: list(&get("markers"))?,
            nuclear: text("nuclear")?,
            autofluorescence: text("autofluorescence")?,
        })
    }

    pub fn from_value(v: &Value) -> Result<Self, String> {
        Self::read(&|k| v[k].clone())
    }

    /// As [`Settings::from_value`] reads it.
    pub fn to_value(&self) -> Value {
        let faults: Vec<String> = self
            .faults
            .iter()
            .map(|(k, s)| format!("{k}: {}", s.id()))
            .collect();
        json!({
            "faults": faults,
            "markers": self.markers,
            "nuclear": self.nuclear,
            "autofluorescence": self.autofluorescence,
        })
    }

    /// Of a run, from its settings and its template's defaults.
    pub fn of_run(
        t: &crate::workflow::Template,
        wf: &crate::work::Workflow,
    ) -> Result<Self, String> {
        Self::read(&|k| crate::workflow::setting(t, wf, k))
    }

    /// The same for the same rules with the same settings, whatever the
    /// order and case of the names. A change to either gives another one.
    pub fn fingerprint(&self) -> String {
        let markers: BTreeSet<String> = self.markers.iter().map(|m| m.to_lowercase()).collect();
        digest(
            &json!([
                RULES,
                self.faults,
                markers,
                self.nuclear.to_lowercase(),
                self.autofluorescence.to_lowercase()
            ])
            .to_string(),
        )
    }

    /// Whether the lab cares about this marker.
    pub fn cares_for(&self, marker: &str) -> bool {
        self.markers.is_empty() || self.markers.iter().any(|m| m.eq_ignore_ascii_case(marker))
    }

    /// The settings in words, for a report.
    pub fn text(&self) -> Vec<String> {
        let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for f in &FAULTS {
            if let Some(s) = self.faults.get(f.key) {
                by.entry(s.id()).or_default().push(f.name);
            }
        }
        let mut out: Vec<String> = by
            .iter()
            .map(|(s, names)| format!("Looks for ({s}): {}", names.join(", ").to_lowercase()))
            .collect();
        out.push(format!(
            "Markers that matter: {}",
            if self.markers.is_empty() {
                "all".to_owned()
            } else {
                self.markers.join(", ")
            }
        ));
        for (name, v) in [
            ("Nuclear channel", &self.nuclear),
            ("Autofluorescence channel", &self.autofluorescence),
        ] {
            if !v.is_empty() {
                out.push(format!("{name}: {v}"));
            }
        }
        out
    }
}

/// A fault on an area, with the markers it spoils when it is one that spoils
/// single markers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub fault: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<String>,
}

/// An area offered for judging: its top left corner in level-0 pixels, and
/// what the rules said of it, which the person is not told.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Picked {
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<Found>,
}

/// What a run's step keeps of a slide.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    /// [`Settings::fingerprint`] it was made with.
    pub made_with: String,
    pub tissue_mm2: f64,
    /// Areas looked at, and those with a fault.
    pub areas: usize,
    pub flagged: usize,
    /// Side of an area in level-0 pixels.
    pub side: f64,
    /// Areas with each fault.
    pub faults: BTreeMap<String, usize>,
    /// Areas that each marker can be read in.
    pub usable: BTreeMap<String, usize>,
    /// Faults that could not be looked for, and why.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub not_checked: BTreeMap<String, String>,
    /// Areas to judge, in random order.
    #[serde(default)]
    pub sample: Vec<Picked>,
}

fn share(n: usize, of: usize) -> f64 {
    if of == 0 {
        0.0
    } else {
        (n as f64 / of as f64 * 1000.0).round() / 1000.0
    }
}

impl Summary {
    pub fn flagged_share(&self) -> f64 {
        share(self.flagged, self.areas)
    }

    /// The marker with the least usable tissue, and its share.
    pub fn worst(&self) -> Option<(&str, f64)> {
        self.usable
            .iter()
            .min_by_key(|(_, n)| **n)
            .map(|(m, n)| (m.as_str(), share(*n, self.areas)))
    }

    /// The outputs of the workflow step that measured it. Names that begin
    /// with `_` are not shown to people.
    pub fn outputs(&self) -> BTreeMap<String, Value> {
        BTreeMap::from([
            ("tissue_mm2".to_owned(), json!(self.tissue_mm2)),
            ("flagged".to_owned(), json!(self.flagged_share())),
            (
                "least_usable".to_owned(),
                json!(self.worst().map_or(1.0, |w| w.1)),
            ),
            ("areas".to_owned(), json!(self.areas)),
            ("_multiplex_qc".to_owned(), json!(self)),
        ])
    }

    pub fn of_outputs(outputs: &BTreeMap<String, Value>) -> Option<Self> {
        serde_json::from_value(outputs.get("_multiplex_qc")?.clone()).ok()
    }

    /// What was found, in lines for a person.
    pub fn lines(&self) -> Vec<String> {
        let pc = |n: usize| percent(share(n, self.areas));
        let mut out = vec![
            format!("Tissue looked at: {} mm²", round(self.tissue_mm2, 1)),
            format!("Areas flagged: {} of {}", self.flagged, self.areas),
        ];
        for f in &FAULTS {
            if let Some(n) = self.faults.get(f.key).filter(|n| **n > 0) {
                out.push(format!("{}: {} of the areas", f.name, pc(*n)));
            }
        }
        for (m, n) in &self.usable {
            out.push(format!("{m} usable: {} of the areas", pc(*n)));
        }
        for (k, why) in &self.not_checked {
            let name = fault(k).map_or(k.as_str(), |f| f.name);
            out.push(format!("{name}: not looked for, {why}"));
        }
        out
    }

    /// The first `n` areas to judge, half of them flagged if there are
    /// enough, in the sample's own random order.
    pub fn to_judge(&self, n: usize) -> Vec<(usize, &Picked)> {
        let of = |flagged: bool| {
            self.sample
                .iter()
                .enumerate()
                .filter(move |(_, p)| p.found.is_empty() != flagged)
        };
        let bad = of(true).count().min(n / 2);
        let good = of(false).count().min(n - bad);
        let bad = of(true).count().min(n - good);
        let mut out: Vec<_> = of(true).take(bad).chain(of(false).take(good)).collect();
        out.sort_by_key(|(i, _)| *i);
        out
    }
}

fn round(v: f64, places: i32) -> f64 {
    let f = 10f64.powi(places);
    (v * f).round() / f
}

pub fn percent(share: f64) -> String {
    match share {
        s if s > 0.0 && s < 0.01 => "under 1%".to_owned(),
        s if s < 1.0 && s > 0.99 => "over 99%".to_owned(),
        s => format!("{}%", (s * 100.0).round()),
    }
}

/// What a person says of an area.
pub const VERDICTS: [&str; 4] = ["use", "some", "leave-out", "cannot-tell"];

/// A person's word on one area of a slide's sample.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Judged {
    /// Its place in [`Summary::sample`].
    pub area: usize,
    pub verdict: String,
    /// The markers that can't be used, for `some`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<String>,
    /// What is wrong, by a fault's key, when they say.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub why: Vec<String>,
}

/// The answers to a slide's sample, checked: every area asked about has one.
pub fn read_judged(s: &Summary, n: usize, v: &Value) -> Result<Vec<Judged>, String> {
    let given: Vec<Judged> =
        serde_json::from_value(v.clone()).map_err(|e| format!("areas are a list: {e}"))?;
    let ask: Vec<usize> = s.to_judge(n).iter().map(|(i, _)| *i).collect();
    let mut seen = BTreeSet::new();
    for j in &given {
        if !ask.contains(&j.area) {
            return Err(format!("area {} is not one to judge", j.area));
        }
        if !seen.insert(j.area) {
            return Err(format!("area {} is judged twice", j.area));
        }
        if !VERDICTS.contains(&j.verdict.as_str()) {
            return Err(format!("a verdict is one of {}", VERDICTS.join(", ")));
        }
        if j.verdict == "some" && j.markers.is_empty() {
            return Err("say which markers can't be used".into());
        }
        if let Some(m) = j.markers.iter().find(|m| !s.usable.contains_key(*m)) {
            return Err(format!("the slide has no marker {m} to judge"));
        }
        if let Some(w) = j.why.iter().find(|w| fault(w).is_none()) {
            return Err(format!("no fault {w}"));
        }
    }
    if seen.len() < ask.len() {
        return Err(format!(
            "{} of {} areas are still to judge",
            ask.len() - seen.len(),
            ask.len()
        ));
    }
    Ok(given)
}

/// A share with what it is of, and the range in which it would lie on other
/// slides like these, when there are enough slides to say.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Rate {
    pub share: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
}

/// How a run's rules did against its people.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(as = RuleTally))]
pub struct Tally {
    /// Slides judged, of those in the run.
    pub slides: usize,
    pub of_slides: usize,
    /// People who judged them.
    pub people: Vec<String>,
    pub areas: usize,
    pub cannot_tell: usize,
    /// Areas that the rules flagged: how many people judged, and how many of
    /// those they would leave out, wholly or for some markers.
    pub flagged: usize,
    pub flagged_bad: usize,
    /// The same for areas the rules let pass.
    pub passed: usize,
    pub passed_bad: usize,
    /// Of all the tissue areas that people would leave out, the share the
    /// rules flag: worked out from the sample for whole slides.
    pub caught: Rate,
    /// What `caught` would be if one more of the areas that the rules let pass
    /// had been bad, where that costs most: how much hangs on one answer.
    #[serde(default)]
    pub caught_one_worse: Option<f64>,
    /// Of all the areas that people would use, the share the rules flag.
    pub false_alarms: Rate,
    /// For each fault: judged areas the rules flagged for it, and how many of
    /// them people would leave out; then areas people named it on, and how
    /// many of those the rules flagged for that same fault.
    pub faults: BTreeMap<String, [usize; 4]>,
    /// For each marker: judged areas in which people could not use it, and
    /// how many of those the rules had marked as not usable for it.
    pub markers: BTreeMap<String, [usize; 2]>,
}

/// Slides needed before a range is given.
pub const RANGE_SLIDES: usize = 5;

/// One slide's sums: areas flagged and not, then of the judged ones flagged,
/// flagged and bad, passed, passed and bad.
type Sums = [f64; 6];

/// Shares for whole slides from what was judged on a sample of each: each
/// slide's judged areas stand for all of its flagged and unflagged ones.
fn rates(slides: &[&Sums]) -> (Option<f64>, Option<f64>) {
    let (mut bad, mut caught, mut good, mut alarms) = (0.0, 0.0, 0.0, 0.0);
    for s in slides {
        let [nf, np, f, fb, p, pb] = **s;
        if f > 0.0 {
            caught += nf * fb / f;
            alarms += nf * (f - fb) / f;
            bad += nf * fb / f;
            good += nf * (f - fb) / f;
        }
        if p > 0.0 {
            bad += np * pb / p;
            good += np * (p - pb) / p;
        }
    }
    (
        (bad > 0.0).then_some(caught / bad),
        (good > 0.0).then_some(alarms / good),
    )
}

/// How the rules did on the slides that people have judged. A range comes
/// from drawing the slides again and again, because areas of one slide are
/// alike.
pub fn tally(slides: &[(Summary, Vec<Judged>, String)], of_slides: usize) -> Tally {
    let mut t = Tally {
        slides: slides.len(),
        of_slides,
        ..Tally::default()
    };
    let mut people = BTreeSet::new();
    let mut sums: Vec<Sums> = Vec::new();
    for (s, judged, by) in slides {
        people.insert(by.clone());
        let mut x: Sums = [
            s.flagged as f64,
            s.areas.saturating_sub(s.flagged) as f64,
            0.0,
            0.0,
            0.0,
            0.0,
        ];
        for j in judged {
            let Some(p) = s.sample.get(j.area) else {
                continue;
            };
            t.areas += 1;
            if j.verdict == "cannot-tell" {
                t.cannot_tell += 1;
                continue;
            }
            let bad = j.verdict != "use";
            let flagged = !p.found.is_empty();
            if flagged {
                t.flagged += 1;
                t.flagged_bad += usize::from(bad);
                x[2] += 1.0;
                x[3] += f64::from(u8::from(bad));
            } else {
                t.passed += 1;
                t.passed_bad += usize::from(bad);
                x[4] += 1.0;
                x[5] += f64::from(u8::from(bad));
            }
            for f in &p.found {
                let row = t.faults.entry(f.fault.clone()).or_default();
                row[0] += 1;
                row[1] += usize::from(bad);
            }
            if bad {
                for w in &j.why {
                    let row = t.faults.entry(w.clone()).or_default();
                    row[2] += 1;
                    row[3] += usize::from(p.found.iter().any(|f| f.fault == *w));
                }
                for m in s.usable.keys() {
                    if j.verdict == "leave-out" || j.markers.contains(m) {
                        let row = t.markers.entry(m.clone()).or_default();
                        row[0] += 1;
                        row[1] += usize::from(
                            p.found
                                .iter()
                                .any(|f| f.markers.is_empty() || f.markers.contains(m)),
                        );
                    }
                }
            }
        }
        sums.push(x);
    }
    t.people = people.into_iter().collect();
    let all: Vec<&Sums> = sums.iter().collect();
    let (caught, alarms) = rates(&all);
    t.caught.share = caught.map(|v| round(v, 3));
    t.false_alarms.share = alarms.map(|v| round(v, 3));
    t.caught_one_worse = (0..sums.len())
        .filter(|i| sums[*i][5] < sums[*i][4])
        .filter_map(|i| {
            let mut worse = sums.clone();
            worse[i][5] += 1.0;
            rates(&worse.iter().collect::<Vec<_>>()).0
        })
        .min_by(f64::total_cmp)
        .map(|v| round(v, 3));
    if sums.len() >= RANGE_SLIDES {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut draws = (Vec::new(), Vec::new());
        for _ in 0..4000 {
            let pick: Vec<&Sums> = (0..sums.len())
                .map(|_| &sums[(next(&mut seed) % sums.len() as u64) as usize])
                .collect();
            let (c, a) = rates(&pick);
            draws.0.extend(c);
            draws.1.extend(a);
        }
        for (d, r) in [
            (&mut draws.0, &mut t.caught),
            (&mut draws.1, &mut t.false_alarms),
        ] {
            if r.share.is_some() && !d.is_empty() {
                d.sort_by(f64::total_cmp);
                let at = |q: f64| round(d[((d.len() - 1) as f64 * q).round() as usize], 3);
                (r.low, r.high) = (Some(at(0.025)), Some(at(0.975)));
            }
        }
    }
    t
}

/// The next number of a fixed sequence (SplitMix64): the same draws on every
/// computer.
pub fn next(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *seed;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// What a lab asks of the check before it starts, in shares.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Limits {
    pub min_slides: usize,
    pub min_caught: f64,
    pub max_false_alarms: f64,
}

impl Limits {
    /// What still stands between the tally and the limits, in words.
    pub fn unmet(&self, t: &Tally) -> Vec<String> {
        let mut out = Vec::new();
        if t.slides < t.of_slides {
            let n = t.of_slides - t.slides;
            out.push(format!(
                "{n} slide{} still to judge",
                if n == 1 { "" } else { "s" }
            ));
        }
        // Without a range nobody can say how far the shares can be trusted.
        if t.of_slides < RANGE_SLIDES {
            out.push(format!(
                "at least {RANGE_SLIDES} slides, so that the shares can have a range"
            ));
        }
        if t.of_slides < self.min_slides {
            out.push(format!(
                "{} slides in the check; you asked for at least {}",
                t.of_slides, self.min_slides
            ));
        }
        match t.caught.share {
            None if t.slides > 0 => out.push(
                "nobody left an area out, so there is no telling what the checks catch: add slides with faults".into(),
            ),
            Some(c) if c < self.min_caught => out.push(format!(
                "{} of the bad areas caught; you asked for at least {}",
                percent(c),
                percent(self.min_caught)
            )),
            _ => {}
        }
        if let Some(a) = t.false_alarms.share
            && a > self.max_false_alarms
        {
            out.push(format!(
                "{} of the good areas flagged; you asked for at most {}",
                percent(a),
                percent(self.max_false_alarms)
            ));
        }
        out
    }
}

/// A version that a lab checked and a person signed: kept with the check, and
/// with every run set up from it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Lock {
    /// The check it comes from: its project, id and name.
    pub project: String,
    pub workflow: String,
    pub name: String,
    pub by: String,
    pub at: String,
    /// What it is for, in the signer's words ("research only, lung panel").
    pub scope: String,
    pub made_with: String,
    pub limits: Limits,
    pub tally: Tally,
}

/// Whether what a run uses is what the lab checked.
pub fn standing(settings: &Settings, lock: Option<&Lock>) -> (bool, String) {
    match lock {
        None => (
            false,
            "Not checked by your lab. These settings are a starting point".into(),
        ),
        Some(l) if l.made_with != settings.fingerprint() => (
            false,
            format!(
                "Changed since your lab's check \u{201c}{}\u{201d}. Check it again",
                l.name
            ),
        ),
        Some(l) => (
            true,
            format!(
                "Checked by your lab in \u{201c}{}\u{201d}, signed by {} on {}, for {}",
                l.name,
                l.by,
                l.at.get(..10).unwrap_or(&l.at),
                l.scope
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slide(areas: usize, flagged: usize) -> Summary {
        let found = vec![Found {
            fault: "specks".into(),
            markers: vec!["CD8".into()],
        }];
        let sample = (0..20)
            .map(|i| Picked {
                x: i as f64,
                y: 0.0,
                found: if i % 2 == 0 { found.clone() } else { vec![] },
            })
            .collect();
        Summary {
            areas,
            flagged,
            sample,
            usable: BTreeMap::from([("CD8".into(), areas - flagged), ("PD-1".into(), areas)]),
            ..Summary::default()
        }
    }

    fn judge(s: &Summary, bad: &dyn Fn(usize) -> bool) -> Vec<Judged> {
        s.to_judge(10)
            .iter()
            .enumerate()
            .map(|(n, (i, _))| Judged {
                area: *i,
                verdict: if bad(n) { "leave-out" } else { "use" }.into(),
                markers: vec![],
                why: vec![],
            })
            .collect()
    }

    #[test]
    fn settings_are_read_and_a_change_shows() {
        let of = |v: Value| Settings::from_value(&v);
        let plain = of(json!({})).unwrap();
        assert_eq!(plain, Settings::default());
        let s = of(json!({ "faults": "blur, Fold: strict", "strictness": "lenient", "markers": ["CD8", "cd8", "PD-1"] })).unwrap();
        assert_eq!(s.faults["blur"], Strictness::Lenient);
        assert_eq!(s.faults["fold"], Strictness::Strict);
        assert_eq!(s.faults.len(), 2);
        assert!(s.cares_for("pd-1") && !s.cares_for("CK"));
        assert_eq!(of(s.to_value()).unwrap(), s);
        assert_ne!(s.fingerprint(), plain.fingerprint());
        let turned = of(json!({ "faults": "fold: strict, blur: lenient", "markers": "pd-1, cd8" }));
        assert_eq!(turned.unwrap().fingerprint(), s.fingerprint());
        for bad in [
            json!({ "faults": "bubbles" }),
            json!({ "strictness": "very" }),
            json!({ "faults": "blur: very" }),
            json!({ "markers": 3 }),
        ] {
            assert!(of(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_stricter_level_never_flags_less() {
        for f in &FAULTS {
            assert!(f.cuts[0] > f.cuts[1] && f.cuts[1] > f.cuts[2], "{}", f.key);
        }
    }

    #[test]
    fn half_of_the_areas_to_judge_are_flagged_where_there_are_enough() {
        let mut s = slide(100, 10);
        let n = |s: &Summary| {
            let j = s.to_judge(10);
            (
                j.len(),
                j.iter().filter(|(_, p)| !p.found.is_empty()).count(),
            )
        };
        assert_eq!(n(&s), (10, 5));
        s.sample.retain(|p| p.found.is_empty() || p.x < 2.0);
        assert_eq!(n(&s), (10, 1));
        s.sample.iter_mut().for_each(|p| p.found.clear());
        assert_eq!(n(&s), (10, 0));
    }

    #[test]
    fn every_area_needs_a_word() {
        let s = slide(100, 10);
        let all = judge(&s, &|_| false);
        let read = |v: &[Judged]| read_judged(&s, 10, &json!(v));
        assert_eq!(read(&all).unwrap().len(), 10);
        assert!(read(&all[1..]).unwrap_err().contains("1 of 10"));
        let with = |f: &dyn Fn(&mut Judged)| {
            let mut v = all.clone();
            f(&mut v[0]);
            read(&v)
        };
        assert!(with(&|j| j.verdict = "fine".into()).is_err());
        assert!(with(&|j| j.verdict = "some".into()).is_err());
        assert!(with(&|j| j.markers = vec!["CD99".into()]).is_err());
        assert!(with(&|j| j.why = vec!["bubble".into()]).is_err());
        assert!(with(&|j| j.area = 19).is_err());
        assert!(
            with(&|j| {
                j.verdict = "some".into();
                j.markers = vec!["CD8".into()];
            })
            .is_ok()
        );
    }

    #[test]
    fn a_sample_stands_for_its_slide() {
        // 10 of 100 areas are flagged. People leave out all the flagged ones
        // they see and 1 of the 5 others: 10 + 90/5 = 28 bad, 10 of them caught.
        let s = slide(100, 10);
        let ask = s.to_judge(10);
        let first_passed = ask.iter().position(|(_, p)| p.found.is_empty()).unwrap();
        let j = judge(&s, &|n| !ask[n].1.found.is_empty() || n == first_passed);
        let t = tally(&[(s.clone(), j, "ann".into())], 1);
        assert_eq!(
            (t.flagged, t.flagged_bad, t.passed, t.passed_bad),
            (5, 5, 5, 1)
        );
        assert_eq!(t.caught.share, Some(0.357));
        assert_eq!(t.false_alarms.share, Some(0.0));
        // One more: 10 + 90 * 2/5 = 46 bad.
        assert_eq!(t.caught_one_worse, Some(0.217));
        assert_eq!(t.caught.low, None, "one slide gives no range");
        // The rules said that only CD8 was spoilt in the flagged areas.
        assert_eq!(t.markers["CD8"], [6, 5]);
        assert_eq!(t.markers["PD-1"], [6, 0]);
        assert_eq!(t.faults["specks"], [5, 5, 0, 0]);
    }

    #[test]
    fn a_range_needs_slides_and_holds_the_share() {
        let rows: Vec<_> = (0..6)
            .map(|k| {
                let s = slide(100, 10 + k);
                let j = judge(&s, &|n| n < 3 + k % 3);
                (s, j, "ann".to_owned())
            })
            .collect();
        let t = tally(&rows, 6);
        let (c, a) = (&t.caught, &t.false_alarms);
        for r in [c, a] {
            let (s, lo, hi) = (r.share.unwrap(), r.low.unwrap(), r.high.unwrap());
            assert!(lo <= s && s <= hi && lo < hi, "{r:?}");
        }
        assert_eq!(tally(&rows, 6), t, "the same every time");
    }

    #[test]
    fn limits_say_what_is_missing() {
        let limits = Limits {
            min_slides: 6,
            min_caught: 0.8,
            max_false_alarms: 0.1,
        };
        let s = slide(100, 10);
        let none = tally(&[(s.clone(), judge(&s, &|_| false), "ann".into())], 1);
        let said = limits.unmet(&none).join("; ");
        assert!(said.contains("at least 6"), "{said}");
        assert!(said.contains("nobody left an area out"), "{said}");
        let good = Tally {
            slides: 6,
            of_slides: 6,
            caught: Rate {
                share: Some(0.9),
                ..Rate::default()
            },
            false_alarms: Rate {
                share: Some(0.05),
                ..Rate::default()
            },
            ..Tally::default()
        };
        assert_eq!(limits.unmet(&good), Vec::<String>::new());
        let few = Tally {
            slides: 4,
            of_slides: 4,
            ..good
        };
        let said = Limits {
            min_slides: 3,
            ..limits
        }
        .unmet(&few);
        assert!(said.len() == 1 && said[0].contains("a range"), "{said:?}");
    }
}
