//! Measuring structures outlined on the open CT series: the run in the
//! background, its dialog, and the file the numbers are kept in
//! (`features/<series UID>.json` in Patina's own folder, like the outlines
//! in `viewer/anatomy.rs`).

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use patina_core::analysis::{CANCELLED, Progress};
use patina_radiology::seg::{Placed, named as named_in, told_apart};
use patina_radiology::{Error, decode_pixels};
use patina_radiomics::{NAMED, Settings, unit_on_ct};
use serde_json::{Value, json};

use super::State;
use super::anatomy::put;
use crate::actions;
use crate::annotate::Edit;
use crate::features::{Number, Of, Sheet, read};
use crate::series::SeriesView;
use crate::toasts::Notice;

struct Run {
    progress: Arc<Progress>,
    series: String,
    /// The series, as it is called on screen.
    label: String,
    thread: JoinHandle<Result<Vec<Of>, String>>,
}

struct Draft {
    source: String,
    structure: String,
    settings: &'static str,
}

pub(super) struct Features {
    run: Option<Run>,
    /// How the last run ended.
    last: Value,
    dialog: Option<Draft>,
    save: bool,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            run: None,
            last: json!({ "state": "idle" }),
            dialog: None,
            save: false,
        }
    }
}

impl Features {
    pub(super) fn running(&self) -> bool {
        self.run.is_some()
    }

    pub(super) fn progress_ui(&self, ui: &mut egui::Ui, pending: &mut Vec<Edit>) {
        let Some(run) = &self.run else { return };
        ui.spinner();
        ui.label(match run.progress.cancelled() {
            true => "Stopping".into(),
            false => run.progress.message(),
        })
        .on_hover_text(format!("On {}", run.label));
        if ui.button("Cancel").clicked() {
            pending.push(("features.cancel", json!({})));
        }
    }

    fn status(&self) -> Value {
        let Some(run) = &self.run else {
            return self.last.clone();
        };
        let (done, total) = run.progress.counts();
        json!({
            "state": if run.progress.cancelled() { "cancelling" } else { "running" },
            "series": run.series,
            "message": run.progress.message(),
            "structures_done": done,
            "structures": total,
        })
    }
}

impl State {
    /// Where the features of a series are kept.
    fn features_file(&self, series: &str) -> Option<PathBuf> {
        let outlines = self.anatomy_file(series)?;
        let dir = self.config_dir.as_ref()?.join("features");
        Some(dir.join(outlines.with_extension("json").file_name()?))
    }

    /// Show the features measured before on the series of a scan being opened.
    pub(super) fn show_kept_features(&self, view: &mut SeriesView) {
        for s in &view.all {
            if let Some(file) = self.features_file(&s.series_instance_uid) {
                view.features.keep(&file);
            }
        }
    }

    /// Why `features.<op>` can't run now.
    pub(super) fn why_no_features(&self, op: &str) -> Option<String> {
        let measures = matches!(op, "dialog" | "measure");
        if op == "cancel" {
            let why = || "Nothing is being measured".into();
            return (!self.features.running()).then(why);
        }
        if !measures && !matches!(op, "list" | "export" | "remove") {
            return None;
        }
        let Some(view) = &self.series else {
            return Some("Measure features needs an open CT scan".into());
        };
        let s = view.series();
        if !measures {
            let why = || "Nothing is measured on this series yet".into();
            return view.features.on(s).is_none().then(why);
        }
        if self.features.running() {
            return Some("A structure is being measured already".into());
        }
        if s.modality != "CT" {
            return Some("Measure features works on CT only for now".into());
        }
        if view.outlines.measurable(s).next().is_none() {
            return Some(
                "Nothing is outlined on this series. Outline the anatomy first, or open a scan \
                 that has outlines"
                    .into(),
            );
        }
        let why = || "Patina has no folder here to keep the numbers in".into();
        self.features_file(&s.series_instance_uid)
            .is_none()
            .then(why)
    }

