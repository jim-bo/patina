//! Running outside methods on the open slide: the window with the switch and
//! the permissions, the run in the background, and its results as prediction
//! layers.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::RichText;
use patina_api::{Layer, Viewer};
use patina_core::phi_standing::PhiStanding;
use patina_core::prediction::PredictionLayer;
use patina_core::project::{ProjectId, ProjectStore};
use patina_core::{Channels, setup};
use patina_methods::{
    Consent, Failure, Method, Modality, Request, Results, Run, Scope, SlideInput, cleared,
};
use serde_json::{Map, Value, json};

use super::State;
use super::cell_sets::SetChange;
use crate::actions;
use crate::annotate::Edit;
use crate::loader::block_on;
use crate::theme::tokens;
use crate::toasts::Notice;

/// In the settings folder, so that each Patina setup has its own.
const FILE: &str = "outside-methods.json";
/// How often the window reads the methods again: someone may be editing one.
const LOOK_EVERY: Duration = Duration::from_secs(2);
const TITLE: &str = "Run method";

/// Where the results of a run go, whatever is open by then.
struct Place {
    store: Arc<dyn ProjectStore>,
    project: ProjectId,
    /// Where the project is, which with its id tells it from others.
    source: String,
    slide: String,
    slide_name: String,
    standing: PhiStanding,
}

struct Running {
    run: Run,
    id: String,
    name: String,
    limits: String,
    place: Place,
    /// Who started it.
    by: String,
    cancelled: bool,
}

/// A method in the window's list, and the folder it was listed by.
type Listed = (PathBuf, Result<Method, String>);

struct Dialog {
    consent: Result<Consent, String>,
    listed: Vec<Listed>,
    read: Instant,
    /// The folder of the method that is shown.
    at: Option<PathBuf>,
    /// What was filled in, by the method's folder.
    params: Vec<(PathBuf, Map<String, Value>)>,
    /// What kind of image the open slide is, or why no method may have it.
    slide: Result<Modality, String>,
    ask_folder: bool,
    /// A choice was made: read everything again.
    dirty: bool,
    error: Option<String>,
}

pub(super) struct Methods {
    run: Option<Running>,
    /// How the last run ended.
    last: Value,
    /// What it was run on.
    last_on: Option<Place>,
    dialog: Option<Dialog>,
}

impl Default for Methods {
    fn default() -> Self {
        Self {
            run: None,
            last: json!({ "state": "idle" }),
            last_on: None,
            dialog: None,
        }
    }
}

impl Methods {
    pub(super) fn running(&self) -> bool {
        self.run.is_some()
    }

    pub(super) fn progress_ui(&self, ui: &mut egui::Ui, pending: &mut Vec<Edit>) {
        let Some(r) = &self.run else { return };
        let p = r.run.progress();
        match p.total > 0.0 && !r.cancelled {
            true => {
                let part = (p.done / p.total).clamp(0.0, 1.0) as f32;
                ui.add(egui::ProgressBar::new(part).desired_width(180.0))
                    .on_hover_text(&p.message);
            }
            false => drop(ui.spinner()),
        }
        ui.label(r.words(&p.message));
        let button = egui::Button::new("Cancel");
        if ui.add_enabled(!r.cancelled, button).clicked() {
            pending.push(("method.cancel", json!({})));
        }
    }

    fn status(&self) -> Value {
        let Some(r) = &self.run else {
            return self.last.clone();
        };
        let p = r.run.progress();
        json!({
            "state": if r.cancelled { "cancelling" } else { "running" },
            "method": r.id,
            "slide": r.place.slide,
            "done": p.done,
            "total": p.total,
            "message": p.message,
        })
    }
}

impl Running {
    fn words(&self, message: &str) -> String {
        match (self.cancelled, message) {
            (true, _) => format!("{}: stopping", self.name),
            (_, "") => format!("{}: running", self.name),
            (_, m) => format!("{}: {m}", self.name),
        }
    }
}

