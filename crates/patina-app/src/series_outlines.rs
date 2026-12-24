//! Outlines a scan comes with: masks (DICOM Segmentation) and radiotherapy
//! contours (RT Structure Set), on each slice of the scan they were drawn on.
//! "Mask" below means either. Some are stored with the scan, in its folder or
//! its project's DICOM archive; others are published apart from it.
//! They are read where they are, shown as they are, and kept apart
//! from the marks a person or an agent makes in Patina
//! ([`crate::series_marks`]). Patina measures nothing in them.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use patina_api::{Value, json};
use patina_radiology::seg::{Loop, Placed, Structure};
use patina_radiology::{IdcSource, Published, Series, Stored};

use crate::series::Source;
use crate::series_names::Name;

/// Most masks shown at once: a chest CT of LIDC-IDRI has up to 49, one for
/// each nodule and reader.
const MOST: usize = 100;

/// A file stored with the scan with more structures than this is listed folded.
const FOLDED: usize = 8;

/// Colours for structures, told apart on grey and by colour-blind readers.
/// None is purple, which says an agent made it.
const COLORS: [Color32; 8] = [
    Color32::from_rgb(255, 209, 102),
    Color32::from_rgb(255, 107, 95),
    Color32::from_rgb(76, 201, 240),
    Color32::from_rgb(130, 220, 130),
    Color32::from_rgb(255, 160, 210),
    Color32::from_rgb(255, 150, 60),
    Color32::from_rgb(40, 180, 160),
    Color32::from_rgb(225, 225, 225),
];

type Read = Result<Published, String>;
type Slot = Arc<Mutex<Option<Read>>>;
/// Edges by slice and structure.
type Traced = Mutex<HashMap<(usize, u16), Arc<Vec<Loop>>>>;

