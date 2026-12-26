//! Trident's output folder beside the viewer (File > Open Trident folder…):
//! the tissue outlines it found become annotations that can be corrected and
//! saved back, and its patches are drawn over the slide. Patches are only
//! drawn, never kept with the project: they are not cells, and must not be
//! counted as such.
//!
//! The files are read by [`patina_analysis::trident`].

use std::path::Path;

use egui::{Color32, Pos2, Rect as ERect};
use patina_analysis::trident::{Folder, Patches, Settings, slide_name};
use patina_api::{Command, CommandResult, Extension, Menu, Registry, Viewer, json};
use patina_core::annotation::{Annotation, PathClass};
use patina_core::{Rect, Vec2, Viewport};
use serde_json::Value;

use crate::annotate::{Edit, PatchCard, TRIDENT_KEY};

const TISSUE: &str = "Tissue";
/// As slide QC draws tissue.
const TISSUE_COLOR: [u8; 3] = [63, 185, 80];
const PATCH: Color32 = Color32::from_rgb(0xf2, 0xb1, 0x34);
/// Patches smaller than this on screen, in points, are drawn as rows.
const SMALLEST: f64 = 12.0;

/// The folder that is open, and what of it is shown.
#[derive(Default)]
pub struct Trident {
    folder: Option<Folder>,
    window: bool,
    /// Ask for a folder in the next frame.
    pub ask: bool,
    /// Which patches to show, where a slide has them.
    wanted: Option<String>,
    hidden: bool,
    on: Option<OnSlide>,
}

/// What the folder has for the slide on the canvas.
struct OnSlide {
    /// The address and size the slide was matched by.
    key: Key,
    /// Its name in the folder; none when the folder doesn't have it.
    name: Option<String>,
    grid: Option<Grid>,
    /// Why its patches are not shown.
    problem: Option<String>,
    outlines: Settings,
}

/// The open slide: what it was opened from, and its size.
pub type Key = (String, [u64; 2]);

/// The patches on the canvas.
struct Grid {
    folder: String,
    patches: Patches,
    settings: Settings,
    /// Patches that touch, joined along their row: `[x0, y0, x1, y1]`.
    rows: Vec<[f64; 4]>,
}

impl Grid {
    fn new(folder: String, patches: Patches, settings: Settings) -> Self {
        let side = patches.size_level0;
        let mut sorted = patches.corners.clone();
        sorted.sort_unstable_by_key(|[x, y]| (*y, *x));
        let mut rows: Vec<[f64; 4]> = Vec::new();
        for [x, y] in sorted.into_iter().map(|c| c.map(|v| v as f64)) {
            match rows.last_mut() {
                Some(r) if r[1] == y && x <= r[2] => r[2] = x + side,
                _ => rows.push([x, y, x + side, y + side]),
            }
        }
        Self {
            folder,
            patches,
            settings,
            rows,
        }
    }
}

/// "hest, confidence 0.5, holes filled", from a run's arguments.
fn finder(s: &Settings) -> Option<String> {
    let a = s.args.as_ref()?;
    let mut parts = vec![a["segmenter"].as_str()?.to_owned()];
    if let Some(c) = a["seg_conf_thresh"].as_f64() {
        parts.push(format!("confidence {c}"));
    }
    if let Some(open) = a["remove_holes"].as_bool() {
        parts.push(
            if open {
                "holes left out"
            } else {
                "holes filled"
            }
            .into(),
        );
    }
    if a["remove_artifacts"] == true {
        parts.push("artefacts removed".into());
    } else if a["remove_penmarks"] == true {
        parts.push("pen marks removed".into());
    }
    Some(parts.join(", "))
}

fn version(s: &Settings) -> String {
    match &s.version {
        Some(v) => format!("Trident {v}"),
        None => "Trident".into(),
    }
}

/// The settings as a reply and as an annotation keep them: no paths, which
/// can hold names.
fn settings_json(s: &Settings) -> Value {
    let mut v = json!({ "version": s.version, "when": s.when });
    if let Some(a) = &s.args {
        for k in [
            "segmenter",
            "seg_conf_thresh",
            "remove_holes",
            "remove_artifacts",
            "remove_penmarks",
        ] {
            v[k] = a[k].clone();
        }
    }
    v
}