impl Dialog {
    fn new(file: Option<PathBuf>) -> Self {
        let mut d = Self {
            consent: Err(String::new()),
            listed: Vec::new(),
            read: Instant::now(),
            at: None,
            params: Vec::new(),
            slide: Err(String::new()),
            ask_folder: false,
            dirty: true,
            error: None,
        };
        d.look(file.as_deref());
        d
    }

    fn look(&mut self, file: Option<&Path>) {
        let none = || "This Patina has no settings folder to keep the choice in.".to_owned();
        self.consent = file.ok_or_else(none).and_then(Consent::load);
        self.listed = self
            .consent
            .as_ref()
            .map(Consent::listed)
            .unwrap_or_default();
        self.read = Instant::now();
        let there = |at: &PathBuf| self.methods().any(|m| m.dir == *at);
        if !self.at.as_ref().is_some_and(there) {
            let first = self.methods().next().map(|m| m.dir.clone());
            self.at = first;
        }
    }

    fn methods(&self) -> impl Iterator<Item = &Method> {
        self.listed.iter().filter_map(|(_, m)| m.as_ref().ok())
    }

    fn method(&self) -> Option<&Method> {
        let at = self.at.as_ref()?;
        self.methods().find(|m| m.dir == *at)
    }
}

impl State {
    fn consent_file(&self) -> Option<PathBuf> {
        Some(self.config_dir.as_ref()?.join(FILE))
    }

    fn consent(&self) -> Result<Consent, String> {
        let file = self.consent_file();
        Consent::load(&file.ok_or("Outside methods need a settings folder, and there is none.")?)
    }

    pub(super) fn method_op(&mut self, op: &str, args: &Value) -> Result<Value, String> {
        match op {
            "dialog" => {
                let mut d = Dialog::new(self.consent_file());
                if let Some(id) = args["id"].as_str() {
                    let one = d.methods().find(|m| m.id == id).map(|m| m.dir.clone());
                    d.at = Some(one.ok_or_else(|| no_method(id))?);
                }
                self.methods.dialog = Some(d);
                Ok(Value::Null)
            }
            "list" => self.list_methods(),
            "run" => self.run_method(args),
            "status" => Ok(self.methods.status()),
            "cancel" => {
                let r = self.methods.run.as_mut().ok_or("No method is running")?;
                r.run.cancel();
                r.cancelled = true;
                Ok(self.methods.status())
            }
            _ => Err(format!("there is no command method.{op}")),
        }
    }

    fn list_methods(&self) -> Result<Value, String> {
        let consent = self.consent()?;
        let slide = self.method_slide();
        let one = |(folder, m): Listed| match m {
            Err(e) => json!({ "folder": folder, "error": e }),
            Ok(m) => {
                let why = consent.check(&m).and_then(|()| match &slide {
                    Ok((s, _)) => reads(&m, s.modality),
                    Err(e) => Err(e.clone()),
                });
                json!({
                    "id": m.id,
                    "name": m.name,
                    "version": m.version,
                    "licence": m.licence,
                    "description": m.description,
                    "limits": m.limits,
                    "reads": m.modalities,
                    "scope": m.scope,
                    "outlines": m.annotation_classes(),
                    "params": m.params_schema(),
                    "allowed": consent.agreed(&m),
                    "changed_since_allowed": consent.changed(&m),
                    "why_not": why.err(),
                })
            }
        };
        let all: Vec<Value> = consent.listed().into_iter().map(one).collect();
        Ok(json!({ "enabled": consent.enabled(), "methods": all }))
    }

