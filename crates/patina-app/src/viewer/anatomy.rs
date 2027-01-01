//! Outlining the anatomy on the open CT series: the run in the background,
//! its dialog, and the file the outlines are kept in.
//!
//! They are kept in Patina's own folder (`outlines/<series UID>.dcm`), not
//! beside the scan: that folder may be read only, or a public study whose
//! files are counted. The next time the series is opened, from wherever,
//! they are there.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use egui::RichText;
use patina_anatomy::run::{Networks, Outliner};
use patina_core::analysis::{CANCELLED, Progress};
use patina_radiology::anatomy::GROUPS;
use patina_radiology::seg::Segmentation;
use serde_json::{Value, json};

use super::{State, ViewerApp};
use crate::actions;
use crate::annotate::Edit;
use crate::series::SeriesView;
use crate::toasts::Notice;

/// The outlines' file, and how many structures it has.
type Drawn = Result<(Vec<u8>, usize), String>;

struct Run {
    progress: Arc<Progress>,
    series: String,
    /// The series, as it is called on screen.
    label: String,
    fast: bool,
    started: Instant,
    thread: JoinHandle<Drawn>,
}

pub(super) struct Anatomy {
    pub(super) outliner: Arc<dyn Outliner>,
    run: Option<Run>,
    /// How the last run ended.
    last: Value,
    dialog: Option<Draft>,
    /// Ask where to save this.
    save: Option<Save>,
}

