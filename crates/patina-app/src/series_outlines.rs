//! Outlines a scan comes with: masks (DICOM Segmentation) and radiotherapy
//! contours (RT Structure Set), on each slice of the scan they were drawn on.
//! "Mask" below means either. Some are stored with the scan, in its folder or
//! its project's DICOM archive; others are published apart from it.
//! They are read where they are, shown as they are, and kept apart
//! from the marks a person or an agent makes in Patina
//! ([`crate::series_marks`]). Patina measures nothing in them.
//!
//! Those that Patina drew itself (Outline anatomy) are masks too, listed
//! first and with their volumes.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use patina_api::{Value, json};
use patina_radiology::seg::told_apart;
use patina_radiology::seg::{Loop, Placed, Structure};
use patina_radiology::{IdcSource, Published, Series, Stored, anatomy};

use crate::series::Source;
use crate::series_names::Name;

/// Most masks shown at once: a chest CT of LIDC-IDRI has up to 49, one for
/// each nodule and reader.
const MOST: usize = 100;

/// A file stored with the scan with more structures than this is listed folded.
const FOLDED: usize = 8;

/// Colours for structures, told apart on grey and by colour-blind readers.
/// None is purple, which says an agent made it.
const COLORS: [Color32; 12] = [
    Color32::from_rgb(255, 209, 102),
    Color32::from_rgb(255, 107, 95),
    Color32::from_rgb(76, 201, 240),
    Color32::from_rgb(130, 220, 130),
    Color32::from_rgb(255, 160, 210),
    Color32::from_rgb(255, 150, 60),
    Color32::from_rgb(40, 180, 160),
    Color32::from_rgb(225, 225, 225),
    Color32::from_rgb(175, 135, 255),
    Color32::from_rgb(205, 235, 50),
    Color32::from_rgb(95, 140, 255),
    Color32::from_rgb(205, 155, 115),
];

type Read = Result<Published, String>;
type Slot = Arc<Mutex<Option<Read>>>;
/// Edges by slice and structure.
type Traced = Mutex<HashMap<(usize, u16), Arc<Vec<Loop>>>>;

enum State {
    /// Only software made it, and nobody has asked for it yet. The browser's
    /// own list waits instead.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Waiting,
    Loading(Slot),
    Ready {
        mask: Box<Placed>,
        series: String,
        /// Traced when first shown.
        traced: Traced,
    },
    Failed(String),
    /// Stored with the scan, but drawn on one that isn't open.
    Elsewhere,
}

/// What the catalog says about a mask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    /// The set it is from.
    pub set: String,
    /// How it was made, its licence and what to know about it, as sentences.
    pub words: String,
    pub link: String,
}

/// A mask the catalog lists for a scan.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct Listed {
    pub source: String,
    pub about: About,
    /// What it outlines, if only software made it: nobody drew or corrected
    /// it, so it is read when asked for.
    pub software: Option<String>,
}

struct Mask {
    source: String,
    about: Option<About>,
    /// See [`Listed::software`].
    software: Option<String>,
    /// Its place in the list of all that is published for the scan, for those
    /// only software made: turning one on changes no other's colour.
    place: usize,
    /// A list has it down for this scan ([`Published::place_listed`]).
    listed: bool,
    /// Its title, if it is stored with the scan.
    stored: Option<String>,
    /// Patina drew it here and keeps it in this file.
    kept: bool,
    state: State,
    hidden: BTreeSet<u16>,
}

impl Mask {
    /// Whether only software made structure `n`: as the catalog says, or the
    /// file where no list speaks of it.
    fn by_software(&self, mask: &Placed, n: u16) -> bool {
        let says = |s: &Structure| s.number == n && s.made == "AUTOMATIC";
        self.software.is_some() || !self.listed && mask.structures().iter().any(says)
    }

    fn by_patina(&self) -> bool {
        matches!(&self.state, State::Ready { mask, .. } if mask.by_patina())
    }
}

/// The masks shown on the open scan.
#[derive(Default)]
pub struct Outlines {
    /// Those stored with the scan come first.
    list: Vec<Mask>,
    /// Where the scan and what is stored with it come from.
    scan: Option<Source>,
    /// How many of those stored with it are too many to show.
    pub left_out: usize,
}

/// Read a mask stored with the scan without holding up the window.
fn load_stored(scan: &Source, key: &str, ctx: &egui::Context) -> Slot {
    let slot = Slot::default();
    let (out, ctx) = (slot.clone(), ctx.clone());
    let (scan, key) = (scan.clone(), key.to_owned());
    let read = async move {
        let r = scan.outline(&key).await;
        let r = r.and_then(|bytes| Published::read(&bytes));
        if let Ok(mut s) = out.lock() {
            *s = Some(r.map_err(|e| e.to_string()));
        }
        ctx.request_repaint();
    };
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(read);
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || pollster::block_on(read));
    slot
}