    /// The open slide as a method gets it, and where its results go. An
    /// error says why no outside method may have it.
    fn method_slide(&self) -> Result<(SlideInput, Place), String> {
        let s = self.slide.as_ref().ok_or("Open a slide first.")?;
        let in_project = self
            .project
            .as_ref()
            .and_then(|p| Some((p, &p.open.as_ref()?.slide)));
        let Some((p, id)) = in_project else {
            return Err(cleared(PhiStanding::NotChecked).unwrap_err());
        };
        let slide = p
            .slide(id)
            .ok_or("The slide is no longer in the project.")?;
        // From the store, not from what this window read a while ago: a slide
        // may have been flagged since.
        let states = block_on(p.store.phi_states(&p.id))
            .map_err(|e| format!("Could not read where the slide stands: {e}"))?;
        let state = states.into_iter().find(|x| x.slide == *id).map(|x| x.phi);
        let standing = standing(PhiStanding::of(slide, state.as_deref()), state.as_deref());
        cleared(standing)?;
        if !self.may_annotate() {
            return Err("You may not add results to this project.".into());
        }
        let info = s.info();
        let (modality, channels) = match &info.channels {
            Channels::Rgb => (Modality::Brightfield, Vec::new()),
            Channels::Multi { channels, .. } => {
                let names = channels.iter().map(|c| c.name.clone()).collect();
                (Modality::Multiplex, names)
            }
        };
        let path = file_of(&slide.uri).ok_or(
            "Outside methods read the slide's file, and this slide has none on this computer. \
             For a slide of the Data catalog, keep a local copy first.",
        )?;
        let input = SlideInput {
            path,
            modality,
            width: info.width(),
            height: info.height(),
            um_per_px: info.microns_per_pixel,
            channels,
        };
        let place = Place {
            store: p.store.clone(),
            project: p.id.clone(),
            source: p.source.clone(),
            slide: id.clone(),
            slide_name: slide.name.clone(),
            standing,
        };
        Ok((input, place))
    }

    fn run_method(&mut self, args: &Value) -> Result<Value, String> {
        if let Some(r) = &self.methods.run {
            return Err(format!("{} is still running; cancel it first", r.name));
        }
        let consent = self.consent()?;
        if !consent.enabled() {
            return Err(
                "Outside methods are switched off in this Patina. A person can switch them on in \
                 Analyze > Run method…"
                    .into(),
            );
        }
        let id = args["id"].as_str().ok_or("missing \"id\"")?;
        let mut all = consent.listed().into_iter().filter_map(|(_, m)| m.ok());
        let mut same = all.by_ref().filter(|m| m.id == id);
        let method = same.next().ok_or_else(|| no_method(id))?;
        if same.next().is_some() {
            return Err(format!(
                "Two folders have a method called {id:?}: remove one"
            ));
        }
        consent.check(&method)?;
        let (slide, place) = self.method_slide()?;
        let params = match &args["params"] {
            Value::Null => Map::new(),
            Value::Object(m) => m.clone(),
            _ => return Err("params must be an object".into()),
        };
        let roi = match method.scope {
            Scope::Slide => None,
            Scope::Roi => Some(self.method_area(args["annotation"].as_str())?),
        };
        let request = Request {
            slide,
            standing: place.standing,
            roi,
            params,
            annotations: self.outlines_for(&method),
        };
        let run = Run::start(&method, &consent, request)?;
        self.notice = Some(Notice::progress(format!("{}: starting", method.name)));
        self.methods.run = Some(Running {
            run,
            id: method.id,
            name: method.name,
            limits: method.limits,
            place,
            by: self.actor(),
            cancelled: false,
        });
        self.ctx.request_repaint();
        Ok(self.methods.status())
    }

    /// The outline a method is to work in.
    fn method_area(&self, id: Option<&str>) -> Result<Vec<[f64; 2]>, String> {
        let all = &self.slide.as_ref().ok_or("no slide open")?.annotations;
        let a = match id {
            Some(id) => all.get(id).ok_or_else(|| format!("no annotation {id}"))?,
            None => {
                let areas = all.selected().filter(|a| a.shape.is_area());
                areas
                    .last()
                    .ok_or("Select the outline of the area to run on.")?
            }
        };
        let area = a.shape.to_multi_polygon().map(|m| m.0).unwrap_or_default();
        match &area[..] {
            [one] if one.interiors().is_empty() => {
                Ok(patina_core::annotation::pts_of(one.exterior()))
            }
            _ => Err("The area has to be one outline without holes.".into()),
        }
    }