    pub(super) fn features_op(&mut self, op: &str, args: &Value) -> patina_api::CommandResult {
        if let Some(why) = self.why_no_features(op) {
            return Err(why);
        }
        match op {
            "dialog" => {
                self.features.dialog = self.first_measurable();
                Ok(Value::Null)
            }
            "measure" => self.measure_features(args),
            "status" => Ok(self.features.status()),
            "cancel" => {
                if let Some(run) = &self.features.run {
                    run.progress.cancel();
                }
                Ok(self.features.status())
            }
            "list" => serde_json::to_value(self.features_open()?.0).map_err(|e| e.to_string()),
            "export" => {
                let Some(path) = args["path"].as_str() else {
                    self.features.save = true;
                    return Ok(Value::Null);
                };
                let csv = self.features_open()?.0.csv();
                std::fs::write(path, csv).map_err(|e| format!("{path}: {e}"))?;
                self.notice = Some(Notice::news(format!("Saved {path}")));
                Ok(json!({ "path": path }))
            }
            "remove" => {
                let (sheet, file) = self.features_open()?;
                let series = sheet.series.clone();
                let before = std::fs::read(&file).ok();
                put(&file, None).map_err(|e| format!("{}: {e}", file.display()))?;
                if let Some(v) = &mut self.series {
                    v.features.keep(&file);
                }
                self.remember_anatomy("Remove measured features", series, file, before);
                Ok(json!({ "removed": true }))
            }
            _ => Err(format!("there is no command features.{op}")),
        }
    }

    /// The features of the series shown, and their file.
    fn features_open(&self) -> Result<(&Sheet, PathBuf), String> {
        let view = self.series.as_ref().ok_or("no scan is open")?;
        let s = view.series();
        let sheet = view.features.on(s).ok_or("nothing is measured")?;
        let file = self.features_file(&s.series_instance_uid);
        Ok((sheet, file.ok_or("no numbers are kept")?))
    }

    fn first_measurable(&self) -> Option<Draft> {
        let view = self.series.as_ref()?;
        let (source, _, mask) = view.outlines.measurable(view.series()).next()?;
        Some(Draft {
            source: source.to_owned(),
            structure: told_apart(mask.structures()).first()?.clone(),
            settings: NAMED[0].0,
        })
    }

    fn measure_features(&mut self, args: &Value) -> patina_api::CommandResult {
        let view = self.series.as_ref().ok_or("no scan is open")?;
        let (series, source) = (view.all[view.current].clone(), view.source().clone());
        let list = args["structures"].as_array();
        let names: Vec<&str> = list
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if names.is_empty() {
            return Err("give structures: the names of what to measure".into());
        }
        let named = args["settings"].as_str().unwrap_or(NAMED[0].0).to_owned();
        let settings = Settings::named(&named)
            .ok_or_else(|| format!("there are no settings called {named}"))?;
        let from = args["source"].as_str();
        // Each with the one file that has it.
        let mut work: Vec<(Arc<Placed>, u16, String)> = Vec::new();
        for name in names {
            let files = view.outlines.measurable(view.series());
            let files = files.filter(|f| from.is_none_or(|s| s == f.0));
            let mut have = Vec::new();
            for (_, _, mask) in files {
                let all = mask.structures();
                if let Some(i) = named_in(all, name)? {
                    have.push((mask, all[i].number, told_apart(all).swap_remove(i)));
                }
            }
            let mut have = have.into_iter();
            let (mask, n, told) = have
                .next()
                .ok_or_else(|| format!("{name} is not outlined on this series"))?;
            if have.next().is_some() {
                return Err(format!(
                    "{name} is in several files of outlines: give source to say which"
                ));
            }
            work.push((Arc::new(mask.clone()), n, told));
        }
        let (uid, label) = (series.series_instance_uid.clone(), series.label());
        let progress = Arc::new(Progress::new());
        progress.set_total(work.len());
        progress.set_message("Measuring");
        let (hears, ctx) = (progress.clone(), self.ctx.clone());
        let measure = move || {
            let mut out = Vec::new();
            for (mask, n, name) in work {
                let s = mask.structures().iter().find(|s| s.number == n);
                let s = s.ok_or("the structure is gone")?;
                hears.set_message(format!("Measuring {name}"));
                let m = mask.measure(&series, n, &settings, |k| {
                    if hears.cancelled() {
                        return Err(Error::Unsupported(CANCELLED.into()));
                    }
                    let pixels = pollster::block_on(source.pixels(&series, k))?;
                    decode_pixels(&series, k, pixels)
                });
                if hears.cancelled() {
                    return Err(CANCELLED.to_owned());
                }
                let m = m.map_err(|e| format!("{name}: {e}"))?;
                let number = |(name, v): (String, f64)| Number {
                    value: v.is_finite().then_some(v),
                    unit: unit_on_ct(&name).map(str::to_owned),
                    name,
                };
                out.push(Of {
                    structure: name,
                    outlined_by: s.drawn_by(),
                    checked: if mask.by_patina() { "no" } else { "not stated" }.into(),
                    settings: named.clone(),
                    slices_skipped: m.slices_skipped,
                    version: env!("CARGO_PKG_VERSION").into(),
                    features: m.features.into_iter().map(number).collect(),
                });
                hears.step();
            }
            Ok(out)
        };
        let thread = std::thread::Builder::new()
            .name("features".into())
            .spawn(move || {
                let _work = crate::awake::working();
                let out = measure();
                ctx.request_repaint();
                out
            })
            .map_err(|e| e.to_string())?;
        self.features.run = Some(Run {
            progress,
            series: uid,
            label,
            thread,
        });
        Ok(self.features.status())
    }