/// Fetch and read a mask without holding up the window.
fn load(source: &str, ctx: &egui::Context) -> Result<Slot, String> {
    let slot = Slot::default();
    let out = slot.clone();
    let ctx = ctx.clone();
    if let Some(idc) = IdcSource::named(source) {
        let read = async move {
            let r = match idc.file().await {
                Ok(bytes) => Published::read(&bytes),
                Err(e) => Err(e),
            };
            if let Ok(mut s) = out.lock() {
                *s = Some(r.map_err(|e| e.to_string()));
            }
            ctx.request_repaint();
        };
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(read);
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || pollster::block_on(read));
        return Ok(slot);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let path = source.to_owned();
        std::thread::spawn(move || {
            let r = std::fs::read(&path)
                .map_err(|e| format!("{path}: {e}"))
                .and_then(|b| Published::read(&b).map_err(|e| e.to_string()));
            if let Ok(mut s) = out.lock() {
                *s = Some(r);
            }
            ctx.request_repaint();
        });
        Ok(slot)
    }
    #[cfg(target_arch = "wasm32")]
    Err(format!(
        "the browser reads outlines from the Imaging Data Commons only (idc:<CRDC series UUID>), not {source}"
    ))
}

impl Outlines {
    /// The masks stored with the scan being opened.
    pub fn stored(scan: &Source, found: Vec<Stored>, ctx: &egui::Context) -> Self {
        let left_out = found.len().saturating_sub(MOST);
        let list = found.into_iter().take(MOST).map(|s| Mask {
            state: State::Loading(load_stored(scan, &s.key, ctx)),
            source: s.key,
            about: None,
            software: None,
            place: 0,
            listed: false,
            stored: Some(s.title),
            kept: false,
            hidden: BTreeSet::new(),
        });
        Self {
            list: list.collect(),
            scan: Some(scan.clone()),
            left_out,
        }
    }

    /// Show the masks at `args.sources`, keeping those already here and those
    /// stored with the scan.
    pub fn open(&mut self, args: &Value, ctx: &egui::Context) -> Result<(), String> {
        let sources: Vec<String> =
            serde_json::from_value(args["sources"].clone()).map_err(|e| format!("sources: {e}"))?;
        if sources.len() > MOST {
            return Err(format!("at most {MOST} masks show at once"));
        }
        let listed = args["listed"].as_bool() == Some(true);
        let software: Vec<(String, String)> = match &args["software"] {
            Value::Null => Vec::new(),
            v => serde_json::from_value(v.clone()).map_err(|e| format!("software: {e}"))?,
        };
        let people = sources
            .iter()
            .filter(|s| !software.iter().any(|(x, _)| x == *s));
        let people = people.count();
        let mut list: Vec<Mask> = Vec::new();
        for source in sources {
            if self
                .list
                .iter()
                .any(|m| m.stored.is_some() && m.source == source)
            {
                continue;
            }
            if list.iter().any(|m: &Mask| m.source == source) {
                continue;
            }
            // One that failed is tried again.
            let here = self
                .list
                .iter()
                .position(|m| m.source == source && !matches!(m.state, State::Failed(_)));
            list.push(match here {
                Some(i) => self.list.swap_remove(i),
                None => Mask {
                    state: State::Loading(load(&source, ctx)?),
                    source,
                    about: None,
                    software: None,
                    place: 0,
                    listed,
                    stored: None,
                    kept: false,
                    hidden: BTreeSet::new(),
                },
            });
        }
        for m in &mut list {
            if let Some(k) = software.iter().position(|(s, _)| *s == m.source) {
                m.software = Some(software[k].1.clone());
                m.place = people + k;
            }
        }
        self.list.retain(|m| m.stored.is_some());
        self.again(ctx);
        self.list.extend(list);
        Ok(())
    }

    /// Show the masks the catalog lists for the scan just opened, but for
    /// those only software made: it often outlines everything in the body,
    /// which buries the scan. (The browser does the same in its own list.)
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_published(
        &mut self,
        masks: Vec<Listed>,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let (software, people): (Vec<_>, Vec<_>) =
            masks.into_iter().partition(|m| m.software.is_some());
        let sources: Vec<&String> = people.iter().map(|m| &m.source).take(MOST).collect();
        self.open(&json!({ "sources": sources, "listed": true }), ctx)?;
        for m in &mut self.list {
            let listed = people.iter().find(|l| l.source == m.source);
            m.about = listed.map(|l| l.about.clone());
        }
        let first = people.len();
        self.list
            .extend(software.into_iter().enumerate().map(|(k, l)| Mask {
                source: l.source,
                about: Some(l.about),
                software: l.software,
                place: first + k,
                listed: true,
                stored: None,
                kept: false,
                state: State::Waiting,
                hidden: BTreeSet::new(),
            }));
        Ok(())
    }

    /// Read again those that failed.
    pub fn again(&mut self, ctx: &egui::Context) {
        for m in &mut self.list {
            if !matches!(m.state, State::Failed(_)) {
                continue;
            }
            let slot = match (&m.stored, &self.scan) {
                (Some(_), Some(scan)) if !m.kept => Ok(load_stored(scan, &m.source, ctx)),
                _ => load(&m.source, ctx),
            };
            if let Ok(slot) = slot {
                m.state = State::Loading(slot);
            }
        }
    }

