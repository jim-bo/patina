//! Published outlines on a scan: masks that others drew and shared (DICOM
//! Segmentation files), traced on each slice of the scan they were drawn on.
//! They are read where they are published, shown as they are, and kept apart
//! from the marks a person or an agent makes in Patina
//! ([`crate::series_marks`]). Patina measures nothing in them.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Stroke, Vec2};
use patina_api::{Value, json};
use patina_radiology::seg::{Loop, Placed};
use patina_radiology::{IdcSource, Segmentation, Series};

/// Most masks shown at once.
const MOST: usize = 8;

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

type Read = Result<Segmentation, String>;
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

struct Mask {
    source: String,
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
    if let Some(uuid) = source.strip_prefix("idc:") {
        let idc = IdcSource::new(uuid);
        let read = async move {
            let r = match idc.file().await {
                Ok(bytes) => Segmentation::read(&bytes),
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
                .and_then(|b| Segmentation::read(&b).map_err(|e| e.to_string()));
            if let Ok(mut s) = out.lock() {
                *s = Some(r);
            }
            ctx.request_repaint();
        });
        Ok(slot)
    }
    #[cfg(target_arch = "wasm32")]
    Err(format!(
        "the browser reads masks from the Imaging Data Commons only (idc:<CRDC series UUID>), not {source}"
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
                    hidden: BTreeSet::new(),
                },
            });
        }
        self.list = list;
        Ok(())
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
                    .find(|s| s.series_instance_uid == seg.series)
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
        let list = self.list.iter().map(|m| match &m.state {
            State::Loading(_) => json!({ "source": m.source, "status": "loading" }),
            State::Failed(e) => json!({ "source": m.source, "status": "failed", "error": e }),
            State::Ready { mask, series, .. } => json!({
                "source": m.source,
                "status": "ready",
                "here": *series == on.series_instance_uid,
                // Places in the mask that no slice of the scan shows.
                "off_slices": mask.unplaced,
                "structures": mask.structures().iter().map(|s| {
                    let c = COLORS[color % COLORS.len()];
                    color += 1;
                    let mut slices = mask.slices(s.number);
                    let first = slices.next();
                    json!({
                        "number": s.number,
                        "name": s.name,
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
    fn shown<'a>(&'a self, s: &Series) -> Vec<(&'a Mask, u16, &'a str, Color32)> {
        let mut out = Vec::new();
        let mut color = 0;
        for m in &self.list {
            let State::Ready { mask, series, .. } = &m.state else {
                continue;
            };
            for x in mask.structures() {
                let c = COLORS[color % COLORS.len()];
                color += 1;
                if *series == s.series_instance_uid && !m.hidden.contains(&x.number) {
                    out.push((m, x.number, x.name.as_str(), c));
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
        let mut names: Vec<Rect> = Vec::new();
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
            for l in loops.iter() {
                let pts: Vec<Pos2> = l.iter().map(|p| screen(*p)).collect();
                let r = Rect::from_points(&pts);
                if r.size().length() > most.size().length() || !most.is_positive() {
                    most = r;
                }
                for (w, c) in [(3.5, Color32::from_black_alpha(130)), (1.75, color)] {
                    crate::annotate::outline(painter, &pts, true, Stroke::new(w, c));
                }
            }
            // Its name by its largest piece, where there is room for it.
            if most.is_positive() && most.size().length() > 40.0 {
                let r = label(painter, most, name, color, &names);
                names.push(r);
            }
        }
    }
}

/// The structure's name above its outline, or below it if another name is
/// there, within the view.
fn label(painter: &egui::Painter, of: Rect, name: &str, color: Color32, taken: &[Rect]) -> Rect {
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
    let r = if free(&above) || !free(&below) {
        above
    } else {
        below
    };
    painter.rect_filled(r, 4.0, Color32::from_black_alpha(170));
    painter.galley(r.min + Vec2::new(5.0, 2.0), g, color);
    r
}