/// The outlines on the slide that Trident is given: its own, corrected or
/// not, and tissue drawn by hand; or those of slide QC.
fn tissue_of(v: &dyn Viewer, qc: bool) -> Vec<&Annotation> {
    let all = v.annotations().map(|s| s.all()).unwrap_or_default();
    all.iter()
        .filter(|a| a.class.as_deref() == Some(TISSUE) && a.shape.is_area())
        .filter(|a| crate::blackout::from_qc(a) == qc)
        .filter(|a| crate::annotate::catalog_layer(a).is_none())
        .collect()
}

fn has_outlines(v: &dyn Viewer) -> bool {
    let all = v.annotations().map(|s| s.all()).unwrap_or_default();
    all.iter().any(|a| a.extra.contains_key(TRIDENT_KEY))
}

impl Trident {
    pub fn is_open(&self) -> bool {
        self.folder.is_some()
    }

    /// Look the slide on the canvas up in the folder, if it is another one.
    pub fn follow(&mut self, slide: Option<Key>) {
        let Some(f) = &self.folder else {
            self.on = None;
            return;
        };
        if self.on.as_ref().map(|o| &o.key) == slide.as_ref() {
            return;
        }
        self.on = slide.map(|key| {
            // The very file, or one of that name: slides move.
            let same = |p: &Path| p.to_str() == Some(key.0.as_str());
            let known = f
                .slides
                .iter()
                .find(|s| s.path.as_deref().is_some_and(same))
                .or_else(|| f.slide(slide_name(&key.0)));
            let mut on = OnSlide {
                key: key.clone(),
                name: known.map(|s| s.name.clone()),
                grid: None,
                problem: None,
                outlines: known
                    .map(|s| f.outline_settings(&s.name))
                    .unwrap_or_default(),
            };
            if let Some(s) = known {
                let wanted = self.wanted.as_ref().filter(|w| s.patches.contains(w));
                if let Some(p) = wanted.or(s.patches.first()) {
                    on.show(f, p);
                }
            }
            on
        });
    }

    /// The name in the folder of the slide on the canvas.
    fn name(&self) -> Result<&str, String> {
        let on = self.on.as_ref().ok_or("no slide is open")?;
        if self.folder.is_none() {
            return Err("no Trident folder is open (trident.open)".into());
        }
        let name = on.name.as_deref();
        name.ok_or_else(|| "the Trident folder has nothing on this slide".into())
    }

    /// The file that [`Self::export`] writes, for the question to an agent.
    pub fn export_path(&self) -> Option<std::path::PathBuf> {
        let name = self.name().ok()?;
        let dir = self.folder.as_ref()?.root().join("contours_geojson");
        Some(dir.join(format!("{name}.geojson")))
    }

    fn status(&self, v: &dyn Viewer) -> Value {
        let Some(f) = &self.folder else {
            return json!({ "open": false });
        };
        let slides: Vec<Value> = f
            .slides
            .iter()
            .map(|s| json!({ "name": s.name, "outlined": s.outlined, "patches": s.patches }))
            .collect();
        let on = self.on.as_ref().and_then(|o| {
            let name = o.name.as_ref()?;
            let shown = o.grid.as_ref().map(|g| {
                let p = &g.patches;
                json!({
                    "folder": g.folder, "count": p.corners.len(), "patch_size": p.size,
                    "patch_size_level0": p.size_level0, "overlap": p.overlap,
                    "magnification": p.magnification, "encoders": p.encoders,
                    "older_than_outlines": p.outdated,
                    "min_tissue_proportion": g.settings.args.as_ref()
                        .map(|a| a["min_tissue_proportion"].clone()),
                    "version": g.settings.version, "when": g.settings.when,
                })
            });
            Some(json!({
                "name": name, "patches": shown, "patches_visible": !self.hidden,
                "problem": o.problem, "outlines_loaded": has_outlines(v),
                "found_with": settings_json(&o.outlines),
            }))
        });
        json!({ "open": true, "window": self.window, "slides": slides, "slide": on })
    }