    /// Show the outlines that Patina drew on a series and keeps in `file`, as
    /// they are now, or take them off if there is none.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn keep(&mut self, file: &std::path::Path, ctx: &egui::Context) {
        let source = file.to_string_lossy().into_owned();
        self.list.retain(|m| !m.kept || m.source != source);
        if !file.exists() {
            return;
        }
        if let Ok(slot) = load(&source, ctx) {
            self.list.push(Mask {
                state: State::Loading(slot),
                source,
                about: None,
                software: None,
                place: 0,
                listed: false,
                stored: Some(String::new()),
                kept: true,
                hidden: BTreeSet::new(),
            });
        }
    }

    /// The outlines that Patina keeps are still being read.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn reading_kept(&self) -> bool {
        let mut kept = self.list.iter().filter(|m| m.kept);
        kept.any(|m| matches!(m.state, State::Loading(_)))
    }

    /// The anatomy on `on` in the file Patina keeps for it, and the model
    /// that drew it.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn anatomy(&self, on: &Series) -> Option<(String, Vec<Part>)> {
        self.list.iter().filter(|m| m.kept).find_map(|m| {
            let State::Ready { mask, series, .. } = &m.state else {
                return None;
            };
            let model = mask.structures().first()?.program.clone();
            (*series == on.series_instance_uid).then(|| (model, parts(mask)))
        })
    }

    /// What can be measured on a series: each file of outlines, by where it
    /// is and what it is called.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn measurable<'a>(
        &'a self,
        on: &'a Series,
    ) -> impl Iterator<Item = (&'a str, String, &'a Placed)> {
        self.list.iter().filter_map(|m| {
            let State::Ready { mask, series, .. } = &m.state else {
                return None;
            };
            let title = match (m.by_patina(), &m.about, mask.description()) {
                (true, ..) => "Anatomy outlined by a model".to_owned(),
                (_, Some(a), "") => a.set.clone(),
                (_, None, "") => "Untitled outlines".to_owned(),
                (_, _, d) => d.to_owned(),
            };
            (*series == on.series_instance_uid).then_some((&*m.source, title, &**mask))
        })
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Put the masks that have been read on whichever of `all` they are of.
    pub fn arrived(&mut self, all: &[Arc<Series>]) {
        for m in &mut self.list {
            let State::Loading(slot) = &m.state else {
                continue;
            };
            let Some(read) = slot.lock().ok().and_then(|mut s| s.take()) else {
                continue;
            };
            if m.stored.is_some()
                && let Ok(seg) = &read
                && !all.iter().any(|s| s.series_instance_uid == seg.series())
            {
                m.state = State::Elsewhere;
                continue;
            }
            let placed = read.and_then(|seg| {
                let s = all
                    .iter()
                    .find(|s| s.series_instance_uid == seg.series())
                    .or(all.first())
                    .ok_or("no scan is open")?;
                let put = if m.listed {
                    seg.place_listed(s)
                } else {
                    seg.place(s)
                };
                let mask = put.map_err(|e| e.to_string())?;
                Ok((Box::new(mask), s.series_instance_uid.clone()))
            });
            // Software often outlines everything in the body, which buries the
            // scan: what it made waits to be asked for.
            if let (Some(_), Ok((mask, _))) = (&m.stored, &placed) {
                let by_software = mask.structures().iter().filter(|s| s.made == "AUTOMATIC");
                m.hidden = by_software.map(|s| s.number).collect();
            }
            m.state = match placed {
                Ok((mask, series)) => State::Ready {
                    mask,
                    series,
                    traced: Mutex::default(),
                },
                Err(e) => {
                    // What shows it says this already.
                    let why = e.strip_prefix("These outlines can't be shown: ");
                    State::Failed(why.unwrap_or(&e).to_owned())
                }
            };
        }
    }

    /// Show, hide or find a structure; gives the series and slice to go to.
    /// Showing a file that waits to be asked for reads it.
    pub fn structure(
        &mut self,
        args: &Value,
        ctx: &egui::Context,
    ) -> Result<Option<(String, usize)>, String> {
        let source = args["source"].as_str().ok_or("give source")?;
        let m = self
            .list
            .iter_mut()
            .find(|m| m.source == source)
            .ok_or_else(|| format!("no outlines from {source} are shown"))?;
        if matches!(m.state, State::Waiting) {
            if args["on"].as_bool() == Some(true) {
                m.state = State::Loading(load(source, ctx)?);
                return Ok(None);
            }
            return Err("these outlines are not shown: show them with on: true, for all of the file's structures".into());
        }
        let State::Ready { mask, series, .. } = &m.state else {
            return Err("these outlines have not loaded".into());
        };
        let all: Vec<u16> = mask.structures().iter().map(|s| s.number).collect();
        let which = match (&args["number"], &args["numbers"]) {
            (Value::Null, Value::Null) => all.clone(),
            (Value::Null, some) => {
                serde_json::from_value(some.clone()).map_err(|e| format!("numbers: {e}"))?
            }
            (one, _) => vec![one.as_u64().and_then(|n| n.try_into().ok()).unwrap_or(0)],
        };
        if let Some(n) = which.iter().find(|n| !all.contains(n)) {
            return Err(format!("there is no structure {n} in {source}"));
        }
        let go = args["go"].as_bool() == Some(true);
        let slice = if go {
            let k = which.iter().find_map(|n| mask.best_slice(*n));
            let k = k.ok_or("that structure is on no slice of this scan")?;
            Some((series.clone(), k))
        } else {
            None
        };
        if go || args["on"].as_bool() == Some(true) {
            m.hidden.retain(|n| !which.contains(n));
        } else if args["on"].as_bool() == Some(false) {
            m.hidden.extend(which);
        }
        Ok(slice)
    }

    pub fn json(&self, on: &Series) -> Value {
        let mut colors = Colors::default();
        let names = names(&self.list);
        let mut each = |(m, names): (&Mask, &Vec<String>)| match &m.state {
            State::Waiting => json!({ "source": m.source, "stored": false, "status": "waiting" }),
            State::Loading(_) => {
                json!({ "source": m.source, "stored": m.stored.is_some(), "status": "loading" })
            }
            State::Failed(e) => json!({
                "source": m.source,
                "stored": m.stored.is_some(),
                // Nothing in it is an answer, not a failure.
                "status": if e.ends_with("it is empty") { "empty" } else { "failed" },
                "title": m.stored,
                "error": e,
            }),
            State::Elsewhere => {
                json!({ "source": m.source, "stored": true, "status": "elsewhere" })
            }
            State::Ready { mask, series, .. } => json!({
                "source": m.source,
                "stored": m.stored.is_some(),
                "status": "ready",
                "title": mask.description(),
                "how": how(mask.structures()),
                "here": *series == on.series_instance_uid,
                // Places in the mask that no slice of the scan shows.
                "off_slices": mask.unplaced,
                "by_patina": mask.by_patina(),
                "structures": mask.structures().iter().zip(names).enumerate().map(|(i, (s, name))| {
                    let c = colors.next(m, mask, i);
                    let mut slices = mask.slices(s.number);
                    let first = slices.next();
                    let mut out = json!({
                        "number": s.number,
                        "name": name,
                        "made": s.made.to_lowercase(),
                        "program": s.program,
                        "color": format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b()),
                        "on": !m.hidden.contains(&s.number),
                        "slices": first.map(|a| [a, slices.last().unwrap_or(a)]),
                        "best": mask.best_slice(s.number),
                    });
                    if mask.by_patina() {
                        out["volume_ml"] = mask.volume_ml(s.number).into();
                        out["reaches_end_of_scan"] = mask.cut_off(s.number).into();
                    }
                    out
                }).collect::<Vec<_>>(),
            }),
        };
        let list = self.list.iter().zip(&names).map(|m| {
            let mut out = each(m);
            if let Some(a) = &m.0.about {
                out["set"] = a.set.as_str().into();
                out["about"] = a.words.as_str().into();
            }
            if let Some(what) = &m.0.software {
                out["only_software"] = true.into();
                out["title"] = what.as_str().into();
            }
            out
        });
        list.collect()
    }

    /// Each structure shown on `s`, with its colour.
    fn shown<'a>(&'a self, s: &Series) -> Vec<(&'a Mask, u16, String, Color32)> {
        let mut out = Vec::new();
        let mut colors = Colors::default();
        for (m, names) in self.list.iter().zip(names(&self.list)) {
            let State::Ready { mask, series, .. } = &m.state else {
                continue;
            };
            for (i, (x, name)) in mask.structures().iter().zip(names).enumerate() {
                let c = colors.next(m, mask, i);
                if *series == s.series_instance_uid && !m.hidden.contains(&x.number) {
                    out.push((m, x.number, name, c));
                }
            }
        }
        out
    }

    /// The slices each structure shown is on, with its colour.
    pub fn slices(&self, s: &Series) -> Vec<(Vec<usize>, Color32)> {
        self.shown(s)
            .into_iter()
            .filter_map(|(m, n, _, c)| match &m.state {
                State::Ready { mask, .. } => Some((mask.slices(n).collect(), c)),
                _ => None,
            })
            .collect()
    }

    /// Draw the outlines, and give back their names to write over them.
    pub fn paint(&self, painter: &egui::Painter, s: &Series, slice: usize, img: Rect) -> Vec<Name> {
        let size = Vec2::new(s.cols as f32, s.rows as f32);
        let screen = |[x, y]: [f64; 2]| img.min + Vec2::new(x as f32, y as f32) / size * img.size();
        let mut named = Vec::new();
        for (m, n, name, color) in self.shown(s) {
            let State::Ready { mask, traced, .. } = &m.state else {
                continue;
            };
            let Ok(mut traced) = traced.lock() else {
                continue;
            };
            let loops = traced
                .entry((slice, n))
                .or_insert_with(|| Arc::new(mask.outlines(slice, n)))
                .clone();
            drop(traced);
            let by_software = m.by_software(mask, n);
            let mut most = Rect::NOTHING;
            // A place marked with a point or a short line, not outlined.
            let marks = loops.iter().all(|l| l.len() < 3);
            for l in loops.iter() {
                let pts: Vec<Pos2> = l.iter().map(|p| screen(*p)).collect();
                if let [at] = pts[..] {
                    most = Rect::from_center_size(at, Vec2::splat(12.0));
                    for (w, c) in [(3.5, Color32::from_black_alpha(130)), (1.75, color)] {
                        painter.circle_stroke(at, 5.0, Stroke::new(w, c));
                    }
                    continue;
                }
                let r = Rect::from_points(&pts);
                if r.size().length() > most.size().length() || !most.is_positive() {
                    most = r;
                }
                for (w, c) in [(3.5, Color32::from_black_alpha(130)), (1.75, color)] {
                    if by_software {
                        dashed(painter, &pts, Stroke::new(w, c));
                    } else {
                        crate::annotate::outline(painter, &pts, pts.len() > 2, Stroke::new(w, c));
                    }
                }
            }
            // Its name by its largest piece, where there is room for it.
            if !loops.is_empty() && (marks || most.is_positive() && most.size().length() > 40.0) {
                named.push(Name {
                    of: most,
                    text: if by_software {
                        format!("{name} (software)")
                    } else {
                        name
                    },
                    color,
                });
            }
        }
        named
    }
}

