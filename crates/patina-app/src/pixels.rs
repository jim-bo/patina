//! Pixel classifiers (Analyze > Pixel classifier…): train one on the
//! classes a person drew on a slide (tumour here, stroma there), then
//! apply it to label every pixel of slides as annotations of those classes.
//! The classifier is `patina_core::pixel_classifier`; this file reads the
//! slides, keeps the trained classifiers as JSON in the settings folder,
//! and draws the dialog. See `docs/pixel-classifier.md`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use patina_api::{Command, Extension, Menu, Registry, Viewer};
use patina_core::Action as Permission;
use patina_core::pixel_classifier::{self as pc, ClassInfo, Examples, PixelClassifier};
use patina_core::project::{ProjectStore, SlideQuery};
use serde_json::{Value, json};

use crate::annotate::Edit;
use crate::loader::block_on;

/// Where the pairs about a slide's classified areas go.
pub const SOURCE: &str = "classify";
/// The resolutions offered, µm per pixel.
pub const RESOLUTIONS: [f64; 4] = [2.0, 4.0, 8.0, 16.0];
/// Default resolution: tissue classes, not cells.
pub const DEFAULT_UM: f64 = 4.0;
/// Smallest part kept as an annotation, µm² (a 50 µm square).
pub const DEFAULT_MIN_AREA_UM2: f64 = 2500.0;

/// What the app gives this file.
pub trait PixelHost: Viewer {
    /// The folder the classifiers are kept in.
    fn pixel_dir(&self) -> Option<PathBuf>;
    fn pixel_dialog(&mut self) -> &mut Option<Dialog>;
}

/// The Pixel classifier dialog.
#[derive(Clone, Debug, Default)]
pub struct Dialog {
    pub name: String,
    pub um: f64,
    /// The open slide's area classes: name, colour, how many annotations,
    /// and whether to learn it.
    pub classes: Vec<ClassRow>,
    /// The classifiers kept, as `classify.list` gives them.
    pub saved: Vec<Value>,
    /// The last result or error.
    pub status: Option<(bool, String)>,
}

#[derive(Clone, Debug)]
pub struct ClassRow {
    pub name: String,
    pub color: [u8; 3],
    pub examples: usize,
    pub chosen: bool,
}

fn slug(s: &str) -> String {
    let s: String = s
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    s.trim_matches('-').to_owned()
}

fn file_of(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let s = slug(name);
    if s.is_empty() {
        return Err("give the classifier a name".into());
    }
    Ok(dir.join(format!("{s}.json")))
}

fn dir_of<H: PixelHost>(h: &H) -> Result<PathBuf, String> {
    h.pixel_dir()
        .map(|d| folder(&d))
        .ok_or_else(|| "no settings folder to keep classifiers in".into())
}

/// Every classifier kept, by name.
pub fn saved(dir: &Path) -> Vec<PixelClassifier> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
        .collect()
}

