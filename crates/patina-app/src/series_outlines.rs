//! Published outlines on a scan: masks (DICOM Segmentation) and radiotherapy
//! contours (RT Structure Set) that others drew and shared, on each slice of
//! the scan they were drawn on. "Mask" below means either.
//! They are read where they are published, shown as they are, and kept apart
//! from the marks a person or an agent makes in Patina
//! ([`crate::series_marks`]). Patina measures nothing in them.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use patina_api::{Value, json};
use patina_radiology::seg::{Loop, Placed};
use patina_radiology::{IdcSource, Published, Series};

/// Most masks shown at once: a chest CT of LIDC-IDRI has up to 49, one for
/// each nodule and reader.
const MOST: usize = 100;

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
    state: State,
    hidden: BTreeSet<u16>,
}

/// The masks shown on the open scan.
#[derive(Default)]
pub struct Outlines {
    list: Vec<Mask>,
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
    /// Show the masks at `args.sources`, keeping those already here.
    pub fn open(&mut self, args: &Value, ctx: &egui::Context) -> Result<(), String> {
        let sources: Vec<String> =
            serde_json::from_value(args["sources"].clone()).map_err(|e| format!("sources: {e}"))?;
        if sources.len() > MOST {
            return Err(format!("at most {MOST} masks show at once"));
        }
        let mut list = Vec::new();
        for source in sources {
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
                    hidden: BTreeSet::new(),
                },
            });
        }
        self.list = list;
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
            if matches!(m.state, State::Failed(_))
                && let Ok(slot) = load(&m.source, ctx)
            {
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
            let placed = read.and_then(|seg| {
                let s = all
                    .iter()
                    .find(|s| s.series_instance_uid == seg.series())
                    .or(all.first())
                    .ok_or("no scan is open")?;
                let mask = seg.place(s).map_err(|e| e.to_string())?;
                Ok((Box::new(mask), s.series_instance_uid.clone()))
            });
            m.state = match placed {
                Ok((mask, series)) => State::Ready {
                    mask,
                    series,
                    traced: Mutex::default(),
                },
                Err(e) => State::Failed(e),
            };
        }
    }

    /// Show, hide or find a structure; gives the slice to go to.
    pub fn structure(&mut self, args: &Value, on: &Series) -> Result<Option<usize>, String> {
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
            if *series != on.series_instance_uid {
                return Err("these outlines are on another series of this study".into());
            }
            let k = which.iter().find_map(|n| mask.best_slice(*n));
            Some(k.ok_or("that structure is on no slice of this scan")?)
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
                State::Loading(_) => json!({ "source": m.source, "status": "loading" }),
                State::Failed(e) => json!({ "source": m.source, "status": "failed", "error": e }),
                State::Ready { mask, series, .. } => json!({
                    "source": m.source,
                    "status": "ready",
                    "title": mask.description(),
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

    pub fn paint(&self, painter: &egui::Painter, s: &Series, slice: usize, img: Rect) {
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
                named.push((most, name, color));
            }
        }
        // Over every line.
        let mut taken: Vec<Rect> = Vec::new();
        for (most, name, color) in named {
            taken.extend(label(painter, most, &name, color, &taken));
        }
    }
}

/// What to call each structure of each mask read: its own name or, where
/// that is not enough to tell it from another, the mask's title (each LIDC
/// nodule's structure is "Nodule"), who drew it, or a number.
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
                    if elsewhere && !title.is_empty() {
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
    let mut loading = 0;
    for (m, names) in outlines.list.iter().zip(&names) {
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
            State::Failed(e) => {
                ui.label(egui::RichText::new(format!("One could not be shown: {e}")).small());
                if ui.small_button("Try again").clicked() {
                    asked = Some(("outlines", json!(null)));
                }
                continue;
            }
            State::Ready { mask, series, .. } => (mask, series),
        };
        for (s, name) in mask.structures().iter().zip(names) {
            let c = COLORS[color % COLORS.len()];
            color += 1;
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
                    .add_enabled(here, egui::Button::new(name).frame(false).truncate())
                    .on_hover_text(format!(
                        "{name}, {at}. Go to the slice that shows most of it"
                    ))
                    .on_disabled_hover_text("On another series of this study");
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
    asked
}

/// The structure's name above its outline, or below it if another name is
/// there, within the view. With names in both places it goes without: the
/// list has its colour.
fn label(
    painter: &egui::Painter,
    of: Rect,
    name: &str,
    color: Color32,
    taken: &[Rect],
) -> Option<Rect> {
    let g = painter.layout_no_wrap(name.to_owned(), egui::FontId::proportional(13.0), color);
    let clip = painter.clip_rect().shrink(4.0);
    let size = g.size() + Vec2::new(10.0, 4.0);
    let x = (of.center().x - size.x / 2.0).clamp(clip.min.x, (clip.max.x - size.x).max(clip.min.x));
    let at = |y: f32| {
        let y = y.clamp(clip.min.y, (clip.max.y - size.y).max(clip.min.y));
        Rect::from_min_size(Pos2::new(x, y), size)
    };
    let (above, below) = (at(of.min.y - size.y - 4.0), at(of.max.y + 4.0));
    let free = |r: &Rect| !taken.iter().any(|t| t.intersects(*r));
    let r = [above, below].into_iter().find(free)?;
    painter.rect_filled(r, 4.0, Color32::from_black_alpha(170));
    painter.galley(r.min + Vec2::new(5.0, 2.0), g, color);
    Some(r)
}