/// Paint an outline in dashes, as those only software made are. Two points
/// make a line, more a ring.
pub(crate) fn dashed(painter: &egui::Painter, pts: &[Pos2], stroke: Stroke) {
    let mut path = pts.to_vec();
    if pts.len() > 2 {
        path.push(pts[0]);
    }
    painter.extend(egui::Shape::dashed_line(&path, stroke, 7.0, 5.0));
}

/// Which colour each structure gets. Patina's own count from the first in
/// each file, and others' software from its place in the list, so that turning
/// one on changes no other outline's colour.
#[derive(Default)]
struct Colors(usize);

impl Colors {
    /// Of structure `i` of `mask`, asked for in the order of the list.
    fn next(&mut self, m: &Mask, mask: &Placed, i: usize) -> Color32 {
        let i = if mask.by_patina() {
            i
        } else if m.software.is_some() {
            m.place + i
        } else {
            self.0 += 1;
            self.0 - 1
        };
        COLORS[i % COLORS.len()]
    }
}

/// One of the structures Patina drew.
pub struct Part {
    pub number: u16,
    pub name: String,
    /// Its place in [`anatomy::GROUPS`].
    pub group: usize,
    pub ml: Option<f64>,
    /// It reaches the first or the last slice, so some of it may be missing.
    pub cut_off: bool,
}