    /// The outlines of the classes the method asks for: their shapes and
    /// classes, and nothing that anyone wrote about them.
    fn outlines_for(&self, method: &Method) -> Option<Value> {
        let classes = method.annotation_classes();
        if classes.is_empty() {
            return None;
        }
        let all = self.slide.as_ref()?.annotations.all();
        let features: Vec<Value> = all
            .iter()
            .filter_map(|a| {
                let class = a.class.as_ref().filter(|c| classes.contains(c))?;
                Some(json!({
                    "type": "Feature",
                    "geometry": patina_core::geojson::geometry(&a.shape),
                    "properties": { "classification": { "name": class } },
                }))
            })
            .collect();
        Some(json!({ "type": "FeatureCollection", "features": features }))
    }

    /// Keep what a run gave, once it is over.
    pub(super) fn poll_methods(&mut self) {
        let Some(result) = self.methods.run.as_ref().and_then(|r| r.run.poll()) else {
            if self.methods.running() {
                self.ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        };
        let r = self.methods.run.take().expect("checked");
        let mut last = json!({
            "method": r.id,
            "name": r.name,
            "slide": r.place.slide,
            "slide_name": r.place.slide_name,
        });
        let kept = result.and_then(|out| {
            last["numbers"] = json!(out.summary);
            last["ignored"] = json!(out.ignored);
            last["limits"] = json!(r.limits);
            self.keep_results(&r, &out).map_err(Failure::Failed)
        });
        match kept {
            Ok((layers, shown)) => {
                last["state"] = "done".into();
                last["layers"] = json!(layers);
                let words = match (layers.len(), shown) {
                    (0, _) => format!("{} is done", r.name),
                    (_, true) => format!("{} is done: see Predictions, on the left", r.name),
                    (_, false) => {
                        format!(
                            "{} is done. Its results are kept with {}",
                            r.name, r.place.slide_name
                        )
                    }
                };
                // An open window says so itself, and the notice would cover it.
                let window = self.methods.dialog.is_some();
                self.notice = (!window).then(|| Notice::news(words));
            }
            Err(Failure::Cancelled) => {
                last["state"] = "cancelled".into();
                self.notice = Some(Notice::news(format!("{} was cancelled", r.name)));
            }
            Err(Failure::Failed(e)) => {
                last["state"] = "failed".into();
                last["error"] = json!(e);
                // What it printed can be long; the window has all of it.
                let first = e.lines().next().unwrap_or_default();
                self.notice = Some(Notice::error(first.to_owned()));
            }
        }
        self.methods.last = last;
        self.methods.last_on = Some(r.place);
        self.log.push(
            self.actor,
            "method.finished",
            &json!({ "method": r.id }),
            &Ok(self.methods.last.clone()),
            actions::now_rfc3339(),
        );
        self.ctx.request_repaint();
    }

    /// Store the layers with the slide the run was on, and show them if it is
    /// still open. Gives their ids, and whether they are shown.
    fn keep_results(&mut self, r: &Running, out: &Results) -> Result<(Vec<String>, bool), String> {
        let at = self.now().unwrap_or_default();
        let mut layers = Vec::new();
        for l in &out.layers {
            let mut layer = PredictionLayer::from_json(&l.json, None)?;
            layer.check_new()?;
            layer.provenance.created_by.clone_from(&r.by);
            layer.provenance.created_at.clone_from(&at);
            layers.push(layer);
        }
        let ids: Vec<String> = layers.iter().map(|l| l.id.clone()).collect();
        if !self.is_open(&r.place) {
            let p = &r.place;
            for l in &layers {
                block_on(
                    p.store
                        .save_prediction(&p.project, &p.slide, &l.id, Some(l.encode())),
                )
                .map_err(|e| format!("Could not keep the results: {e}"))?;
            }
            return Ok((ids, false));
        }
        let shown = &self.slide.as_ref().expect("checked").predictions;
        let changes: Vec<SetChange> = layers
            .into_iter()
            .map(|l| SetChange {
                id: l.id.clone(),
                to: shown.get(&l.id).map(|e| e.layer.clone()),
                now: Some(l),
            })
            .collect();
        if !changes.is_empty() {
            self.put_predictions(&changes)
                .map_err(|e| format!("Could not keep the results: {e}"))?;
            self.hidden.remove(&Layer::Predictions);
            // Where they are listed, with what they can't say.
            self.hidden.remove(&Layer::AnnotationPanel);
            self.remember_predictions(format!("Run {}", r.name), changes);
        }
        Ok((ids, true))
    }

    fn is_open(&self, place: &Place) -> bool {
        self.slide.is_some()
            && self.project.as_ref().is_some_and(|p| {
                let slide = p.open.as_ref().map(|o| &o.slide);
                p.id == place.project && p.source == place.source && slide == Some(&place.slide)
            })
    }

    /// The window; gives a command to run.
    pub(super) fn methods_dialog(&mut self, ctx: &egui::Context) -> Option<Edit> {
        let mut d = self.methods.dialog.take()?;
        let file = self.consent_file();
        if std::mem::take(&mut d.ask_folder) {
            let picked = rfd::FileDialog::new()
                .set_title("A method's folder, or a folder of them")
                .pick_folder();
            if let (Some(dir), Ok(c)) = (picked, &mut d.consent) {
                d.error = c.add_folder(&dir).err();
                d.dirty = true;
            }
        }
        if std::mem::take(&mut d.dirty) || d.read.elapsed() > LOOK_EVERY {
            d.look(file.as_deref());
            d.slide = self.method_slide().map(|(s, _)| s.modality);
        }
        ctx.request_repaint_after(LOOK_EVERY);
        let here = self.methods.last_on.as_ref();
        let here = here.is_some_and(|on| self.is_open(on));
        let (mut open, mut asked) = (!crate::dialog::escape(ctx), None);
        crate::dialog::window(TITLE, ctx)
            .open(&mut open)
            .resizable(false)
            .default_width(480.0)
            .show(ctx, |ui| {
                let height = (crate::dialog::room(ctx).height() - 120.0).max(120.0);
                egui::ScrollArea::vertical()
                    .max_height(height)
                    // As tall as what is in it, up to the room there is.
                    .min_scrolled_height(height)
                    .show(ui, |ui| asked = d.ui(ui, &self.methods, here));
            });
        if d.dirty {
            ctx.request_repaint();
        }
        if open {
            self.methods.dialog = Some(d);
        }
        asked
    }
}

fn no_method(id: &str) -> String {
    format!("There is no outside method {id:?}. method.list has those there are.")
}

/// Whether the method reads this kind of image.
fn reads(m: &Method, modality: Modality) -> Result<(), String> {
    if m.modalities.contains(&modality) {
        return Ok(());
    }
    Err(format!("{} doesn't read this kind of image.", m.name))
}

/// Where a slide stands for an outside method. The slide's own pairs may
/// say more than the state the project keeps, but only the state clears it:
/// that is what signing off, or adding from a public dataset, sets.
fn standing(of: PhiStanding, state: Option<&str>) -> PhiStanding {
    let clears = matches!(state, Some("deidentified" | setup::PUBLIC_SOURCE));
    match cleared(of) {
        Ok(()) if !clears => PhiStanding::NotChecked,
        _ => of,
    }
}

/// The slide's file on this computer: its own, or the local copy kept of a
/// public one.
fn file_of(uri: &str) -> Option<PathBuf> {
    let path = if patina_core::project::is_streamed(uri) {
        patina_slide::copies::find(uri)?
    } else {
        PathBuf::from(uri.strip_prefix("file://").unwrap_or(uri))
    };
    path.is_absolute().then_some(path).filter(|p| p.exists())
}

// ---- the window ----

impl Dialog {
    fn ui(&mut self, ui: &mut egui::Ui, methods: &Methods, here: bool) -> Option<Edit> {
        let consent = match &mut self.consent {
            Ok(c) => c,
            Err(e) => {
                ui.colored_label(tokens::ERROR, &*e);
                return None;
            }
        };
        let mut on = consent.enabled();
        ui.label(
            "An outside method is a program that isn't part of Patina, such as a Python script \
             from another lab. Patina runs it on the open slide and shows what it found.",
        );
        ui.add_space(4.0);
        if ui
            .checkbox(&mut on, "Allow outside methods in this Patina")
            .changed()
        {
            self.error = consent.set_enabled(on).err();
            self.dirty = true;
        }
        ui.weak(
            "A method runs as you. Patina can't stop it from reading your other files or using \
             the network, so leave this off where you work with patient data. A method only gets \
             slides that are public or signed off as de-identified.",
        );
        if let Some(e) = &self.error {
            ui.colored_label(tokens::ERROR, e);
        }
        if !consent.enabled() {
            return None;
        }
        ui.separator();
        self.list(ui);
        let m = self.method()?.clone();
        ui.separator();
        self.about(ui, &m);
        let Ok(consent) = &self.consent else {
            return None;
        };
        if !consent.agreed(&m) {
            self.ask(ui, &m);
            return None;
        }
        self.form(ui, &m);
        let asked = self.start(ui, &m, methods);
        last_run(ui, &m, methods, here);
        asked
    }

