//! Pixel classifiers (Analyze > Pixel classifier…): train one on the
//! classes a person drew on a slide (tumour here, stroma there), then
//! apply it to label every pixel of slides as annotations of those classes.
//! The classifier is `patina_core::pixel_classifier`; this file reads the
//! slides, keeps the trained classifiers as JSON in the settings folder,
//! and draws the dialog. See `docs/pixel-classifier.md`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use patina_analysis::dinov2::{self, Dinov2};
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
/// Default resolution with a pretrained model.
pub const MODEL_UM: f64 = 2.0;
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
    /// The pretrained model to learn from, empty for colour and texture.
    pub model: String,
    /// The pretrained models installed: name and title.
    pub models: Vec<(String, String)>,
    /// Areas on the open slide an agent drafted and nobody has approved.
    pub drafts: usize,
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
        "model": c.encoder(),
        "from_drafts": c.from_drafts,
        "held_out": c.held_out.as_ref().map(score_json),
    })
}

/// A held-out score without its table of pixels.
pub fn score_json(s: &pc::Score) -> Value {
    let r = |x: f64| (x * 1000.0).round() / 1000.0;
    json!({
        "slides": s.slides,
        "accuracy": r(s.accuracy),
        "classes": s.classes.iter().map(|(k, v)| (k.clone(), json!({
            "dice": r(v.dice), "precision": r(v.precision), "recall": r(v.recall),
        }))).collect::<serde_json::Map<_, _>>(),
    })
}