/// The structures of one of Patina's masks, group by group.
fn parts(mask: &Placed) -> Vec<Part> {
    let part = |s: &Structure| Part {
        number: s.number,
        name: s.name.clone(),
        group: anatomy::group(&s.name),
        ml: mask.volume_ml(s.number),
        cut_off: mask.cut_off(s.number),
    };
    let mut all: Vec<Part> = mask.structures().iter().map(part).collect();
    all.sort_by_key(|p| p.group);
    all
}

/// "1,402 mL", "170.9 mL", "< 0.1 mL".
fn volume(ml: f64) -> String {
    match ml {
        ml if ml < 0.05 => "< 0.1 mL".into(),
        ml if ml < 999.5 => format!("{ml:.1} mL"),
        ml => {
            let n = ml.round() as u64;
            format!("{},{:03} mL", n / 1000, n % 1000)
        }
    }
}

/// How a mask was made, going by what its file says of each structure.
fn how(all: &[Structure]) -> String {
    let every = |made: &str| all.iter().all(|s| s.made == made);
    let any = |made: &str| all.iter().any(|s| s.made == made);
    let known = |s: &Structure| ["AUTOMATIC", "SEMIAUTOMATIC", "MANUAL"].contains(&&*s.made);
    if !all.iter().all(known) {
        return "The file doesn't say how it was made.".into();
    }
    let programs: BTreeSet<&str> = all.iter().map(|s| &*s.program).collect();
    let program = match programs.first() {
        Some(p) if programs.len() == 1 && !p.is_empty() && !every("MANUAL") => format!(" ({p})"),
        _ => String::new(),
    };
    let words = if every("MANUAL") {
        "drawn by hand"
    } else if every("AUTOMATIC") {
        "made by software"
    } else if !any("MANUAL") {
        "made by software with a person's help"
    } else {
        "partly drawn by hand and partly made by software"
    };
    format!("The file says it was {words}{program}.")
}

/// What to call each structure of each mask read: its own name or, where
/// that is not enough to tell it from another, the title of a mask of just
/// that one (each LIDC nodule's structure is "Nodule"), who drew it, or a
/// number.
fn names(list: &[Mask]) -> Vec<Vec<String>> {
    // Each one's own name, and what tells it from others of its file.
    let read = |m: &Mask| match &m.state {
        State::Ready { mask, .. } if !mask.by_patina() => {
            let all = mask.structures();
            let own = all.iter().map(|s| s.name.clone());
            own.zip(told_apart(all)).collect()
        }
        _ => Vec::new(),
    };
    let own: Vec<Vec<(String, String)>> = list.iter().map(read).collect();
    list.iter()
        .zip(&own)
        .enumerate()
        .map(|(i, (m, mine))| {
            // Told apart by their own names, and changing no other's.
            if let State::Ready { mask, .. } = &m.state
                && mask.by_patina()
            {
                return mask.structures().iter().map(|s| s.name.clone()).collect();
            }
            // Under the name it had before it was read.
            if let (Some(what), [_]) = (&m.software, &mine[..]) {
                return vec![what.clone()];
            }
            let title = match &m.state {
                State::Ready { mask, .. } => mask.description(),
                _ => "",
            };
            let title = title.trim().trim_start_matches("Segmentation of ");
            mine.iter()
                .map(|(name, told)| {
                    if told != name {
                        return told.clone();
                    }
                    let elsewhere = own
                        .iter()
                        .enumerate()
                        .any(|(k, o)| k != i && o.iter().any(|x| x.0 == *name));
                    // The title says which only where it stands for one.
                    if elsewhere && mine.len() == 1 && !title.is_empty() {
                        title.to_owned()
                    } else {
                        name.clone()
                    }
                })
                .collect()
        })
        .collect()
}