    /// The methods there are, and the folders they come from.
    fn list(&mut self, ui: &mut egui::Ui) {
        if self.listed.is_empty() {
            ui.label("No methods yet. Add the folder of one: it holds a file called method.toml.");
        }
        let mut remove = None;
        for (folder, m) in &self.listed {
            ui.horizontal(|ui| {
                match m {
                    Ok(m) => {
                        let on = self.at.as_ref() == Some(&m.dir);
                        if ui.radio(on, &m.name).clicked() {
                            self.at = Some(m.dir.clone());
                        }
                        ui.weak(&m.version);
                    }
                    Err(e) => {
                        ui.add(egui::Label::new(RichText::new(e).color(tokens::ERROR)).wrap());
                    }
                }
                let right = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(right, |ui| {
                    let hint = format!("Take {} off this list. The files stay", folder.display());
                    if ui.small_button("Remove").on_hover_text(hint).clicked() {
                        remove = Some(folder.clone());
                    }
                });
            });
        }
        if ui.button("Add method folder…").clicked() {
            self.ask_folder = true;
            ui.ctx().request_repaint();
        }
        if let (Some(f), Ok(c)) = (remove, &mut self.consent) {
            self.error = c.remove_folder(&f).err();
            self.dirty = true;
        }
    }

    fn about(&self, ui: &mut egui::Ui, m: &Method) {
        ui.strong(&m.name);
        if !m.description.is_empty() {
            ui.label(&m.description);
        }
        if !m.limits.is_empty() {
            ui.label(&m.limits);
        }
        let licence = match &*m.licence {
            "" => "Licence not stated".to_owned(),
            l => format!("Licence: {l}"),
        };
        ui.weak(licence);
    }