enum State {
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

struct Mask {
    source: String,
    about: Option<About>,
    /// Its title, if it is stored with the scan.
    stored: Option<String>,
    state: State,
    hidden: BTreeSet<u16>,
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
            stored: Some(s.title),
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
                    stored: None,
                    hidden: BTreeSet::new(),
                },
            });
        }
        self.list.retain(|m| m.stored.is_some());
        self.again(ctx);
        self.list.extend(list);
        Ok(())
    }

    /// Show the masks the catalog lists for the scan just opened (the catalog
    /// opens scans on the desktop only).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_published(
        &mut self,
        masks: Vec<(String, About)>,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let sources: Vec<&String> = masks.iter().map(|m| &m.0).take(MOST).collect();
        self.open(&json!({ "sources": sources }), ctx)?;
        for m in &mut self.list {
            m.about = masks
                .iter()
                .find(|(s, _)| *s == m.source)
                .map(|(_, a)| a.clone());
        }
        Ok(())
    }

    /// Read again those that failed.
    pub fn again(&mut self, ctx: &egui::Context) {
        for m in &mut self.list {
            if !matches!(m.state, State::Failed(_)) {
                continue;
            }
            let slot = match (&m.stored, &self.scan) {
                (Some(_), Some(scan)) => Ok(load_stored(scan, &m.source, ctx)),
                _ => load(&m.source, ctx),
            };
            if let Ok(slot) = slot {
                m.state = State::Loading(slot);
            }
        }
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
                let mask = seg.place(s).map_err(|e| e.to_string())?;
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
    pub fn structure(&mut self, args: &Value) -> Result<Option<(String, usize)>, String> {
        let source = args["source"].as_str().ok_or("give source")?;
        let m = self
            .list
            .iter_mut()
            .find(|m| m.source == source)
            .ok_or_else(|| format!("no outlines from {source} are shown"))?;
        let State::Ready { mask, series, .. } = &m.state else {
            return Err("these outlines have not loaded".into());
        };
        let number = args["number"].as_u64().map(|n| n as u16);
        let all: Vec<u16> = mask.structures().iter().map(|s| s.number).collect();
        if let Some(n) = number.filter(|n| !all.contains(n)) {
            return Err(format!("there is no structure {n} in {source}"));
        }
        let which = number.map_or(all, |n| vec![n]);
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
        let mut color = 0;
        let names = names(&self.list);
        let list = self
            .list
            .iter()
            .zip(&names)
            .map(|(m, names)| match &m.state {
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
                    "structures": mask.structures().iter().zip(names).map(|(s, name)| {
                        let c = COLORS[color % COLORS.len()];
                        color += 1;
                        let mut slices = mask.slices(s.number);
                        let first = slices.next();
                        json!({
                            "number": s.number,
                            "name": name,
                            "made": s.made.to_lowercase(),
                            "program": s.program,
                            "color": format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b()),
                            "on": !m.hidden.contains(&s.number),
                            "slices": first.map(|a| [a, slices.last().unwrap_or(a)]),
                            "best": mask.best_slice(s.number),
                        })
                    }).collect::<Vec<_>>(),
                }),
            });
        list.collect()
    }

    /// Each structure shown on `s`, with its colour.
    fn shown<'a>(&'a self, s: &Series) -> Vec<(&'a Mask, u16, String, Color32)> {
        let mut out = Vec::new();
        let mut color = 0;
        for (m, names) in self.list.iter().zip(names(&self.list)) {
            let State::Ready { mask, series, .. } = &m.state else {
                continue;
            };
            for (x, name) in mask.structures().iter().zip(names) {
                let c = COLORS[color % COLORS.len()];
                color += 1;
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
                    crate::annotate::outline(painter, &pts, pts.len() > 2, Stroke::new(w, c));
                }
            }
            // Its name by its largest piece, where there is room for it.
            if !loops.is_empty() && (marks || most.is_positive() && most.size().length() > 40.0) {
                named.push(Name {
                    of: most,
                    text: name,
                    color,
                });
            }
        }
        named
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
    let read = |m: &Mask| match &m.state {
        State::Ready { mask, .. } => mask
            .structures()
            .iter()
            .map(|s| (s.name.clone(), s.made.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let own: Vec<Vec<(String, String)>> = list.iter().map(read).collect();
    list.iter()
        .zip(&own)
        .enumerate()
        .map(|(i, (m, mine))| {
            let title = match &m.state {
                State::Ready { mask, .. } => mask.description(),
                _ => "",
            };
            let title = title.trim().trim_start_matches("Segmentation of ");
            mine.iter()
                .enumerate()
                .map(|(j, (name, made))| {
                    let twins: Vec<_> = mine.iter().filter(|x| x.0 == *name).collect();
                    if twins.len() > 1 {
                        return match made.as_str() {
                            "MANUAL" if twins.iter().filter(|x| x.1 == *made).count() == 1 => {
                                format!("{name} (by hand)")
                            }
                            "AUTOMATIC" if twins.iter().filter(|x| x.1 == *made).count() == 1 => {
                                format!("{name} (by software)")
                            }
                            _ => {
                                let n = mine[..=j].iter().filter(|x| x.0 == *name).count();
                                format!("{name} ({n})")
                            }
                        };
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
/// `series.outlines` to read one again.
pub fn list_ui(
    ui: &mut egui::Ui,
    outlines: &Outlines,
    on: &Series,
) -> Option<(&'static str, Value)> {
    let mut asked = None;
    let mut color = 0;
    let mut heading: Option<&About> = None;
    let names = names(&outlines.list);
    let (mut loading, mut elsewhere) = (0, 0);
    let mut section = None;
    for (m, names) in outlines.list.iter().zip(&names) {
        let title = match m.stored {
            Some(_) => "Outlines stored with the scan",
            None => "Published outlines",
        };
        if section != Some(title) {
            if section.is_some() {
                ui.add_space(12.0);
            }
            ui.heading(title);
            section = Some(title);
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
                let which = m.stored.as_deref().filter(|t| !t.is_empty());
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
        if m.stored.is_some() {
            ui.add_space(6.0);
            let title = match mask.description() {
                "" => "Untitled",
                t => t,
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
        for (s, name) in mask.structures().iter().zip(names) {
            let c = COLORS[color % COLORS.len()];
            color += 1;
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