/// The desktop's list of the masks: who made them, and a row for each
/// structure with a box to hide it and a click to go to it. What was clicked
/// comes back as the arguments of `series.structure`, or of
/// `series.outlines` to read one again; one with a full stop in its name is
/// another command.
pub fn list_ui(
    ui: &mut egui::Ui,
    outlines: &Outlines,
    on: &Series,
) -> Option<(&'static str, Value)> {
    let mut asked = patina_ui(ui, outlines, on);
    let mut colors = Colors::default();
    let mut heading: Option<&About> = None;
    let names = names(&outlines.list);
    let (mut loading, mut elsewhere) = (0, 0);
    let mut section = None;
    for (m, names) in outlines.list.iter().zip(&names) {
        if m.by_patina() || m.kept && matches!(m.state, State::Elsewhere) {
            continue;
        }
        let title = match (&m.stored, &m.software) {
            (Some(_), _) => "Outlines stored with the scan",
            (None, None) => "Published outlines",
            (None, Some(_)) => "Published, made by software",
        };
        if section != Some(title) {
            if section.is_some() || outlines.list.iter().any(Mask::by_patina) {
                ui.add_space(12.0);
            }
            ui.heading(title);
            section = Some(title);
            if m.software.is_some() {
                ui.label(
                    egui::RichText::new("Nobody drew or corrected these. Their lines are dashed.")
                        .small(),
                );
            }
        }
        if m.about.is_some() && heading != m.about.as_ref() {
            let a = m.about.as_ref()?;
            ui.add_space(6.0);
            if heading.is_none_or(|h| h.set != a.set) {
                ui.strong(&a.set);
            }
            heading = Some(a);
            ui.label(egui::RichText::new(&a.words).small());
            if !a.link.is_empty() {
                ui.hyperlink_to(egui::RichText::new("Source").small(), &a.link);
            }
        }
        let (mask, series) = match &m.state {
            State::Waiting => {
                let what = m.software.as_deref().unwrap_or_default();
                if ui
                    .checkbox(&mut false, what)
                    .on_hover_text("Read these outlines and show them")
                    .changed()
                {
                    asked = Some(("structure", json!({ "source": m.source, "on": true })));
                }
                continue;
            }
            State::Loading(_) if m.software.is_some() => {
                let what = m.software.as_deref().unwrap_or_default();
                ui.label(format!("Loading {what}…"));
                continue;
            }
            State::Loading(_) => {
                loading += 1;
                continue;
            }
            // A mask with nothing in it is an answer, not a failure.
            State::Failed(e) if e.ends_with("it is empty") => {
                ui.label(egui::RichText::new("Nothing is outlined on this scan.").small());
                continue;
            }
            State::Elsewhere => {
                elsewhere += 1;
                continue;
            }
            State::Failed(e) => {
                let which = m.stored.as_deref().or(m.software.as_deref());
                let which = which.filter(|t| !t.is_empty());
                let which = which.unwrap_or("One");
                ui.label(egui::RichText::new(format!("{which} could not be shown: {e}")).small());
                if ui.small_button("Try again").clicked() {
                    asked = Some(("outlines", json!(null)));
                }
                continue;
            }
            State::Ready { mask, series, .. } => (mask, series),
        };
        let count = mask.structures().len();
        let mut unfolded = true;
        if m.stored.is_some() || m.software.is_some() {
            ui.add_space(6.0);
            let title = match (&m.software, mask.description()) {
                (Some(what), _) => what,
                (_, "") => "Untitled",
                (_, t) => t,
            };
            let mut any = m.hidden.len() < count;
            if ui
                .checkbox(&mut any, egui::RichText::new(title).strong())
                .on_hover_text("Show or hide all of these outlines")
                .changed()
            {
                asked = Some(("structure", json!({ "source": m.source, "on": any })));
            }
            ui.label(egui::RichText::new(how(mask.structures())).small());
            if count > FOLDED {
                let id = ui.scope_id().with(("outlines", &m.source));
                unfolded = ui.data(|d| d.get_temp(id)).unwrap_or(false);
                let words = if unfolded {
                    "Hide the list"
                } else {
                    "List them"
                };
                if ui
                    .small_button(format!("{words} ({count})"))
                    .on_hover_text(title)
                    .clicked()
                {
                    ui.data_mut(|d| d.insert_temp(id, !unfolded));
                }
            }
        }
        for (i, (s, name)) in mask.structures().iter().zip(names).enumerate() {
            let c = colors.next(m, mask, i);
            if !unfolded {
                continue;
            }
            let mut slices = mask.slices(s.number);
            let first = slices.next();
            let last = slices.last().or(first);
            let mut shown = !m.hidden.contains(&s.number);
            ui.horizontal(|ui| {
                let (Some(a), Some(b)) = (first, last) else {
                    ui.weak(format!("{name}: not on this scan"));
                    return;
                };
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 5.0, c);
                if ui
                    .checkbox(&mut shown, "")
                    .on_hover_text("Show or hide this outline")
                    .accessible_name(format!("Show {name}"))
                    .changed()
                {
                    asked = Some((
                        "structure",
                        json!({ "source": m.source, "number": s.number, "on": shown }),
                    ));
                }
                let here = *series == on.series_instance_uid;
                let at = if a == b {
                    format!("slice {}", a + 1)
                } else {
                    format!("slices {} to {}", a + 1, b + 1)
                };
                let row = ui
                    .add(egui::Button::new(name).frame(false).truncate())
                    .on_hover_text(if here {
                        format!("{name}, {at}. Go to the slice that shows most of it")
                    } else {
                        format!("{name}, on another series of this study. Go to it")
                    });
                if row.clicked() {
                    asked = Some((
                        "structure",
                        json!({ "source": m.source, "number": s.number, "go": true }),
                    ));
                }
            });
        }
    }
    if loading > 0 {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak(format!("Loading {loading} more"));
        });
    }
    if elsewhere > 0 {
        ui.weak(format!("{elsewhere} more on scans that aren't open here"));
    }
    if outlines.left_out > 0 {
        ui.weak(format!(
            "{} more are stored, but only {MOST} show at once",
            outlines.left_out
        ));
    }
    asked
}