    /// What a person agrees to: the command as it will run.
    fn ask(&mut self, ui: &mut egui::Ui, m: &Method) {
        let Ok(consent) = &mut self.consent else {
            return;
        };
        ui.add_space(6.0);
        if consent.changed(m) {
            ui.colored_label(
                tokens::WARNING,
                "This method has changed since you allowed it.",
            );
        }
        ui.label("It will run this command as you:");
        ui.add(egui::Label::new(RichText::new(m.argv.join(" ")).monospace()).wrap());
        ui.weak(format!("in {}", m.dir.display()));
        if !m.env.is_empty() {
            ui.label(format!(
                "It asks for these environment variables: {}.",
                m.env.join(", ")
            ));
        }
        ui.add_space(4.0);
        ui.label("Allow it only if you trust who wrote it.");
        if ui
            .add(crate::theme::primary_button("Allow this method"))
            .clicked()
        {
            self.error = consent.agree(m).err();
            self.dirty = true;
        }
    }

    fn form(&mut self, ui: &mut egui::Ui, m: &Method) {
        let none = Map::new();
        let schema = m.params_schema();
        let props = schema["properties"].as_object().unwrap_or(&none);
        let k = match self.params.iter().position(|(dir, _)| *dir == m.dir) {
            Some(k) => k,
            None => {
                self.params.push((m.dir.clone(), Map::new()));
                self.params.len() - 1
            }
        };
        let filled = &mut self.params[k].1;
        // The file may have changed since these were filled in.
        filled.retain(|name, _| props.contains_key(name));
        for (name, p) in props {
            ui.add_space(4.0);
            param(ui, name, p, filled);
        }
    }