/// "Tumor 0.78, Stroma 0.69": a held-out score in a few words.
pub fn score_text(held_out: &Value) -> Option<String> {
    let m = held_out["classes"].as_object()?;
    let parts: Vec<String> = m
        .iter()
        .map(|(k, v)| format!("{k} {:.2}", v["dice"].as_f64().unwrap_or(0.0)))
        .collect();
    Some(parts.join(", "))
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

/// A slide's stored annotations as (class, colour, area in level 0),
/// `drafts` that nobody has approved among them or not.
fn area_annotations(
    store: &dyn ProjectStore,
    project: &str,
    slide: &str,
    drafts: bool,
) -> Result<Vec<Example>, String> {
    let saved = block_on(store.load_annotations(&project.to_owned(), &slide.to_owned()))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for f in saved.features["features"].as_array().into_iter().flatten() {
        // A classifier's own output is not an example.
        if pc::is_classifier_feature(f, None) || (!drafts && pc::is_draft(f)) {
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
        "score" => score_kept(h, args),
        "approve-drafts" => approve(h, args),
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
                    "Learnt {} from {} {}; accuracy {:.0}% on held-back {2} of the same slides.{}",
                    v["name"].as_str().unwrap_or(""),
                    v["trained_on"]
                        .as_object()
                        .map_or(0, |m| m.values().filter_map(Value::as_u64).sum::<u64>()),
                    if v["model"].is_null() {
                        "pixels"
                    } else {
                        "patches"
                    },
                    v["accuracy"].as_f64().unwrap_or(0.0) * 100.0,
                    score_text(&v["held_out"]).map_or_else(String::new, |s| format!(
                        " Dice on held-out slides (0 to 1): {s}."
                    )),
                ),
            ),
            Ok(v) if op == "approve-drafts" => {
                (true, format!("Approved {} drafts.", v["approved"]))
            }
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
    if matches!(op, "train" | "delete" | "score") && out.is_ok() {
        refresh(h);
    }
    out
}

/// Show the classifiers kept now in the dialog, if it is open.
pub fn refresh<H: PixelHost>(h: &mut H) {
    let Ok(dir) = dir_of(h) else { return };
    if let Some(d) = h.pixel_dialog().as_mut() {
        d.saved = saved(&dir).iter().map(summary).collect();
    }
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
    let (store, p) = h.project().ok_or("no project is open")?;
    let drafts = area_annotations(store.as_ref(), &p, &slide, true)?.len();
    let examples = area_annotations(store.as_ref(), &p, &slide, false)?;
    let drafts = drafts - examples.len();
    for (name, color, _) in examples {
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
    let models: Vec<(String, String)> = dinov2::installed(&patina_analysis::model_dirs())
        .into_iter()
        // The classifier reads stained slides.
        .filter(|c| c.fluorescence.is_none())
        .map(|c| (c.name, c.title))
        .collect();
    let d = Dialog {
        name: "Tissue".into(),
        um: if models.is_empty() {
            DEFAULT_UM
        } else {
            MODEL_UM
        },
        model: models.first().map(|m| m.0.clone()).unwrap_or_default(),
        models,
        drafts,
        classes,
        saved,
        status: None,
    };
    let out = json!({
        "classes": d.classes.iter().map(|c| json!({"name": c.name, "examples": c.examples})).collect::<Vec<_>>(),
        "drafts": d.drafts,
        "models": d.models.iter().map(|m| &m.0).collect::<Vec<_>>(),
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
    let default_um = match args["model"].as_str() {
        None | Some("") => DEFAULT_UM,
        Some(_) => MODEL_UM,
    };
    let um = args["um_per_px"].as_f64().unwrap_or(default_um);
    if !(0.25..=64.0).contains(&um) {
        return Err("um_per_px is between 0.25 and 64".into());
    }
    let model = args["model"].as_str().unwrap_or_default().trim();
    h.save_open_annotations();
    let slides = targets(h, args)?;
    let (store, p) = h.project().ok_or("no project is open")?;
    let spec = Spec {
        name: name.to_owned(),
        classes: want,
        um,
        model: model.to_owned(),
        drafts: args["drafts"].as_bool().unwrap_or(false),
    };
    let all =
        block_on(store.query_slides(&p, &SlideQuery::default())).map_err(|e| e.to_string())?;
    let c = train_on(store.as_ref(), &p, &slides, &all, &spec)?;
    keep(&dir_of(h)?, &c)?;
    Ok(summary(&c))
}

/// What to train.
pub struct Spec {
    pub name: String,
    pub classes: Vec<String>,
    pub um: f64,
    /// The pretrained model to learn from; empty for colour and texture.
    pub model: String,
    /// Learn from areas an agent drafted and nobody has approved, too.
    pub drafts: bool,
}

/// The pretrained model a classifier needs, loaded; `None` when it learnt
/// from colour and texture.
fn encoder(model: &str) -> Result<Option<Arc<Dinov2>>, String> {
    if model.is_empty() {
        return Ok(None);
    }
    dinov2::open(model, &patina_analysis::model_dirs()).map(Some)
}

/// Slides' pixels and class areas in them, for learning or scoring.
type Areas = Vec<(usize, geo::MultiPolygon<f64>)>;

fn view(img: &patina_phi::images::Rgb) -> pc::Rgb<'_> {
    pc::Rgb {
        width: img.width as usize,
        height: img.height as usize,
        pixels: &img.pixels,
    }
}

/// A slide read at `um`, with its areas of `classes` in its pixels; `None`
/// when it has none.
fn slide_areas(
    store: &dyn ProjectStore,
    project: &str,
    s: &patina_core::Slide,
    classes: &[String],
    um: f64,
    drafts: bool,
    colors: &mut [Option<[u8; 3]>],
) -> Result<Option<(patina_phi::images::Rgb, Areas)>, String> {
    let mine: Vec<Example> = area_annotations(store, project, &s.id, drafts)?
        .into_iter()
        .filter(|(n, _, _)| classes.contains(n))
        .collect();
    if mine.is_empty() {
        return Ok(None);
    }
    let (img, down, _) = read(&s.uri, um).map_err(|e| format!("{}: {e}", s.name))?;
    let mut areas = Vec::new();
    for (n, color, mp) in mine {
        let i = classes.iter().position(|w| *w == n).unwrap_or(0);
        if let Some(c) = colors.get_mut(i) {
            c.get_or_insert(color);
        }
        areas.push((
            i,
            geo::MapCoords::map_coords(&mp, |c| geo::Coord {
                x: c.x / down,
                y: c.y / down,
            }),
        ));
    }
    Ok(Some((img, areas)))
}

/// Train a classifier on the example areas of `slides`, leaving out those
/// held out for scoring, then score it on the held-out slides of `all`.
pub fn train_on(
    store: &dyn ProjectStore,
    project: &str,
    slides: &[patina_core::Slide],
    all: &[patina_core::Slide],
    spec: &Spec,
) -> Result<PixelClassifier, String> {
    let enc = encoder(&spec.model)?;
    let mut colors: Vec<Option<[u8; 3]>> = vec![None; spec.classes.len()];
    let mut images = Vec::new();
    for s in slides.iter().filter(|s| !pc::held_out(s)) {
        images.extend(slide_areas(
            store,
            project,
            s,
            &spec.classes,
            spec.um,
            spec.drafts,
            &mut colors,
        )?);
    }
    let examples: Vec<Examples> = images
        .iter()
        .map(|(img, regions)| Examples {
            image: view(img),
            regions: regions.clone(),
        })
        .collect();
    let classes: Vec<ClassInfo> = spec
        .classes
        .iter()
        .zip(&colors)
        .map(|(n, c)| ClassInfo {
            name: n.clone(),
            color: hex(c.unwrap_or([200, 200, 200])),
        })
        .collect();
    let mut c = match &enc {
        Some(e) => {
            PixelClassifier::train_with(&spec.name, classes, spec.um, &examples, e.as_ref())?
        }
        None => PixelClassifier::train(&spec.name, classes, spec.um, &examples)?,
    };
    c.from_drafts = spec.drafts;
    c.held_out = score(store, project, all, &c)?;
    Ok(c)
}

/// How well `c`'s map agrees with the areas people drew on the held-out
/// slides among `all`; `None` when there are none.
pub fn score(
    store: &dyn ProjectStore,
    project: &str,
    all: &[patina_core::Slide],
    c: &PixelClassifier,
) -> Result<Option<pc::Score>, String> {
    let enc = encoder(c.encoder().unwrap_or_default())?;
    let classes: Vec<String> = c.classes.iter().map(|k| k.name.clone()).collect();
    let mut tallies = Vec::new();
    for s in all.iter().filter(|s| pc::held_out(s)) {
        let Some((img, areas)) =
            slide_areas(store, project, s, &classes, c.um_per_px, false, &mut [])?
        else {
            continue;
        };
        let map = c.classify_with(&view(&img), enc.as_deref().map(|e| e as _))?;
        tallies.push(c.tally(&map, &view(&img), &areas));
    }
    Ok((!tallies.is_empty()).then(|| pc::Score::of(&c.classes, &tallies)))
}

/// The file that keeps classifier `name`, and what is in it now.
pub fn kept_file(config_dir: &Path, name: &str) -> Option<(PathBuf, String)> {
    let f = file_of(&folder(config_dir), name).ok()?;
    let text = std::fs::read_to_string(&f).ok()?;
    Some((f, text))
}

/// Keep a classifier in `dir`, replacing one of its name.
pub fn keep(dir: &Path, c: &PixelClassifier) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let f = file_of(dir, &c.name)?;
    std::fs::write(&f, serde_json::to_string(c).map_err(|e| e.to_string())?)
        .map_err(|e| format!("{}: {e}", f.display()))
}

/// `classify.score`: a kept classifier against the project's held-out
/// slides.
fn score_kept<H: PixelHost>(h: &mut H, args: &Value) -> Result<Value, String> {
    let name = args["classifier"]
        .as_str()
        .ok_or("classifier is required (classify.list)")?;
    let dir = dir_of(h)?;
    let mut c = load(&dir, name)?;
    h.save_open_annotations();
    let (store, p) = h.project().ok_or("no project is open")?;
    let all =
        block_on(store.query_slides(&p, &SlideQuery::default())).map_err(|e| e.to_string())?;
    c.held_out = Some(score(store.as_ref(), &p, &all, &c)?.ok_or_else(|| {
        format!(
            "no slide of this project is held out with areas of these classes: give some the pair \"{}\" = \"{}\" and draw what is there",
            pc::KEY_USE,
            pc::HELD_OUT
        )
    })?);
    keep(&dir, &c)?;
    Ok(summary(&c))
}

/// `classify.approve-drafts`: the person at the desk approves the areas an
/// agent drafted on slides, so classifiers may learn from them.
fn approve<H: PixelHost>(h: &mut H, args: &Value) -> Result<Value, String> {
    if !h.by_person() {
        return Err("approving example areas is a person's to do".into());
    }
    h.save_open_annotations();
    let slides = targets(h, args)?;
    let (store, p) = h.project().ok_or("no project is open")?;
    let (who, at) = (h.actor(), h.now().unwrap_or_default());
    let mut n = 0;
    for s in &slides {
        let saved = block_on(store.load_annotations(&p, &s.id)).map_err(|e| e.to_string())?;
        let mut all = saved.features;
        let k = all["features"]
            .as_array_mut()
            .map_or(0, |a| pc::approve_drafts(a, &who, &at));
        if k > 0 {
            block_on(store.save_annotations(&p, &s.id, all, saved.revision))
                .map_err(|e| e.to_string())?;
            h.sync_open_annotations(&s.id);
        }
        n += k;
    }
    Ok(json!({ "approved": n, "slides": slides.len() }))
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
    let enc = encoder(c.encoder().unwrap_or_default())?;
    let map = c.classify_with(&view(&img), enc.as_deref().map(|e| e as _))?;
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
                    "um_per_px": {"type": "number", "description": "Resolution to read slides at, µm per pixel (default 4, or 2 with a model)"},
                    "model": {"type": "string", "description": "A pretrained model to learn from (dinov2-small, once downloaded under Analyze > Download models…): slower and far better on slides it was not taught on. Left out, it learns from colour and texture."},
                    "drafts": {"type": "boolean", "description": "Also learn from areas an agent drafted that nobody has approved (default false); the classifier is marked as learnt from drafts"},
                    "slides": slides_schema(),
                    "all": {"type": "boolean", "description": "Learn from every slide of the project"}
                }, "required": ["name", "classes"]}),
                |v, args| v.pixel_classifier("train", args),
            )
            .hidden()
            .needs_project()
            .describe("Train a pixel classifier on the area annotations of the given classes on slides (default the open slide): a random forest on stain, texture and edge features at one resolution, or with a model, a classifier on what the model sees. Slides with the pair Classifier use = held out are never learnt from; the areas drawn on them score the result. Kept in the settings folder; returns its accuracy on held-back examples and its score on the held-out slides."),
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
                "classify.score",
                "Score pixel classifier",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "classifier": {"type": "string", "description": "Name, as classify.list gives it"}
                }, "required": ["classifier"]}),
                |v, args| v.pixel_classifier("score", args),
            )
            .hidden()
            .needs_project()
            .describe("Compare a pixel classifier's map with the areas people drew on the project's held-out slides (pair Classifier use = held out): dice, precision and recall per class, and the share of labelled pixels it gets right. Kept with the classifier."),
        );
        r.add(
            Command::with_args(
                "classify.approve-drafts",
                "Approve drafted example areas",
                Menu::Analyze,
                json!({"type": "object", "properties": {
                    "slides": slides_schema(),
                    "all": {"type": "boolean", "description": "Every slide of the project"}
                }}),
                |v, args| v.pixel_classifier("approve-drafts", args),
            )
            .hidden()
            .needs_project()
            .requires(Permission::Annotate)
            .describe("Approve the example areas an agent drafted (objects.add with draft) on slides, so classifiers learn from them. A person's to do: refused to agents."),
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
            .describe("The pixel classifiers kept: name, classes, resolution, accuracy, examples per class, the pretrained model it learnt from, whether unapproved drafts were learnt from, and its score on held-out slides."),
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
                    let l = ui.label("Name");
                    ui.text_edit_singleline(&mut dlg.name).labelled_by(l.id);
                    ui.end_row();
                    if !dlg.models.is_empty() {
                        ui.label("Learns from");
                        let title = |m: &str| {
                            dlg.models
                                .iter()
                                .find(|x| x.0 == m)
                                .map_or("Colour and texture".to_owned(), |x| x.1.clone())
                        };
                        let before = dlg.model.clone();
                        let mut model = before.clone();
                        egui::ComboBox::from_id_salt("pixel-classifier-model")
                            .selected_text(title(&model))
                            .show_ui(ui, |ui| {
                                for (m, t) in &dlg.models {
                                    ui.selectable_value(&mut model, m.clone(), t);
                                }
                                ui.selectable_value(&mut model, String::new(), "Colour and texture");
                            }).response.accessible_name("Learns from");
                        if model != before {
                            dlg.um = if model.is_empty() { DEFAULT_UM } else { MODEL_UM };
                            dlg.model = model;
                        }
                        ui.end_row();
                    }
                    ui.label("Resolution");
                    egui::ComboBox::from_id_salt("pixel-classifier-um")
                        .selected_text(format!("{} µm per pixel", dlg.um))
                        .show_ui(ui, |ui| {
                            for um in RESOLUTIONS {
                                ui.selectable_value(&mut dlg.um, um, format!("{um} µm per pixel"));
                            }
                        }).response.accessible_name("Resolution");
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
            if dlg.drafts > 0 {
                ui.horizontal(|ui| {
                    ui.weak(format!(
                        "{} drafted area{} nobody has approved: not learnt from.",
                        dlg.drafts,
                        if dlg.drafts == 1 { "" } else { "s" }
                    ));
                    if ui.button("Approve").on_hover_text("Approve the drafts on this slide as they are now").clicked() {
                        pending.push(("classify.approve-drafts", json!({})));
                        pending.push(("classify.dialog", json!({})));
                    }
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
                    json!({ "name": dlg.name.trim(), "classes": chosen, "um_per_px": dlg.um, "model": dlg.model }),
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
                            "{} classes at {} µm per pixel, accuracy {:.0}% on held-back examples",
                            s["classes"].as_array().map_or(0, Vec::len),
                            s["um_per_px"],
                            s["accuracy"].as_f64().unwrap_or(0.0) * 100.0
                        ))
                        .on_hover_text(s["classes"].to_string());
                    });
                    if let Some(t) = score_text(&s["held_out"]) {
                        ui.weak(format!("Dice on held-out slides (0 to 1): {t}"));
                    }
                    if s["from_drafts"] == true {
                        ui.colored_label(crate::theme::tokens::WARNING, "Learnt from drafts nobody has approved");
                    }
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