/// The anatomy Patina drew on this series: its groups, and each structure
/// with a box to show it, its volume and a click to go to it.
fn patina_ui(ui: &mut egui::Ui, outlines: &Outlines, on: &Series) -> Option<(&'static str, Value)> {
    let mut asked = None;
    let mut elsewhere = false;
    for m in outlines.list.iter().filter(|m| m.by_patina()) {
        let State::Ready { mask, series, .. } = &m.state else {
            continue;
        };
        if *series != on.series_instance_uid {
            elsewhere = true;
            continue;
        }
        let parts = parts(mask);
        let mut ask = |args: Value| {
            let mut args = args;
            args["source"] = m.source.as_str().into();
            asked = Some(("structure", args));
        };
        ui.heading("Anatomy");
        let model = mask.structures().first().map_or("", |s| &*s.program);
        ui.label(
            egui::RichText::new(format!(
                "Outlined by a model, {model}. Nobody has checked these outlines or volumes."
            ))
            .small(),
        );
        for (g, title) in anatomy::GROUPS.iter().enumerate() {
            let of: Vec<&Part> = parts.iter().filter(|p| p.group == g).collect();
            if of.is_empty() {
                continue;
            }
            ui.add_space(6.0);
            let shown = of.iter().filter(|p| !m.hidden.contains(&p.number)).count();
            let mut any = shown > 0;
            let words = egui::RichText::new(format!("{title} ({})", of.len())).strong();
            if ui
                .checkbox(&mut any, words)
                .on_hover_text("Show or hide all of these")
                .accessible_name(format!("Show {}", title.to_lowercase()))
                .changed()
            {
                let numbers: Vec<u16> = of.iter().map(|p| p.number).collect();
                ask(json!({ "numbers": numbers, "on": any }));
            }
            for p in of {
                let i = mask.structures().iter().position(|s| s.number == p.number);
                let c = Colors::default().next(m, mask, i.unwrap_or(0));
                if let Some(args) = part_row(ui, p, c, !m.hidden.contains(&p.number)) {
                    ask(args);
                }
            }
        }
        if m.kept {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                for (words, id, hint) in [
                    (
                        "Save volumes…",
                        "anatomy.export-volumes",
                        "Save the volumes as a table (CSV)",
                    ),
                    (
                        "Save outlines…",
                        "anatomy.export",
                        "Save the outlines as a DICOM Segmentation, for other programs",
                    ),
                    (
                        "Remove",
                        "anatomy.remove",
                        "Remove these outlines from the scan. Undo brings them back",
                    ),
                ] {
                    if ui.small_button(words).on_hover_text(hint).clicked() {
                        asked = Some((id, json!({})));
                    }
                }
            });
        }
    }
    if elsewhere && asked.is_none() {
        ui.weak("Another series of this study has its anatomy outlined.");
    }
    asked
}