    /// The folder's outlines as annotations, unless they are there already.
    fn load_outlines(&self, v: &mut dyn Viewer) -> Result<usize, String> {
        let name = self.name()?.to_owned();
        let f = self.folder.as_ref().ok_or("no Trident folder is open")?;
        if !f.slide(&name).is_some_and(|s| s.outlined) || has_outlines(v) {
            return Ok(0);
        }
        if let Some(p) = self.on.as_ref().and_then(|o| o.problem.clone()) {
            return Err(p);
        }
        let made = self
            .on
            .as_ref()
            .map_or(Value::Null, |o| settings_json(&o.outlines));
        let shapes = f.outlines(&name)?;
        let found: Vec<Annotation> = shapes
            .into_iter()
            .map(|shape| {
                let mut a = Annotation::new(String::new(), shape);
                a.class = Some(TISSUE.into());
                a.author = Some("Trident".into());
                a.extra.insert(TRIDENT_KEY.into(), made.clone());
                a
            })
            .collect();
        let n = found.len();
        if n > 0 {
            let set = v.annotations_mut().ok_or("no slide is open")?;
            let class = PathClass::new(TISSUE, TISSUE_COLOR);
            set.add_many("Load Trident's tissue outlines", found, vec![class]);
        }
        Ok(n)
    }

    fn export(&mut self, v: &dyn Viewer, qc: bool) -> CommandResult {
        let name = self.name()?.to_owned();
        if let Some(p) = self.on.as_ref().and_then(|o| o.problem.clone()) {
            return Err(p);
        }
        let tissue = tissue_of(v, qc);
        if tissue.is_empty() {
            return Err(if qc {
                "slide QC has not outlined tissue on this slide"
            } else {
                "there is no outline of class Tissue on this slide to save"
            }
            .into());
        }
        let f = self.folder.as_mut().ok_or("no Trident folder is open")?;
        let (path, old) = f.save_outlines(&name, &tissue)?;
        // Their patches are of the old outlines now.
        let shown = self.on.as_mut().and_then(|o| o.grid.as_mut());
        if let Some(g) = shown {
            g.patches.outdated = true;
        }
        Ok(json!({
            "path": path.to_string_lossy(), "outlines": tissue.len(), "old_patches": old,
        }))
    }

    /// The card in the layer list, while there are patches to show.
    pub fn card(&self) -> Option<PatchCard> {
        let g = self.on.as_ref()?.grid.as_ref()?;
        let p = &g.patches;
        let mut note = format!("{} px at {}x", p.size, short(p.magnification));
        if p.overlap > 0.0 {
            note += &format!(", {} px overlap", p.overlap);
        }
        Some(PatchCard {
            on: !self.hidden,
            count: p.corners.len(),
            color: [PATCH.r(), PATCH.g(), PATCH.b()],
            note,
            outdated: p.outdated,
        })
    }