fn summary(c: &PixelClassifier) -> Value {
    json!({
        "name": c.name,
        "classes": c.classes.iter().map(|x| &x.name).collect::<Vec<_>>(),
        "um_per_px": c.um_per_px,
        "accuracy": (c.accuracy * 1000.0).round() / 1000.0,
        "trained_on": c.trained_on,
        "created_at": c.created_at,
    })
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The slides a command means: `slides`, `all`, the selection, or the
/// open slide.
fn targets(v: &dyn Viewer, args: &Value) -> Result<Vec<patina_core::Slide>, String> {
    let (store, p) = v.project().ok_or("no project is open")?;
    let all =
        block_on(store.query_slides(&p, &SlideQuery::default())).map_err(|e| e.to_string())?;
    if args["all"].as_bool() == Some(true) {
        return Ok(all);
    }
    let wanted: Vec<String> = match args["slides"].as_array() {
        Some(a) => a
            .iter()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect(),
        None => {
            let sel = v.project_selection();
            if sel.is_empty() {
                v.open_project_slide_id().into_iter().collect()
            } else {
                sel
            }
        }
    };
    if wanted.is_empty() {
        return Err("no slide: open one, select some, or pass slides or all".into());
    }
    wanted
        .iter()
        .map(|w| {
            all.iter()
                .find(|s| s.id == *w || s.name == *w)
                .cloned()
                .ok_or_else(|| format!("no slide {w}"))
        })
        .collect()
}

/// An area annotation: its class, colour and shape in level-0 pixels.
type Example = (String, [u8; 3], geo::MultiPolygon<f64>);

/// A slide's stored annotations as (class, colour, area in level 0).
fn area_annotations(v: &dyn Viewer, slide: &str) -> Result<Vec<Example>, String> {
    let (store, p) = v.project().ok_or("no project is open")?;
    let saved =
        block_on(store.load_annotations(&p, &slide.to_owned())).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for f in saved.features["features"].as_array().into_iter().flatten() {
        // A classifier's own output is not an example.
        if pc::is_classifier_feature(f, None) {
            continue;
        }
        let Ok((a, class)) = patina_core::geojson::from_feature(f) else {
            continue;
        };
        let (Some(name), Some(mp)) = (a.class.clone(), a.shape.to_multi_polygon()) else {
            continue;
        };
        let color = class
            .map(|c| c.color)
            .or(a.color)
            .unwrap_or([200, 200, 200]);
        out.push((name, color, mp));
    }
    Ok(out)
}

fn read(uri: &str, um: f64) -> Result<(patina_phi::images::Rgb, f64, f64), String> {
    if !crate::project::is_local_file(uri) {
        return Err("pixel classifiers read slide files on this computer".into());
    }
    let src = patina_slide::open(Path::new(uri)).map_err(|e| e.to_string())?;
    let mpp = src.info().microns_per_pixel.unwrap_or(0.0);
    let (img, down) = patina_phi::images::at_resolution(src.as_ref(), um)?;
    Ok((img, down, mpp * down))
}

/// `classify.<op>`.
pub fn run<H: PixelHost>(h: &mut H, op: &str, args: &Value) -> Result<Value, String> {
    let out = match op {
        "dialog" => return open_dialog(h, args),
        "list" => {
            let dir = dir_of(h)?;
            Ok(
                json!({ "classifiers": saved(&dir).iter().map(summary).collect::<Vec<_>>(), "folder": dir.display().to_string() }),
            )
        }
        "delete" => {
            let name = args["name"].as_str().ok_or("name is required")?;
            let f = file_of(&dir_of(h)?, name)?;
            std::fs::remove_file(&f).map_err(|e| format!("{name}: {e}"))?;
            Ok(json!({ "deleted": name }))
        }
        "train" => train(h, args),
        "apply" => apply(h, args),
        _ => Err(format!("unknown classify request {op}")),
    };
    // The dialog shows what a change did.
    if op != "list"
        && let Some(d) = h.pixel_dialog().as_mut()
    {
        d.status = Some(match &out {
            Ok(v) if op == "train" => (
                true,
                format!(
                    "Learnt {} from {} pixels; {:.0}% of held-back pixels right.",
                    v["name"].as_str().unwrap_or(""),
                    v["trained_on"]
                        .as_object()
                        .map_or(0, |m| m.values().filter_map(Value::as_u64).sum::<u64>()),
                    v["accuracy"].as_f64().unwrap_or(0.0) * 100.0
                ),
            ),
            Ok(v) if op == "apply" => (
                true,
                format!(
                    "Classified {} slide(s).",
                    v["slides"].as_array().map_or(0, Vec::len)
                ),
            ),
            Ok(_) => (true, String::new()),
            Err(e) => (false, e.clone()),
        });
    }
    if op != "list" && out.is_ok() {
        let dir = dir_of(h)?;
        if let Some(d) = h.pixel_dialog().as_mut() {
            d.saved = saved(&dir).iter().map(summary).collect();
        }
    }
    out
}

fn open_dialog<H: PixelHost>(h: &mut H, args: &Value) -> Result<Value, String> {
    if args["close"].as_bool() == Some(true) {
        *h.pixel_dialog() = None;
        return Ok(json!({ "closed": true }));
    }
    let slide = h
        .open_project_slide_id()
        .ok_or("open a slide of a project first")?;
    h.save_open_annotations();
    let mut classes: Vec<ClassRow> = Vec::new();
    for (name, color, _) in area_annotations(h, &slide)? {
        match classes.iter_mut().find(|c| c.name == name) {
            Some(c) => c.examples += 1,
            None => classes.push(ClassRow {
                name,
                color,
                examples: 1,
                chosen: true,
            }),
        }
    }
    let dir = dir_of(h)?;
    let saved: Vec<Value> = saved(&dir).iter().map(summary).collect();
    let d = Dialog {
        name: "Tissue".into(),
        um: DEFAULT_UM,
        classes,
        saved,
        status: None,
    };
    let out = json!({
        "classes": d.classes.iter().map(|c| json!({"name": c.name, "examples": c.examples})).collect::<Vec<_>>(),
        "classifiers": d.saved,
    });
    *h.pixel_dialog() = Some(d);
    Ok(out)
}

fn train<H: PixelHost>(h: &mut H, args: &Value) -> Result<Value, String> {
    let name = args["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("name is required")?;
    let want: Vec<String> = args["classes"]
        .as_array()
        .ok_or("classes is required: the annotation classes to learn")?
        .iter()
        .filter_map(|c| c.as_str().map(str::to_owned))
        .collect();
    let um = args["um_per_px"].as_f64().unwrap_or(DEFAULT_UM);
    if !(0.25..=64.0).contains(&um) {
        return Err("um_per_px is between 0.25 and 64".into());
    }
    h.save_open_annotations();
    let slides = targets(h, args)?;
    let mut colors: Vec<Option<[u8; 3]>> = vec![None; want.len()];
    let mut images = Vec::new();
    for s in &slides {
        let ann = area_annotations(h, &s.id)?;
        let mine: Vec<_> = ann
            .into_iter()
            .filter(|(n, _, _)| want.contains(n))
            .collect();
        if mine.is_empty() {
            continue;
        }
        let (img, down, _) = read(&s.uri, um).map_err(|e| format!("{}: {e}", s.name))?;
        let mut regions = Vec::new();
        for (n, color, mp) in mine {
            let i = want.iter().position(|w| *w == n).unwrap_or(0);
            colors[i].get_or_insert(color);
            let scaled = geo::MapCoords::map_coords(&mp, |c| geo::Coord {
                x: c.x / down,
                y: c.y / down,
            });
            regions.push((i, scaled));
        }
        images.push((img, regions));
    }
    let examples: Vec<Examples> = images
        .iter()
        .map(|(img, regions)| Examples {
            image: pc::Rgb {
                width: img.width as usize,
                height: img.height as usize,
                pixels: &img.pixels,
            },
            regions: regions.clone(),
        })
        .collect();
    let classes: Vec<ClassInfo> = want
        .iter()
        .zip(&colors)
        .map(|(n, c)| ClassInfo {
            name: n.clone(),
            color: hex(c.unwrap_or([200, 200, 200])),
        })
        .collect();
    let c = PixelClassifier::train(name, classes, um, &examples)?;
    let dir = dir_of(h)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let f = file_of(&dir, name)?;
    std::fs::write(&f, serde_json::to_string(&c).map_err(|e| e.to_string())?)
        .map_err(|e| format!("{}: {e}", f.display()))?;
    Ok(summary(&c))
}

/// The classifier kept under `name` in `dir`.
pub fn load(dir: &Path, name: &str) -> Result<PixelClassifier, String> {
    let text = std::fs::read_to_string(file_of(dir, name)?)
        .map_err(|_| format!("no classifier {name} (classify.list)"))?;
    serde_json::from_str(&text).map_err(|e| format!("{name}: {e}"))
}

/// Where a host keeps its classifiers.
pub fn folder(config_dir: &Path) -> PathBuf {
    config_dir.join("pixel-classifiers")
}

/// Classify one slide of a project: its class areas become annotations
/// (replacing this classifier's earlier ones) and `classify` pairs.
/// Returns each class's area in mm².
pub fn classify_slide(
    store: &dyn ProjectStore,
    project: &str,
    slide: &patina_core::Slide,
    c: &PixelClassifier,
    min_area_um2: f64,
) -> Result<BTreeMap<String, f64>, String> {
    let (img, down, _) = read(&slide.uri, c.um_per_px)?;
    let (w, hgt) = (img.width as usize, img.height as usize);
    let map = c.classify(&pc::Rgb {
        width: w,
        height: hgt,
        pixels: &img.pixels,
    });
    let features = c.features(&map, w, hgt, down, min_area_um2);
    let areas = c.areas(&map);
    let p = project.to_owned();
    let saved = block_on(store.load_annotations(&p, &slide.id)).map_err(|e| e.to_string())?;
    let mut all = saved.features["features"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    all.retain(|f| !pc::is_classifier_feature(f, Some(&c.name)));
    all.extend(features);
    block_on(store.save_annotations(
        &p,
        &slide.id,
        json!({ "type": "FeatureCollection", "features": all }),
        saved.revision,
    ))
    .map_err(|e| e.to_string())?;
    let pairs: Vec<(String, String)> = areas
        .iter()
        .map(|(k, v)| {
            (
                format!("{} {k} mm2", c.name),
                format!("{}", (v * 1000.0).round() / 1000.0),
            )
        })
        .collect();
    block_on(store.set_metadata(&p, std::slice::from_ref(&slide.id), SOURCE, &pairs))
        .map_err(|e| e.to_string())?;
    Ok(areas)
}

fn apply<H: PixelHost>(h: &mut H, args: &Value) -> Result<Value, String> {
    let name = args["classifier"]
        .as_str()
        .ok_or("classifier is required (classify.list)")?;
    let c = load(&dir_of(h)?, name)?;
    let min_area = args["min_area_um2"]
        .as_f64()
        .unwrap_or(DEFAULT_MIN_AREA_UM2);
    h.save_open_annotations();
    let slides = targets(h, args)?;
    let (store, p) = h.project().ok_or("no project is open")?;
    let mut out = Vec::new();
    for s in &slides {
        match classify_slide(store.as_ref(), &p, s, &c, min_area) {
            Ok(areas) => {
                if h.open_project_slide_id().as_deref() == Some(s.id.as_str()) {
                    h.sync_open_annotations(&s.id);
                }
                out.push(json!({ "slide": s.id, "areas_mm2": areas }));
            }
            Err(e) => out.push(json!({ "slide": s.id, "error": e })),
        }
    }
    h.project_changed();
    Ok(json!({ "classifier": c.name, "slides": out }))
}

// ---------------------------------------------------------------- commands

pub struct PixelCommands;

fn slides_schema() -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": "Slide ids or names; defaults to the selected slides, else the open slide"})
}

impl Extension for PixelCommands {
    fn name(&self) -> &'static str {
        "pixels"
    }

    fn register(&self, r: &mut Registry) {
        r.add(
            Command::with_args(
                "classify.dialog",
                "Pixel classifier…",
                Menu::Analyze,
                json!({"type": "object", "properties": {"close": {"type": "boolean", "description": "Close the dialog instead"}}}),
                |v, args| v.pixel_classifier("dialog", args),
            )
            .needs_project()
            .describe("Open the pixel classifier dialog: the open slide's annotation classes to learn from, and the classifiers kept. Returns both."),
        );
        r.add(
            Command::with_args(
                "classify.train",
                "Train pixel classifier",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "name": {"type": "string", "description": "The classifier's name; training again replaces it"},
                    "classes": {"type": "array", "items": {"type": "string"}, "description": "Annotation classes to learn, at least two; each needs area annotations of it"},
                    "um_per_px": {"type": "number", "description": "Resolution to read slides at, µm per pixel (default 4)"},
                    "slides": slides_schema(),
                    "all": {"type": "boolean", "description": "Learn from every slide of the project"}
                }, "required": ["name", "classes"]}),
                |v, args| v.pixel_classifier("train", args),
            )
            .hidden()
            .needs_project()
            .describe("Train a pixel classifier on the area annotations of the given classes on slides (default the open slide): a random forest on stain, texture and edge features at one resolution. Kept in the settings folder; returns its accuracy on held-back example pixels."),
        );
        r.add(
            Command::with_args(
                "classify.pixels",
                "Apply pixel classifier",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "classifier": {"type": "string", "description": "Name, as classify.list gives it"},
                    "slides": slides_schema(),
                    "all": {"type": "boolean", "description": "Every slide of the project"},
                    "min_area_um2": {"type": "number", "description": "Drop parts smaller than this, µm² (default 2500)"}
                }, "required": ["classifier"]}),
                |v, args| v.pixel_classifier("apply", args),
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Label every pixel of slides with a pixel classifier: one annotation per class (replacing the classifier's earlier ones) and each class's area in mm² as pairs under source classify. Glass is left out."),
        );
        r.add(
            Command::with_args(
                "classify.list",
                "List pixel classifiers",
                Menu::Analyze,
                json!({"type": "object", "properties": {}}),
                |v, args| v.pixel_classifier("list", args),
            )
            .read_only()
            .hidden()
            .describe("The pixel classifiers kept: name, classes, resolution, accuracy, example pixels per class."),
        );
        r.add(
            Command::with_args(
                "classify.delete",
                "Delete pixel classifier",
                Menu::Analyze,
                json!({"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]}),
                |v, args| v.pixel_classifier("delete", args),
            )
            .hidden()
            .describe("Delete a kept pixel classifier. Annotations it made stay."),
        );
    }
}