/// The row of one structure Patina drew.
fn part_row(ui: &mut egui::Ui, p: &Part, color: Color32, mut shown: bool) -> Option<Value> {
    let mut asked = None;
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
        ui.painter().circle_filled(dot.center(), 5.0, color);
        if ui
            .checkbox(&mut shown, "")
            .on_hover_text("Show or hide this outline")
            .accessible_name(format!("Show {}", p.name))
            .changed()
        {
            asked = Some(json!({ "number": p.number, "on": shown }));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(ml) = p.ml {
                let least = if p.cut_off { "≥ " } else { "" };
                let words = ui.weak(format!("{least}{}", volume(ml)));
                if p.cut_off {
                    words.on_hover_text(
                        "It reaches the end of the scan, so part of it may be missing",
                    );
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let row = ui
                    .add(egui::Button::new(&p.name).frame(false).truncate())
                    .on_hover_text(format!("{}. Go to the slice that shows most of it", p.name));
                if row.clicked() {
                    asked = Some(json!({ "number": p.number, "go": true }));
                }
            });
        });
    });
    asked
}

#[cfg(test)]
mod tests {
    use super::*;
    use patina_radiology::testing::{Phantom, write_mask, write_phantom};

    /// What only software made is listed, and read when it is asked for.
    #[test]
    fn published_software_outlines_wait_to_be_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phantom::default();
        write_phantom(&dir.path().join("ct"), &p).unwrap();
        let series = patina_radiology::scan(&dir.path().join("ct")).unwrap();
        let all: Vec<Arc<Series>> = series.into_iter().map(Arc::new).collect();
        let listed = |name: &str, software: Option<&str>| {
            let file = dir.path().join(name);
            write_mask(&file, &p, "AUTOMATIC").unwrap();
            Listed {
                source: file.to_string_lossy().into_owned(),
                about: About {
                    set: "A set".into(),
                    words: "CC BY 4.0.".into(),
                    link: String::new(),
                },
                software: software.map(Into::into),
            }
        };
        let ctx = egui::Context::default();
        let mut o = Outlines::default();
        let masks = vec![listed("a.dcm", None), listed("b.dcm", Some("Heart"))];
        let source = masks[1].source.clone();
        o.open_published(masks, &ctx).unwrap();
        let settle = |o: &mut Outlines| {
            for _ in 0..500 {
                o.arrived(&all);
                let now = o.json(&all[0]);
                if !now
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m["status"] == "loading")
                {
                    return now;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("still loading");
        };
        let now = settle(&mut o);
        assert_eq!(
            (&now[0]["status"], &now[1]["status"]),
            (&json!("ready"), &json!("waiting"))
        );
        assert_eq!(
            (&now[1]["title"], &now[1]["only_software"]),
            (&json!("Heart"), &json!(true))
        );
        assert!(
            o.structure(&json!({ "source": source, "number": 1, "go": true }), &ctx)
                .is_err()
        );

        o.structure(&json!({ "source": source, "on": true }), &ctx)
            .unwrap();
        let now = settle(&mut o);
        assert_eq!(now[1]["status"], "ready");
        assert_eq!(
            now[1]["structures"][0]["on"], true,
            "asked for, so it shows"
        );
        assert_eq!(now[1]["title"], "Heart");
        // Drawn as software's, and the other as a person's, whatever its file says.
        let shown = o.shown(&all[0]);
        assert!(shown.iter().any(|(m, ..)| m.software.is_some()));
        for (m, n, ..) in shown {
            let State::Ready { mask, .. } = &m.state else {
                unreachable!()
            };
            assert_eq!(m.by_software(mask, n), m.software.is_some());
        }
    }

    /// Turning one of software's outlines on changes no other's colour, in
    /// the browser's way of asking too.
    #[test]
    fn software_outlines_keep_their_colours() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phantom::default();
        write_phantom(&dir.path().join("ct"), &p).unwrap();
        let series = patina_radiology::scan(&dir.path().join("ct")).unwrap();
        let all: Vec<Arc<Series>> = series.into_iter().map(Arc::new).collect();
        let files: Vec<String> = ["person", "one", "two"]
            .iter()
            .map(|name| {
                let file = dir.path().join(name);
                write_mask(&file, &p, "AUTOMATIC").unwrap();
                file.to_string_lossy().into_owned()
            })
            .collect();
        let software = json!([[files[1], "One"], [files[2], "Two"]]);
        let ctx = egui::Context::default();
        let colours = |on: &[usize]| {
            let mut o = Outlines::default();
            let sources: Vec<&String> = on.iter().map(|i| &files[*i]).collect();
            let args = json!({ "sources": sources, "listed": true, "software": software });
            o.open(&args, &ctx).unwrap();
            for _ in 0..500 {
                o.arrived(&all);
                let now = o.json(&all[0]);
                if (0..on.len()).all(|i| now[i]["status"] == "ready") {
                    let of = |i| {
                        now[i]["structures"][0]["color"]
                            .as_str()
                            .unwrap()
                            .to_owned()
                    };
                    return (0..on.len()).map(of).collect::<Vec<_>>();
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("still loading");
        };
        let both = colours(&[0, 1, 2]);
        assert_eq!(colours(&[0, 2]), [both[0].clone(), both[2].clone()]);
        assert_ne!(both[1], both[2]);
    }

    #[test]
    fn volumes_read_well() {
        assert_eq!(volume(0.01), "< 0.1 mL");
        assert_eq!(volume(170.94), "170.9 mL");
        assert_eq!(volume(999.7), "1,000 mL");
        assert_eq!(volume(1402.3), "1,402 mL");
        assert_eq!(volume(12_045.0), "12,045 mL");
    }
}