    /// Draw the patches that are in view.
    pub fn paint(&self, painter: &egui::Painter, vp: &Viewport, screen: Rect) {
        let grid = self.on.as_ref().and_then(|o| o.grid.as_ref());
        let Some(g) = grid.filter(|_| !self.hidden) else {
            return;
        };
        let clip = painter.clip_rect();
        let to_screen = |x: f64, y: f64| {
            let p = vp.slide_to_screen(Vec2::new(x, y), screen);
            Pos2::new(p.x as f32, p.y as f32)
        };
        let side = g.patches.size_level0;
        let on_screen = f64::from((to_screen(side, 0.0) - to_screen(0.0, 0.0)).length());
        let mut mesh = egui::Mesh::default();
        // A turned slide has turned patches, so corners rather than boxes.
        let mut quad = |c: [Pos2; 4], color: Color32| {
            let i = mesh.vertices.len() as u32;
            c.iter().for_each(|p| mesh.colored_vertex(*p, color));
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i, i + 2, i + 3);
        };
        let corners = |[x0, y0, x1, y1]: [f64; 4]| {
            [
                to_screen(x0, y0),
                to_screen(x1, y0),
                to_screen(x1, y1),
                to_screen(x0, y1),
            ]
        };
        let seen = |c: &[Pos2; 4]| ERect::from_points(c).intersects(clip);
        for r in &g.rows {
            let c = corners(*r);
            if seen(&c) {
                quad(c, PATCH.gamma_multiply(0.18));
            }
        }
        if on_screen >= SMALLEST {
            let line = |a: Pos2, b: Pos2| {
                let across = (b - a).normalized().rot90() * 0.5;
                [a + across, b + across, b - across, a - across]
            };
            for [x, y] in &g.patches.corners {
                let (x, y) = (*x as f64, *y as f64);
                let c = corners([x, y, x + side, y + side]);
                if seen(&c) {
                    for k in 0..4 {
                        quad(line(c[k], c[(k + 1) % 4]), PATCH);
                    }
                }
            }
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

impl OnSlide {
    fn show(&mut self, f: &Folder, patches: &str) {
        self.grid = None;
        self.problem = None;
        let Some(name) = &self.name else { return };
        let size = self.key.1;
        match f.patches(name, patches) {
            // A slide of the same name that is not the same slide.
            Ok(p) if p.slide_size.is_some_and(|s| s != size) => {
                let [w, h] = p.slide_size.unwrap_or_default();
                self.problem = Some(format!(
                    "Trident read another slide of this name: its {name} is {w} x {h} pixels, and \
                     the open one {} x {}",
                    size[0], size[1]
                ));
            }
            Ok(p) => {
                let settings = f.patch_settings(name, patches);
                self.grid = Some(Grid::new(patches.to_owned(), p, settings));
            }
            Err(e) => self.problem = Some(e),
        }
    }
}

/// A magnification without needless decimals.
fn short(m: f64) -> f64 {
    (m * 100.0).round() / 100.0
}

/// Run a `trident.*` command. `t` is taken out of the viewer for as long as
/// this runs.
pub fn run(t: &mut Trident, v: &mut crate::viewer::State, op: &str, args: &Value) -> CommandResult {
    let may_annotate = v.may_annotate();
    let mut loaded = Value::Null;
    match op {
        "open" => match args["path"].as_str() {
            None => {
                t.ask = true;
                return Ok(Value::Null);
            }
            Some(p) => {
                let folder = Folder::open(Path::new(p))?;
                *t = Trident {
                    folder: Some(folder),
                    window: true,
                    ..Trident::default()
                };
                t.follow(v.slide_key());
                if may_annotate && t.name().is_ok() {
                    loaded = json!(t.load_outlines(v)?);
                }
            }
        },
        "show" => {
            if !t.is_open() {
                return Err("no Trident folder is open (trident.open)".into());
            }
            if let Some(name) = args["slide"].as_str() {
                let s = t.folder.as_ref().and_then(|f| f.slide(name));
                let s = s.ok_or_else(|| format!("the Trident folder has no slide {name}"))?;
                if t.name().ok() != Some(name) {
                    let at = s.path.clone().filter(|p| p.exists()).ok_or_else(|| {
                        format!(
                            "{name} is not where Trident read it any more: open the slide from \
                             where it is now, and its patches show on it"
                        )
                    })?;
                    v.open(&at.to_string_lossy())?;
                    t.follow(v.slide_key());
                }
            }
            if let Some(p) = args["patches"].as_str() {
                let name = t.name()?.to_owned();
                let f = t.folder.as_ref().ok_or("no Trident folder is open")?;
                let has = f
                    .slide(&name)
                    .is_some_and(|s| s.patches.iter().any(|x| x == p));
                if !has {
                    return Err(format!("{name} has no patches {p}"));
                }
                if let Some(on) = &mut t.on {
                    on.show(f, p);
                }
                t.wanted = Some(p.to_owned());
                t.hidden = false;
            }
            if let Some(visible) = args["visible"].as_bool() {
                t.hidden = !visible;
            }
            if let Some(window) = args["window"].as_bool() {
                t.window = window;
            }
            if args["outlines"] == true {
                if !may_annotate {
                    return Err("this project can only be looked at, not annotated".into());
                }
                loaded = json!(t.load_outlines(v)?);
            }
        }
        "export" => return t.export(v, args["from"] == "slide-qc"),
        "close" => *t = Trident::default(),
        "status" => {}
        _ => return Err(format!("unknown Trident operation {op}")),
    }
    let mut s = t.status(v);
    if !loaded.is_null() {
        s["outlines_added"] = loaded;
    }
    Ok(s)
}

/// The window: the folder's slides, and what it has for the open one.
pub fn window(
    ctx: &egui::Context,
    t: &mut Trident,
    outlined: [bool; 3],
    may_annotate: bool,
    um: Option<f64>,
    pending: &mut Vec<Edit>,
) {
    let [loaded, tissue, qc] = outlined;
    let Some(f) = t.folder.as_ref().filter(|_| t.window) else {
        return;
    };
    let mut open = !crate::dialog::escape(ctx);
    let small = |s: String| egui::RichText::new(s).small().weak();
    let warn = |ui: &mut egui::Ui, s: &str| {
        ui.add(
            egui::Label::new(egui::RichText::new(s).color(crate::theme::tokens::WARNING)).wrap(),
        );
    };
    crate::dialog::window("Trident folder", ctx)
        .pivot(egui::Align2::RIGHT_TOP)
        .default_pos(ctx.content_rect().right_top() + egui::vec2(-16.0, 80.0))
        .default_width(360.0)
        .resizable(false)
        .open(&mut open)
        .show(ctx, |ui| {
            let root = f.root().to_string_lossy();
            let name = f.root().file_name().map(|n| n.to_string_lossy());
            ui.horizontal(|ui| {
                ui.strong(name.unwrap_or_else(|| root.clone()))
                    .on_hover_text(root.as_ref());
                ui.weak(match f.slides.len() {
                    1 => "1 slide".to_owned(),
                    n => format!("{n} slides"),
                });
            });
            let here = t.on.as_ref().and_then(|o| o.name.as_deref());
            let row = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical()
                .max_height(150.0)
                .auto_shrink([false, true])
                .show_rows(ui, row, f.slides.len(), |ui, rows| {
                    for s in &f.slides[rows] {
                        ui.horizontal(|ui| {
                            let r = ui
                                .selectable_label(here == Some(s.name.as_str()), &s.name)
                                .on_hover_text("Open this slide");
                            if r.clicked() {
                                let show = json!({ "slide": s.name, "outlines": may_annotate });
                                pending.push(("trident.show", show));
                            }
                            ui.weak(match (s.outlined, s.patches.len()) {
                                (false, _) => "no tissue outlines yet".to_owned(),
                                (_, 0) => "outlined".to_owned(),
                                (_, 1) => "outlined, patches".to_owned(),
                                (_, n) => format!("outlined, {n} sets of patches"),
                            });
                        });
                    }
                });
            ui.separator();
            let Some((on, name)) = t.on.as_ref().zip(here) else {
                ui.weak(match &t.on {
                    None => "Open one of these slides to see its patches.",
                    Some(_) => "Trident has nothing on the open slide.",
                });
                return;
            };
            if let Some(p) = &on.problem {
                warn(ui, p);
            }
            let sets = f.slide(name).map(|s| s.patches.clone()).unwrap_or_default();
            if !sets.is_empty() {
                ui.horizontal(|ui| {
                    let l = ui.label("Patches");
                    let now = on.grid.as_ref().map(|g| g.folder.as_str());
                    egui::ComboBox::from_id_salt("trident-patches")
                        .selected_text(now.unwrap_or("none"))
                        .show_ui(ui, |ui| {
                            for s in &sets {
                                if ui.selectable_label(now == Some(s), s).clicked() {
                                    pending.push(("trident.show", json!({ "patches": s })));
                                }
                            }
                        })
                        .response
                        .labelled_by(l.id);
                });
            }
            if let Some(g) = &on.grid {
                let p = &g.patches;
                let mut text = format!(
                    "{} patches of {} pixels at {}x",
                    crate::annotate::thousands(p.corners.len()),
                    p.size,
                    short(p.magnification)
                );
                if let Some(um) = um {
                    text += &format!(", {:.0} µm across", p.size_level0 * um);
                }
                let min = g.settings.args.as_ref();
                let min = min.and_then(|a| a["min_tissue_proportion"].as_f64());
                match min {
                    Some(0.0) => text += ". Any that touch tissue are kept",
                    Some(m) => text += &format!(". At least {:.0}% tissue", m * 100.0),
                    None => {}
                }
                ui.add(egui::Label::new(small(text + ".")).wrap());
                ui.label(small(match p.encoders.as_slice() {
                    [] => "Not described by an encoder yet.".to_owned(),
                    e => format!("Described by {}.", e.join(", ")),
                }));
                if p.outdated {
                    warn(
                        ui,
                        "The outlines were changed after these patches were made.",
                    );
                }
            }
            ui.add_space(4.0);
            ui.label("Tissue outlines");
            let how = match finder(&on.outlines) {
                Some(f) => format!("Found by {} with {f}.", version(&on.outlines)),
                None => "Trident did not record how the tissue was found.".to_owned(),
            };
            ui.add(egui::Label::new(small(how)).wrap());
            if !may_annotate {
                ui.label(small("This project can only be looked at.".into()));
                return;
            }
            let why = "Give Trident the Tissue outlines as they are on the slide now. What it \
                       found itself is kept beside them.";
            ui.horizontal(|ui| {
                if !loaded && ui.button("Show the outlines").clicked() {
                    pending.push(("trident.show", json!({ "outlines": true })));
                }
                if ui
                    .add_enabled(tissue, egui::Button::new("Save corrected outlines"))
                    .on_hover_text(why)
                    .on_disabled_hover_text("There is no outline of class Tissue on the slide")
                    .clicked()
                {
                    pending.push(("trident.export-outlines", json!({})));
                }
            });
            if qc
                && ui
                    .button("Save slide QC's outlines")
                    .on_hover_text(
                        "Give Trident the tissue that Patina's slide QC outlined, in place of what \
                         it found itself, which is kept beside them.",
                    )
                    .clicked()
            {
                pending.push(("trident.export-outlines", json!({ "from": "slide-qc" })));
            }
        });
    t.window = open;
}

/// Whether the slide has Trident's outlines, any tissue to save, and slide
/// QC's.
pub fn outlined(v: &dyn Viewer) -> [bool; 3] {
    [
        has_outlines(v),
        !tissue_of(v, false).is_empty(),
        !tissue_of(v, true).is_empty(),
    ]
}

/// What a person is told about a save.
pub fn saved(reply: &Value) -> String {
    let n = reply["outlines"].as_u64().unwrap_or(0);
    let outlines = if n == 1 { "outline" } else { "outlines" };
    let old = reply["old_patches"].as_array().map_or(0, Vec::len);
    let mut text = format!("{n} {outlines} saved for Trident.");
    if old > 0 {
        text += " It skips slides that have patches: run its coords step with a new --coords_dir \
                 to cut them again.";
    }
    text
}

pub struct TridentCommands;

impl Extension for TridentCommands {
    fn name(&self) -> &'static str {
        "trident"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args(
                "trident.open",
                "Open Trident folder…",
                Menu::File,
                json!({"type": "object", "properties": {
                    "path": {"type": "string", "description": "The folder given to Trident as --job_dir. Without it, a folder dialog opens."}
                }}),
                |v, args| v.trident("open", args),
            )
            .describe("Open the output folder of Trident (Mahmood Lab's slide processing): lists its slides and, if the open slide is one of them, adds the tissue outlines Trident found as annotations and draws its patches. Undo takes the outlines away."),
        );
        r.add(
            Command::with_args(
                "trident.show",
                "Show a slide of the Trident folder",
                Menu::File,
                json!({"type": "object", "properties": {
                    "slide": {"type": "string", "description": "Open this slide of the folder"},
                    "patches": {"type": "string", "description": "Draw these patches, by their folder's name, such as 20x_512px_0px_overlap"},
                    "visible": {"type": "boolean", "description": "Draw the patches, or hide them"},
                    "outlines": {"type": "boolean", "description": "Add Trident's tissue outlines as annotations, if they are not there yet"},
                    "window": {"type": "boolean", "description": "Show or close the window"}
                }}),
                |v, args| v.trident("show", args),
            )
            .hidden()
            .describe("Choose what of the open Trident folder is shown."),
        );
        r.add(
            Command::with_args(
                "trident.status",
                "What the Trident folder holds",
                Menu::File,
                json!({"type": "object", "properties": {}}),
                |v, args| v.trident("status", args),
            )
            .hidden()
            .read_only()
            .describe("The slides in the open Trident folder, with the patches there are, and for the slide on the canvas: how its tissue was found (null where Trident kept no record), its patches, the encoders that described them, and whether the outlines were changed since."),
        );
        r.add(
            Command::with_args(
                "trident.export-outlines",
                "Save corrected outlines for Trident",
                Menu::File,
                json!({"type": "object", "properties": {
                    "from": {"type": "string", "enum": ["annotations", "slide-qc"], "description": "annotations (default): every Tissue outline that slide QC did not make. slide-qc: the tissue slide QC outlined."}
                }}),
                |v, args| {
                    let reply = v.trident("export", args)?;
                    v.notify(saved(&reply));
                    Ok(reply)
                },
            )
            .hidden()
            .needs_slide()
            .describe("Write the open slide's tissue outlines into the Trident folder, where Trident takes them for the patches it cuts next. What Trident found itself is kept beside them, the first time, as SLIDE.geojson.before-patina. Trident does not cut patches again for a slide that has them (old_patches lists those): its coords step needs a new --coords_dir."),
        );
        r.add(
            Command::with_args(
                "trident.close",
                "Close the Trident folder",
                Menu::File,
                json!({"type": "object", "properties": {}}),
                |v, args| v.trident("close", args),
            )
            .hidden()
            .describe("Stop drawing patches and forget the folder. Outlines that were added stay."),
        );
    }
}