// ------------------------------------------------------------------ dialog

/// Draw the dialog when it is open.
pub fn dialog(ctx: &egui::Context, d: &mut Option<Dialog>, pending: &mut Vec<Edit>) {
    let Some(dlg) = d.as_mut() else {
        return;
    };
    let mut open = !crate::dialog::escape(ctx);
    // Pinned at its top, so it grows downwards and its buttons stay put.
    crate::dialog::window("Pixel classifier", ctx)
        .pivot(egui::Align2::RIGHT_TOP)
        .default_pos(ctx.content_rect().right_top() + egui::vec2(-16.0, 80.0))
        .default_width(420.0)
        .resizable(false)
        .show(ctx, |ui| {
            ui.weak("Draw a few areas of each class on the slide (for example Tumor and Stroma), then train. The classifier labels every pixel at the resolution you pick.");
            ui.add_space(6.0);
            egui::Grid::new("pixel-classifier-grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut dlg.name);
                    ui.end_row();
                    ui.label("Resolution");
                    egui::ComboBox::from_id_salt("pixel-classifier-um")
                        .selected_text(format!("{} µm per pixel", dlg.um))
                        .show_ui(ui, |ui| {
                            for um in RESOLUTIONS {
                                ui.selectable_value(&mut dlg.um, um, format!("{um} µm per pixel"));
                            }
                        });
                    ui.end_row();
                });
            ui.add_space(4.0);
            ui.label("Classes to learn");
            if dlg.classes.is_empty() {
                ui.weak("No classified areas on this slide yet. Draw some and set their class.");
            }
            for c in &mut dlg.classes {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 2.0, egui::Color32::from_rgb(c.color[0], c.color[1], c.color[2]));
                    ui.checkbox(&mut c.chosen, &c.name);
                    ui.weak(format!("{} example{}", c.examples, if c.examples == 1 { "" } else { "s" }));
                });
            }
            let chosen: Vec<String> = dlg.classes.iter().filter(|c| c.chosen).map(|c| c.name.clone()).collect();
            ui.add_space(6.0);
            let ok = chosen.len() >= 2 && !dlg.name.trim().is_empty();
            if ui
                .add_enabled(ok, crate::theme::primary_button("Train"))
                .on_disabled_hover_text("Pick at least two classes and name the classifier")
                .clicked()
            {
                pending.push((
                    "classify.train",
                    json!({ "name": dlg.name.trim(), "classes": chosen, "um_per_px": dlg.um }),
                ));
            }
            if let Some((ok, msg)) = &dlg.status
                && !msg.is_empty()
            {
                let colour = if *ok { crate::theme::tokens::SUCCESS } else { crate::theme::tokens::WARNING };
                ui.colored_label(colour, msg);
            }
            if !dlg.saved.is_empty() {
                ui.separator();
                ui.label("Classifiers");
                for s in &dlg.saved {
                    let name = s["name"].as_str().unwrap_or("");
                    ui.horizontal(|ui| {
                        ui.strong(name);
                        ui.weak(format!(
                            "{} classes at {} µm per pixel, {:.0}% right",
                            s["classes"].as_array().map_or(0, Vec::len),
                            s["um_per_px"],
                            s["accuracy"].as_f64().unwrap_or(0.0) * 100.0
                        ))
                        .on_hover_text(s["classes"].to_string());
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Apply to this slide").clicked() {
                            pending.push(("classify.pixels", json!({ "classifier": name })));
                        }
                        if ui.button("Apply to all slides").clicked() {
                            pending.push(("classify.pixels", json!({ "classifier": name, "all": true })));
                        }
                    });
                }
            }
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    open = false;
                }
            });
        });
    if !open {
        *d = None;
    }
}