struct Draft {
    fast: bool,
    /// Bytes to download first: with the fine network, and the coarse one.
    download: [Option<u64>; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Save {
    Volumes,
    Outlines,
}

impl Default for Anatomy {
    fn default() -> Self {
        Self {
            outliner: Arc::new(Networks::default()),
            run: None,
            last: json!({ "state": "idle" }),
            dialog: None,
            save: None,
        }
    }
}

impl Anatomy {
    pub(super) fn running(&self) -> bool {
        self.run.is_some()
    }

    /// How far a run is, with Cancel.
    pub(super) fn progress_ui(&self, ui: &mut egui::Ui, pending: &mut Vec<Edit>) {
        let Some(run) = &self.run else { return };
        let (done, total) = run.progress.counts();
        let words = if run.progress.cancelled() {
            "Stopping".into()
        } else {
            match (100 * done).checked_div(total) {
                Some(share) => format!("Outlining anatomy: {share}%"),
                None => "Outlining anatomy".into(),
            }
        };
        ui.add(
            egui::ProgressBar::new(run.progress.fraction())
                .desired_width(220.0)
                .text(words),
        )
        .on_hover_text(format!("On {}. {}", run.label, run.progress.message()));
        if ui.button("Cancel").clicked() {
            pending.push(("anatomy.cancel", json!({})));
        }
        if total == 0 {
            ui.weak(run.progress.message());
        }
    }

    pub(super) fn cancel(&self) {
        if let Some(run) = &self.run {
            run.progress.cancel();
        }
    }

    /// What a guided demo looks at.
    pub(super) fn guide_state(&self) -> Value {
        let mut s = self.status();
        s["dialog"] = self.dialog.is_some().into();
        s
    }

    fn status(&self) -> Value {
        let Some(run) = &self.run else {
            return self.last.clone();
        };
        let (done, total) = run.progress.counts();
        json!({
            "state": "running",
            "series": run.series,
            "fast": run.fast,
            "message": run.progress.message(),
            "blocks_done": done,
            "blocks": total,
            "seconds": run.started.elapsed().as_secs_f64(),
        })
    }
}

/// Make `file` hold `bytes`, or be gone. A file half written never takes its
/// place.
pub(super) fn put(file: &Path, bytes: Option<&[u8]>) -> std::io::Result<()> {
    let Some(bytes) = bytes else {
        return match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let part = file.with_extension("part");
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, file)
}

impl ViewerApp {
    /// Outline anatomy with this instead of the networks, for tests.
    pub fn set_outliner(&mut self, outliner: Arc<dyn Outliner>) {
        self.state.anatomy.outliner = outliner;
    }
}

impl State {
    /// Where the anatomy outlined on a series is kept. The UID comes from a
    /// file, so it is only used as a name if it is one.
    pub(super) fn anatomy_file(&self, series: &str) -> Option<PathBuf> {
        let uid = !series.is_empty()
            && series.len() <= 64
            && series.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && series.bytes().any(|b| b.is_ascii_digit());
        let dir = self.config_dir.as_ref().filter(|_| uid)?;
        Some(dir.join("outlines").join(format!("{series}.dcm")))
    }

    /// Show the anatomy outlined before on the series of a scan being opened.
    pub(super) fn show_kept_anatomy(&self, view: &mut SeriesView) {
        let mut uids: Vec<&str> = view.all.iter().map(|s| &*s.series_instance_uid).collect();
        uids.dedup();
        let files: Vec<_> = uids.iter().filter_map(|u| self.anatomy_file(u)).collect();
        for file in files.iter().filter(|f| f.exists()) {
            view.outlines.keep(file, &self.ctx);
        }
    }

    pub(super) fn has_series(&self, uid: &str) -> bool {
        let mut all = self.series.iter().flat_map(|v| &v.all);
        all.any(|s| s.series_instance_uid == uid)
    }

    /// Why `anatomy.<op>` can't run now.
    pub(super) fn why_no_anatomy(&self, op: &str) -> Option<String> {
        match op {
            "dialog" | "outline" => self.why_not_outlined(),
            "cancel" if !self.anatomy.running() => Some("No anatomy is being outlined".into()),
            "volumes" | "export-volumes" | "export" | "remove" => {
                let Some(view) = &self.series else {
                    return Some("Open a CT scan first".into());
                };
                view.outlines.anatomy(view.series()).is_none().then(|| {
                    match view.outlines.reading_kept() {
                        true => "The outlines are still being read".into(),
                        false => "Patina has not outlined the anatomy on this series".into(),
                    }
                })
            }
            _ => None,
        }
    }

    /// Why the anatomy on what is open can't be outlined.
    fn why_not_outlined(&self) -> Option<String> {
        let Some(view) = &self.series else {
            return Some("Outline anatomy needs an open CT scan".into());
        };
        if self.anatomy.running() {
            return Some("A scan is being outlined already".into());
        }
        let s = view.series();
        if s.modality != "CT" {
            let kind = match &*s.modality {
                "MR" => "an MRI",
                "PT" => "a PET",
                _ => "another kind of",
            };
            return Some(format!(
                "Outline anatomy works on CT, and this is {kind} series"
            ));
        }
        if !view.source().whole_files() {
            return Some(
                "Outline anatomy can't read a scan on a server yet. Open its DICOM files from \
                 this computer"
                    .into(),
            );
        }
        let same = |x: &&Arc<_>| {
            let x: &patina_radiology::Series = x;
            x.series_instance_uid == s.series_instance_uid
        };
        if (view.all.iter().find(same)).is_some_and(|x| !std::ptr::eq(&**x, s)) {
            return Some("Only the largest part of this series can be outlined".into());
        }
        if self.anatomy_file(&s.series_instance_uid).is_none() {
            return Some("Patina has no folder here to keep the outlines in".into());
        }
        let e = patina_anatomy::scan::Layout::of(s).err()?;
        Some(format!("This series can't be outlined: {e}"))
    }

    pub(super) fn anatomy_op(&mut self, op: &str, args: &Value) -> patina_api::CommandResult {
        if let Some(why) = self.why_no_anatomy(op) {
            return Err(why);
        }
        match op {
            "dialog" => {
                let o = &self.anatomy.outliner;
                self.anatomy.dialog = Some(Draft {
                    fast: false,
                    download: [o.to_download(false), o.to_download(true)],
                });
                Ok(Value::Null)
            }
            "outline" => self.outline_anatomy(args["fast"] == true),
            "status" => Ok(self.anatomy.status()),
            "cancel" => {
                self.anatomy.cancel();
                Ok(self.anatomy.status())
            }
            "volumes" => self.anatomy_volumes(),
            "export-volumes" | "export" => {
                let what = if op == "export" {
                    Save::Outlines
                } else {
                    Save::Volumes
                };
                let Some(path) = args["path"].as_str() else {
                    self.anatomy.save = Some(what);
                    return Ok(Value::Null);
                };
                let bytes = match what {
                    Save::Volumes => self.anatomy_csv()?.into_bytes(),
                    Save::Outlines => {
                        let (_, file) = self.anatomy_open()?;
                        std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?
                    }
                };
                std::fs::write(path, bytes).map_err(|e| format!("{path}: {e}"))?;
                self.notice = Some(Notice::news(format!("Saved {path}")));
                Ok(json!({ "path": path }))
            }
            "remove" => {
                let (series, file) = self.anatomy_open()?;
                let before = std::fs::read(&file).ok();
                put(&file, None).map_err(|e| format!("{}: {e}", file.display()))?;
                if let Some(v) = &mut self.series {
                    v.outlines.keep(&file, &self.ctx);
                }
                self.remember_anatomy("Remove anatomy outlines", series, file, before);
                Ok(json!({ "removed": true }))
            }
            _ => Err(format!("there is no command anatomy.{op}")),
        }
    }

    /// The series shown, and the file its anatomy is kept in.
    fn anatomy_open(&self) -> Result<(String, PathBuf), String> {
        let view = self.series.as_ref().ok_or("no scan is open")?;
        let uid = view.series().series_instance_uid.clone();
        let file = self.anatomy_file(&uid).ok_or("no outlines are kept")?;
        Ok((uid, file))
    }

    /// Take the outlines kept for the series shown away for good: a guided
    /// demo starts, and ends, without them.
    pub(super) fn forget_open_anatomy(&mut self) {
        self.anatomy.last = json!({ "state": "idle" });
        self.anatomy.dialog = None;
        let Ok((_, file)) = self.anatomy_open() else {
            return;
        };
        if let Err(e) = put(&file, None) {
            log::warn!("{}: {e}", file.display());
        }
        if let Some(v) = &mut self.series {
            v.outlines.keep(&file, &self.ctx);
        }
    }

    fn outline_anatomy(&mut self, fast: bool) -> patina_api::CommandResult {
        let view = self.series.as_ref().ok_or("no scan is open")?;
        let (series, source) = (view.all[view.current].clone(), view.source().clone());
        let (uid, label) = (series.series_instance_uid.clone(), series.label());
        let progress = Arc::new(Progress::new());
        progress.set_message("Starting");
        let outliner = self.anatomy.outliner.clone();
        let (hears, ctx) = (progress.clone(), self.ctx.clone());
        let work = move || {
            let drawn = outliner.outline(&series, &*source, fast, &hears);
            let drawn = drawn.and_then(|bytes| {
                let seg = Segmentation::read(&bytes).map_err(|e| e.to_string())?;
                Ok((bytes, seg.structures.len()))
            });
            ctx.request_repaint();
            drawn
        };
        let thread = std::thread::Builder::new()
            .name("anatomy".into())
            .spawn(move || {
                let _work = crate::awake::working();
                work()
            })
            .map_err(|e| e.to_string())?;
        self.anatomy.run = Some(Run {
            progress,
            series: uid,
            label,
            fast,
            started: Instant::now(),
            thread,
        });
        Ok(self.anatomy.status())
    }

    /// Take over what a run drew, once it is over.
    pub(super) fn poll_anatomy(&mut self) {
        let Some(run) = self.anatomy.run.take_if(|r| r.thread.is_finished()) else {
            if self.anatomy.running() {
                self.ctx.request_repaint_after(Duration::from_millis(200));
            }
            return;
        };
        let seconds = run.started.elapsed().as_secs_f64();
        let drawn = run.thread.join();
        let drawn = drawn.unwrap_or_else(|_| Err("it stopped unexpectedly".into()));
        // One cancelled at the very end is cancelled all the same.
        let drawn = drawn.and_then(|d| match run.progress.cancelled() {
            true => Err(CANCELLED.to_owned()),
            false => Ok(d),
        });
        let kept = drawn.and_then(|(bytes, n)| {
            let file = self
                .anatomy_file(&run.series)
                .ok_or("no folder to keep them in")?;
            let before = std::fs::read(&file).ok();
            put(&file, Some(&bytes)).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok((n, file, before))
        });
        let (state, error, found) = match kept {
            Ok((n, file, before)) => {
                let open = self.has_series(&run.series);
                if let Some(v) = self.series.as_mut().filter(|_| open) {
                    v.outlines.keep(&file, &self.ctx);
                }
                self.remember_anatomy("Outline anatomy", run.series.clone(), file, before);
                let where_ = if open {
                    "Tick one in the list to see it"
                } else {
                    "They are there when you open the scan again"
                };
                self.notice = Some(Notice::news(format!(
                    "{n} structures outlined on {}. Nobody has checked them. {where_}.",
                    run.label
                )));
                ("done", None, Some(n))
            }
            Err(e) if e == CANCELLED => {
                self.notice = Some(Notice::news("Outlining anatomy cancelled"));
                ("cancelled", None, None)
            }
            Err(e) => {
                self.notice = Some(Notice::error(format!(
                    "The anatomy on {} could not be outlined: {e}",
                    run.label
                )));
                ("failed", Some(e), None)
            }
        };
        self.anatomy.last = json!({
            "state": state,
            "series": run.series,
            "fast": run.fast,
            "structures": found,
            "error": error,
            "seconds": seconds,
        });
        self.log.push(
            self.actor,
            "anatomy.finished",
            &json!({ "series": run.series, "fast": run.fast }),
            &Ok(self.anatomy.last.clone()),
            actions::now_rfc3339(),
        );
    }

    fn anatomy_volumes(&self) -> patina_api::CommandResult {
        let view = self.series.as_ref().ok_or("no scan is open")?;
        let s = view.series();
        let (model, parts) = view.outlines.anatomy(s).ok_or("nothing is outlined")?;
        let parts = parts.iter().map(|p| {
            json!({
                "number": p.number,
                "name": p.name,
                "group": GROUPS[p.group],
                "volume_ml": p.ml,
                "reaches_end_of_scan": p.cut_off,
            })
        });
        Ok(json!({
            "series": s.series_instance_uid,
            "model": model,
            "checked": false,
            "structures": parts.collect::<Vec<_>>(),
        }))
    }

    fn anatomy_csv(&self) -> Result<String, String> {
        let view = self.series.as_ref().ok_or("no scan is open")?;
        let s = view.series();
        let (model, parts) = view.outlines.anatomy(s).ok_or("nothing is outlined")?;
        let mut out = String::from(
            "series_instance_uid,structure,group,volume_ml,reaches_end_of_scan,model,checked\n",
        );
        for p in parts {
            let ml = p.ml.map(|v| format!("{v:.3}")).unwrap_or_default();
            // Neither names nor the model's title hold commas or quotes.
            out += &format!(
                "{},{},{},{ml},{},{model},no\n",
                s.series_instance_uid,
                p.name,
                GROUPS[p.group],
                if p.cut_off { "yes" } else { "no" },
            );
        }
        Ok(out)
    }

    /// The dialog, and where to save; gives a command to run.
    pub(super) fn anatomy_dialogs(&mut self, ctx: &egui::Context) -> Option<Edit> {
        if let Some(what) = self.anatomy.save.take() {
            let (id, kind, end, name) = match what {
                Save::Volumes => (
                    "anatomy.export-volumes",
                    "CSV",
                    "csv",
                    "anatomy-volumes.csv",
                ),
                Save::Outlines => ("anatomy.export", "DICOM", "dcm", "anatomy-outlines.dcm"),
            };
            let picked = rfd::FileDialog::new()
                .add_filter(kind, &[end])
                .set_file_name(name)
                .save_file()?;
            return Some((id, json!({ "path": picked.to_string_lossy() })));
        }
        let mut d = self.anatomy.dialog.take()?;
        // The scan it is about was closed.
        let view = self.series.as_ref()?;
        let again = view.outlines.anatomy(view.series()).is_some();
        let on = view.series().label();
        let learn = !self.guides.running();
        let mut pending = Vec::new();
        let (mut open, mut go, mut cancel) = (!crate::dialog::escape(ctx), false, false);
        crate::dialog::window("Outline anatomy", ctx)
            .open(&mut open)
            .resizable(false)
            .default_width(400.0)
            .show(ctx, |ui| {
                ui.label(RichText::new(on).strong());
                ui.label(
                    "A model outlines up to 117 organs, bones, muscles and vessels, and gives \
                     their volumes. Nobody has checked what it draws: not for diagnosis.",
                );
                ui.add_space(6.0);
                ui.radio_value(&mut d.fast, false, "Fine: 1.5 mm, usually 1 to 3 minutes");
                ui.radio_value(
                    &mut d.fast,
                    true,
                    "Fast: 3 mm, small structures come out rough",
                );
                ui.add_space(6.0);
                // Always a line, or the dialog would move as this changes.
                ui.weak(match d.download[usize::from(d.fast)] {
                    Some(bytes) => format!(
                        "Downloads the model from its authors first: {} MB, {}.",
                        bytes / 1_000_000,
                        Networks::model(d.fast).licence
                    ),
                    None => "The model is on this computer already.".into(),
                });
                ui.weak(
                    "It runs on this computer and needs about 6 GB of free memory. The scan is \
                     sent nowhere.",
                );
                if again {
                    ui.weak("It replaces the outlines from last time. Undo brings them back.");
                }
                ui.add_space(4.0);
                let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
                let from_right = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(row, from_right, |ui| {
                    go = ui
                        .add(crate::theme::primary_button("Outline anatomy"))
                        .clicked();
                    cancel = ui.button("Cancel").clicked();
                    if learn {
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            crate::guide::show_me(ui, "Scans", &mut pending);
                        });
                    }
                });
            });
        if go {
            return Some(("anatomy.outline", json!({ "fast": d.fast })));
        }
        if let Some(show) = pending.pop() {
            return Some(show);
        }
        self.anatomy.dialog = (open && !cancel).then_some(d);
        None
    }
}