    /// Take over what a run measured, once it is over.
    pub(super) fn poll_features(&mut self) {
        let Some(run) = self.features.run.take_if(|r| r.thread.is_finished()) else {
            if self.features.running() {
                self.ctx.request_repaint_after(Duration::from_millis(100));
            }
            return;
        };
        let measured = run.thread.join();
        let measured = measured.unwrap_or_else(|_| Err("it stopped unexpectedly".into()));
        let kept = measured.and_then(|new| {
            let file = self.features_file(&run.series).ok_or("no folder")?;
            let names: Vec<String> = new.iter().map(|m| m.structure.clone()).collect();
            let mut sheet = read(&file)?.unwrap_or_default();
            sheet.series.clone_from(&run.series);
            sheet.add(new);
            let text = serde_json::to_vec_pretty(&sheet).map_err(|e| e.to_string())?;
            let before = std::fs::read(&file).ok();
            put(&file, Some(&text)).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok((names, file, before))
        });
        let (state, error, names) = match kept {
            Ok((names, file, before)) => {
                let open = self.has_series(&run.series);
                if let Some(v) = self.series.as_mut().filter(|_| open) {
                    v.features.keep(&file);
                }
                self.remember_anatomy("Measure features", run.series.clone(), file, before);
                self.notice = Some(Notice::news(format!("Measured {}", names.join(", "))));
                ("done", None, names)
            }
            Err(e) if e == CANCELLED => {
                self.notice = Some(Notice::news("Measuring cancelled"));
                ("cancelled", None, Vec::new())
            }
            Err(e) => {
                self.notice = Some(Notice::error(format!("Could not measure: {e}")));
                ("failed", Some(e), Vec::new())
            }
        };
        self.features.last = json!({
            "state": state,
            "series": run.series,
            "measured": names,
            "error": error,
        });
        self.log.push(
            self.actor,
            "features.finished",
            &json!({ "series": run.series }),
            &Ok(self.features.last.clone()),
            actions::now_rfc3339(),
        );
    }

    /// The dialog, and where to save; gives a command to run.
    pub(super) fn features_dialogs(&mut self, ctx: &egui::Context) -> Option<Edit> {
        if std::mem::take(&mut self.features.save) {
            let picked = rfd::FileDialog::new()
                .add_filter("CSV", &["csv"])
                .set_file_name("features.csv")
                .save_file()?;
            return Some((
                "features.export",
                json!({ "path": picked.to_string_lossy() }),
            ));
        }
        let mut d = self.features.dialog.take()?;
        // The scan it is about was closed.
        let view = self.series.as_ref()?;
        let files: Vec<_> = view.outlines.measurable(view.series()).collect();
        let (mut open, mut go, mut cancel) = (!crate::dialog::escape(ctx), false, false);
        crate::dialog::window("Measure features", ctx)
            .open(&mut open)
            .resizable(false)
            .default_width(400.0)
            .show(ctx, |ui| {
                ui.label(
                    "Size, shape, attenuation and texture of an outlined structure, by the \
                     definitions of the Image Biomarker Standardisation Initiative. For research, \
                     not for diagnosis.",
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = ui.label("Structure");
                    egui::ComboBox::from_id_salt("features-structure")
                        .width(260.0)
                        .selected_text(&d.structure)
                        .show_ui(ui, |ui| {
                            for (source, title, mask) in &files {
                                ui.weak(title);
                                for name in told_apart(mask.structures()) {
                                    let on = d.source == *source && d.structure == name;
                                    if ui.selectable_label(on, &name).clicked() {
                                        d.source = (*source).to_owned();
                                        d.structure = name;
                                    }
                                }
                            }
                        })
                        .response
                        .labelled_by(label.id);
                });
                ui.add_space(6.0);
                for (name, what) in NAMED {
                    ui.radio_value(&mut d.settings, name, what);
                }
                ui.weak(match d.settings {
                    "lung-ct" => "The settings of a published lung tumour study. Slower.",
                    _ => "Values from air to dense bone, in voxels of 1 mm.",
                });
                ui.add_space(4.0);
                let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                let from_right = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(row, from_right, |ui| {
                    go = ui.add(crate::theme::primary_button("Measure")).clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if go {
            return Some((
                "features.measure",
                json!({ "structures": [d.structure], "source": d.source, "settings": d.settings }),
            ));
        }
        self.features.dialog = (open && !cancel).then_some(d);
        None
    }
}