    /// The button, or why it can't be pressed.
    fn start(&self, ui: &mut egui::Ui, m: &Method, methods: &Methods) -> Option<Edit> {
        let filled = self.params.iter().find(|(dir, _)| *dir == m.dir);
        let params = filled.map(|(_, p)| p.clone()).unwrap_or_default();
        let why = match &self.slide {
            Err(e) => Some(e.clone()),
            Ok(kind) => reads(m, *kind)
                .and_then(|()| m.params(&params).map(drop))
                .err(),
        };
        if m.scope == Scope::Roi {
            ui.weak("It works on one area: select its outline first.");
        }
        if let Some(why) = &why {
            ui.add_space(4.0);
            ui.colored_label(tokens::WARNING, why);
        }
        ui.add_space(6.0);
        let mut asked = None;
        ui.horizontal(|ui| {
            if methods.running() {
                let mut edits = Vec::new();
                methods.progress_ui(ui, &mut edits);
                asked = edits.pop();
            } else {
                let run = crate::theme::primary_button("Run");
                if ui.add_enabled(why.is_none(), run).clicked() {
                    asked = Some(("method.run", json!({ "id": m.id, "params": params })));
                }
            }
        });
        asked
    }
}

/// How this method's last run ended, `here` if on the open slide.
fn last_run(ui: &mut egui::Ui, m: &Method, methods: &Methods, here: bool) {
    let last = &methods.last;
    if methods.running() || last["method"] != m.id.as_str() {
        return;
    }
    let name = last["slide_name"].as_str().unwrap_or_default();
    ui.add_space(6.0);
    if let Some(e) = last["error"].as_str() {
        ui.colored_label(tokens::ERROR, format!("On {name}: {e}"));
        return;
    }
    if last["state"] != "done" {
        return;
    }
    let layers = last["layers"].as_array().map_or(0, Vec::len);
    if !here && layers > 0 {
        ui.weak(format!(
            "The last run was on {name}, and its results are kept with that slide."
        ));
        return;
    }
    ui.label(format!("Done on {name}. Unreviewed model output:"));
    for n in last["numbers"].as_array().into_iter().flatten() {
        ui.label(crate::predictions::number_words(n));
    }
    if let Some(l) = last["limits"].as_str().filter(|l| !l.is_empty()) {
        ui.label(l);
    }
    match layers {
        0 => ui
            .weak("These numbers are only shown here: the method made no layer to keep them with."),
        n => ui.weak(format!(
            "{n} layer{} under Predictions, on the left.",
            if n == 1 { "" } else { "s" }
        )),
    };
}

/// One parameter, by its part of the JSON Schema. One without a default is
/// left out until its box is ticked.
fn param(ui: &mut egui::Ui, name: &str, p: &Value, filled: &mut Map<String, Value>) {
    let title = p["title"].as_str().unwrap_or(name).to_owned();
    let default = p.get("default");
    let kind = p["type"].as_str().unwrap_or_default();
    let choices = p["enum"].as_array();
    ui.horizontal(|ui| {
        if default.is_none() {
            let mut set = filled.contains_key(name);
            if ui.checkbox(&mut set, "Set").changed() {
                if set {
                    let first = choices.and_then(|c| c.first().cloned());
                    filled.insert(name.to_owned(), first.unwrap_or_else(|| empty(kind, p)));
                } else {
                    filled.remove(name);
                }
            }
        }
        let label = ui.label(&title);
        let Some(mut v) = filled.get(name).or(default).cloned() else {
            return;
        };
        let before = v.clone();
        let r = if let Some(choices) = choices {
            egui::ComboBox::from_id_salt(("method-param", name))
                .selected_text(words(&v))
                .show_ui(ui, |ui| {
                    for c in choices {
                        ui.selectable_value(&mut v, c.clone(), words(c));
                    }
                })
                .response
        } else {
            edit(ui, kind, p, &mut v)
        };
        r.labelled_by(label.id);
        if v != before {
            filled.insert(name.to_owned(), v);
        }
    });
    if let Some(d) = p["description"].as_str() {
        ui.weak(d);
    }
}

fn edit(ui: &mut egui::Ui, kind: &str, p: &Value, v: &mut Value) -> egui::Response {
    let (min, max) = (p["minimum"].as_f64(), p["maximum"].as_f64());
    match kind {
        "boolean" => {
            let mut on = v.as_bool().unwrap_or_default();
            let r = ui.checkbox(&mut on, "");
            *v = on.into();
            r
        }
        "integer" => {
            let mut n = v.as_f64().unwrap_or_default() as i64;
            let least = min.map_or(i64::MIN, |m| m.ceil() as i64);
            let most = max.map_or(i64::MAX, |m| m.floor() as i64);
            let r = ui.add(egui::DragValue::new(&mut n).range(least..=most));
            if r.changed() {
                *v = n.into();
            }
            r
        }
        "number" => {
            let mut n = v.as_f64().unwrap_or_default();
            let (least, most) = (min.unwrap_or(f64::MIN), max.unwrap_or(f64::MAX));
            // A whole drag over the range is about 200 points.
            let speed = match (min, max) {
                (Some(a), Some(b)) if b > a => (b - a) / 200.0,
                _ => 0.1,
            };
            let drag = egui::DragValue::new(&mut n).range(least..=most);
            let r = ui.add(drag.speed(speed).max_decimals(6));
            if r.changed() {
                *v = json!(n);
            }
            r
        }
        _ => {
            let mut t = v.as_str().unwrap_or_default().to_owned();
            let r = ui.text_edit_singleline(&mut t);
            if r.changed() {
                *v = t.into();
            }
            r
        }
    }
}

fn empty(kind: &str, p: &Value) -> Value {
    match kind {
        "boolean" => false.into(),
        "integer" => p.get("minimum").cloned().unwrap_or(0.into()),
        "number" => p.get("minimum").cloned().unwrap_or(json!(0.0)),
        _ => "".into(),
    }
}

/// A choice as it is read, without the quotes of JSON.
fn words(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_state_the_project_keeps_clears_a_slide() {
        use PhiStanding::{ContainsPhi, Deidentified, NotChecked, PublicSource};
        assert_eq!(standing(Deidentified, Some("deidentified")), Deidentified);
        assert_eq!(standing(PublicSource, Some("public_source")), PublicSource);
        // The slide's own pairs say it was signed off, the project doesn't.
        assert_eq!(standing(Deidentified, None), NotChecked);
        assert_eq!(standing(Deidentified, Some("no_findings")), NotChecked);
        // A person found something in a public slide.
        assert_eq!(standing(ContainsPhi, Some("public_source")), ContainsPhi);
    }

    #[test]
    fn a_streamed_slide_without_a_copy_has_no_file() {
        assert_eq!(file_of("s3://bucket/a.svs"), None);
        assert_eq!(file_of("patina:demo"), None);
        let here = std::env::current_dir().unwrap();
        assert_eq!(file_of(&here.to_string_lossy()), Some(here));
    }
}
